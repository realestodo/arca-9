import {
  Cbor,
  createArcaError,
  resolveDefinition,
  type BlockRef,
  type CborValue,
  type ComponentReferenceSpec,
  type HostStepCommand,
  type InlineKind,
  type InlineView,
  type MarkBoundaryMode,
  type MarkRangeView,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type RegistryKey,
} from "@arca9/collab/client";

import {
  normalizeArcaHexId,
  readBlockIntField,
  readBlockMapField,
  readBlockStringField,
  type ArcaBlockNodeSnapshot,
  type ArcaBlockTextAlignment,
  type ArcaListKind,
  type ArcaMediaBoxAlignment,
  type ArcaTextNodeSnapshot,
} from "./types";
import { readBlockOwnedTextId } from "./types";

/** All 14 canonical mark keys defined in ADR-0024 / schemas/wire-protocol.cddl. */
export const OFFICIAL_MARK_KEYS = Object.freeze([
  "core.bold",
  "core.italic",
  "core.underline",
  "core.strikethrough",
  "core.code",
  "core.subscript",
  "core.superscript",
  "core.highlight",
  "core.kbd",
  "core.color",
  "core.background-color",
  "core.font-size",
  "core.font-family",
  "core.link",
] as const);

export type ArcaMarkKey = (typeof OFFICIAL_MARK_KEYS)[number];

/** One mark mutation applied immediately after a text insertion (e.g. collapsed pending marks or rich paste). */
export interface ArcaPendingMarkOp {
  readonly key: string;
  /** `null` clears the mark across the inserted range; a CBOR/primitive value sets it. */
  readonly value: CborValue | boolean | string | null;
  readonly boundaryMode?: MarkBoundaryMode;
  /** Optional relative scalar offset within the inserted text (defaults to `0`). */
  readonly startOffsetScalar?: number;
  /** Optional relative end scalar offset within the inserted text (defaults to full inserted length). */
  readonly endOffsetScalar?: number;
}

/** Declarative specification for creating or converting any official or custom `131` block. */
export type ArcaBlockCreateSpec =
  | {
      readonly kind: "paragraph";
      readonly text?: string;
      readonly listType?: ArcaListKind | null;
      readonly checked?: boolean;
      readonly indent?: number;
      readonly listId?: string;
      readonly listStyle?: string;
      readonly textAlign?: ArcaBlockTextAlignment;
    }
  | {
      readonly kind: "heading";
      readonly level: 1 | 2 | 3 | 4 | 5 | 6;
      readonly text?: string;
      readonly listType?: ArcaListKind | null;
      readonly indent?: number;
      readonly textAlign?: ArcaBlockTextAlignment;
    }
  | {
      readonly kind: "bulleted-list" | "numbered-list" | "task-list";
      readonly text?: string;
      readonly checked?: boolean;
      readonly indent?: number;
      readonly listId?: string;
      readonly listStyle?: string;
    }
  | {
      readonly kind: "blockquote";
      readonly text?: string;
    }
  | {
      readonly kind: "callout";
      readonly icon?: string;
      readonly variant?: string;
      readonly backgroundColor?: string;
      readonly text?: string;
    }
  | {
      readonly kind: "details";
      readonly summaryText?: string;
      readonly contentText?: string;
    }
  | {
      readonly kind: "code-block";
      readonly language?: string;
      readonly code?: string;
    }
  | {
      readonly kind: "horizontal-rule";
    }
  | {
      readonly kind: "column-group";
      readonly columnCount?: number;
      readonly widths?: readonly string[];
    }
  | {
      readonly kind: "table";
      readonly rows?: number;
      readonly columns?: number;
      readonly headerRow?: boolean;
    }
  | {
      readonly kind: "image" | "video" | "audio" | "file" | "media-embed";
      readonly url?: string;
      readonly sourceUrl?: string;
      readonly alt?: string;
      readonly assetRef?: string;
      readonly provider?: string;
      readonly sourceKind?: "allowlisted_snippet" | "iframe" | "url";
      readonly name?: string;
      readonly align?: ArcaMediaBoxAlignment;
      readonly width?: string | number;
      readonly caption?: string;
      readonly blob?: CborValue;
    }
  | {
      readonly kind: "equation";
      readonly tex?: string;
    }
  | {
      readonly kind: "toc";
      readonly color?: string;
    }
  | {
      readonly kind: "footnote-definition";
      readonly identifier: string;
      readonly text?: string;
    }
  | {
      readonly kind: "custom";
      readonly typeId: string;
      readonly schemaVersion?: number;
      readonly definitionHashHex?: string;
      readonly initialFields?: ReadonlyArray<readonly [string, CborValue]>;
      readonly references?: ReadonlyArray<readonly [string, ComponentReferenceSpec]>;
      readonly initialText?: string;
    };

/** Flexible placement specification for `createBlock`. */
export type ArcaBlockPlacement =
  | {
      readonly target: PlacementTarget;
      readonly before: BlockRef;
      readonly after: BlockRef;
    }
  | {
      readonly target: PlacementTarget;
      readonly index?: number;
    }
  | {
      readonly afterBlockId: string;
    }
  | {
      readonly beforeBlockId: string;
    };

export interface ArcaCreatedBlockResult {
  readonly blockId: string;
  readonly textId: string | null;
  readonly secondaryTextId?: string | null;
  readonly childBlockIds?: readonly string[];
}

export interface ArcaSplitBlockOptions {
  readonly exitCodeBlock?: boolean;
}

export interface ArcaSplitBlockResult {
  readonly newBlockId: string | null;
  readonly newTextId: string | null;
  readonly focusBlockId: string;
  readonly focusTextId: string | null;
  readonly focusUtf16Offset: number;
  readonly action:
    | "split"
    | "newline"
    | "exit-list"
    | "outdent"
    | "paragraph-after-heading"
    | "paragraph-before-heading"
    | "exit-container"
    | "noop";
}

export interface ArcaMergeBlockResult {
  readonly targetBlockId: string;
  readonly targetTextId: string | null;
  readonly joinUtf16Offset: number;
  readonly action:
    | "merged"
    | "outdent"
    | "clear-list"
    | "convert-heading"
    | "previous-not-text"
    | "noop";
}

export interface ArcaConvertBlockResult {
  readonly blockId: string;
  readonly textId: string | null;
  readonly replaced: boolean;
}

/** Options for atomic `ArcaBlockDataSource.applyBlockShortcut` (Item 15). */
export interface ArcaApplyBlockShortcutOptions {
  readonly prefixLengthUtf16: number;
  readonly spec: ArcaBlockCreateSpec;
  readonly createTrailingParagraph?: boolean;
}

/** UTF-16 range `[start, end)` removed by `ArcaBlockDataSource.replaceTextTriggerWithBlock`. */
export interface ArcaTextTriggerRange {
  readonly start: number;
  readonly end: number;
}

/** Replacement mode for `ArcaBlockDataSource.replaceTextTriggerWithBlock`. */
export type ArcaTextTriggerReplaceMode = "convert" | "createAfter";

export interface ArcaDeleteBlockResult {
  readonly deleted: boolean;
  readonly focusBlockId: string | null;
  readonly focusTextId: string | null;
}

export interface ArcaTableRowResult {
  readonly rowId: string;
  readonly cellBlockIds: readonly string[];
  readonly firstTextId: string | null;
}

export interface ArcaTableColumnResult {
  readonly columnId: string;
  readonly cellBlockIds: readonly string[];
  readonly firstTextId: string | null;
}

export interface ArcaColumnResult {
  readonly columnId: string;
  readonly contentBlockId: string;
  readonly textId: string | null;
}

export interface ResolvedArcaPlacement {
  readonly target: PlacementTarget;
  readonly before: BlockRef;
  readonly after: BlockRef;
}

const FIXED_MARK_KEYS = new Set<string>([
  "core.code",
  "core.kbd",
  "core.subscript",
  "core.superscript",
  "core.link",
]);

/** Normalizes short mark aliases (e.g. `"bold"`, `"link"`) to canonical `core.*` keys. */
export function normalizeArcaMarkKey(key: string): string {
  switch (key) {
    case "bold":
      return "core.bold";
    case "italic":
      return "core.italic";
    case "underline":
      return "core.underline";
    case "strikethrough":
      return "core.strikethrough";
    case "code":
      return "core.code";
    case "subscript":
      return "core.subscript";
    case "superscript":
      return "core.superscript";
    case "highlight":
      return "core.highlight";
    case "kbd":
      return "core.kbd";
    case "color":
      return "core.color";
    case "background":
    case "background_color":
    case "background-color":
      return "core.background-color";
    case "font_size":
    case "font-size":
      return "core.font-size";
    case "font_family":
    case "font-family":
      return "core.font-family";
    case "link":
      return "core.link";
    default:
      return key;
  }
}

/** Returns canonical default `MarkBoundaryMode` for a mark key. */
export function defaultArcaMarkBoundaryMode(key: string): MarkBoundaryMode {
  return FIXED_MARK_KEYS.has(normalizeArcaMarkKey(key)) ? "Fixed" : "Expanding";
}

/** Normalizes a JS primitive or CBOR value into the canonical CBOR mark value for `key`. */
export function normalizeArcaMarkCborValue(
  key: string,
  value?: CborValue | boolean | string | null,
): CborValue {
  const normalizedKey = normalizeArcaMarkKey(key);
  if (value === undefined || value === null) {
    return Cbor.bool(true);
  }
  if (typeof value === "boolean") {
    return Cbor.bool(value);
  }
  if (typeof value === "string") {
    if (normalizedKey === "core.link") {
      return Cbor.map([[Cbor.text("url"), Cbor.text(value)]]);
    }
    return Cbor.text(value);
  }
  if (normalizedKey === "core.link" && value.kind === "text") {
    return Cbor.map([[Cbor.text("url"), Cbor.text(value.value)]]);
  }
  return value;
}

/**
 * Slot maximum of `columns` in the official `core.column-group@1` definition
 * (`schemas/component-registry-official.json`, slot `columns`, `"max": 5`).
 */
export const ARCA_COLUMN_GROUP_MAX_COLUMNS = 5;

/**
 * Clamps the column count requested by `createBlock({ kind: "column-group" })` to
 * `1..ARCA_COLUMN_GROUP_MAX_COLUMNS`. A missing or `NaN` request means 2 columns.
 */
export function clampArcaColumnGroupCount(requested?: number): number {
  const base =
    typeof requested !== "number" || Number.isNaN(requested) ? 2 : Math.trunc(requested);
  return Math.max(1, Math.min(ARCA_COLUMN_GROUP_MAX_COLUMNS, base));
}

/** Counts Unicode scalar values in `text`. */
export function countUnicodeScalars(text: string): number {
  let count = 0;
  for (let i = 0; i < text.length; ) {
    const cp = text.codePointAt(i)!;
    i += cp > 0xffff ? 2 : 1;
    count += 1;
  }
  return count;
}

/** Converts a Unicode scalar index into a UTF-16 code-unit offset in `text`. */
export function scalarIndexToUtf16Offset(text: string, scalarIndex: number): number {
  const target = Math.max(0, Math.floor(scalarIndex));
  let pos = 0;
  let seen = 0;
  while (pos < text.length && seen < target) {
    const cp = text.codePointAt(pos)!;
    pos += cp > 0xffff ? 2 : 1;
    seen += 1;
  }
  return pos;
}

/**
 * Returns `true` iff every Unicode scalar in `[startScalar, endScalar)` is covered
 * by a truthy/active mark matching `key`.
 */
export function isArcaMarkActiveAcrossRange(
  marks: readonly MarkRangeView[],
  startScalar: number,
  endScalar: number,
  key: string,
): boolean {
  if (endScalar <= startScalar) {
    return false;
  }
  const normalized = normalizeArcaMarkKey(key);
  const intervals: Array<readonly [number, number]> = [];
  for (const mark of marks) {
    if (normalizeArcaMarkKey(mark.key) !== normalized) {
      continue;
    }
    if (mark.value.kind === "bool" && !mark.value.value) {
      continue;
    }
    const lo = Math.max(startScalar, mark.start);
    const hi = Math.min(endScalar, mark.end);
    if (hi > lo) {
      intervals.push([lo, hi]);
    }
  }
  if (intervals.length === 0) {
    return false;
  }
  intervals.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  let coveredUntil = startScalar;
  for (const [lo, hi] of intervals) {
    if (lo > coveredUntil) {
      return false;
    }
    if (hi > coveredUntil) {
      coveredUntil = hi;
    }
    if (coveredUntil >= endScalar) {
      return true;
    }
  }
  return coveredUntil >= endScalar;
}

export const VALID_INLINE_KINDS = new Set<string>([
  "core.mention",
  "core.date",
  "core.inline-equation",
  "core.footnote-reference",
]);

/** Normalizes a canonical or alias inline atom kind to its canonical `InlineKind`, or `null` if unknown. */
export function normalizeArcaInlineKind(rawKind: string): InlineKind | null {
  if (VALID_INLINE_KINDS.has(rawKind)) {
    return rawKind as InlineKind;
  }
  switch (rawKind) {
    case "mention":
      return "core.mention";
    case "date":
      return "core.date";
    case "inline_equation":
    case "inline-equation":
      return "core.inline-equation";
    case "footnote_ref":
    case "footnote-reference":
      return "core.footnote-reference";
    default:
      return null;
  }
}

/**
 * Extracts readable plain text from a scalar slice of `source` (stripping `U+FFFC`
 * or replacing inline atoms with compact plain text) for plain-policy targets like
 * `core.code-block` and `core.equation`.
 */
export function extractPlainTextForCopy(
  source: ArcaTextNodeSnapshot,
  sliceStartScalar: number,
  sliceEndScalar: number,
): string {
  const scalars = Array.from(source.visibleText);
  const lo = Math.max(0, Math.min(scalars.length, sliceStartScalar));
  const hi = Math.max(lo, Math.min(scalars.length, sliceEndScalar));
  const inlinesByIdx = new Map<number, InlineView>();
  for (const inline of source.inlines) {
    inlinesByIdx.set(inline.index, inline);
  }
  let out = "";
  for (let i = lo; i < hi; i += 1) {
    const ch = scalars[i]!;
    if (ch === "\uFFFC") {
      const inline = inlinesByIdx.get(i);
      if (inline && inline.value.kind === "map") {
        let label = "";
        for (const [k, v] of inline.value.value) {
          if (
            k.kind === "text" &&
            v.kind === "text" &&
            (k.value === "label" ||
              k.value === "value" ||
              k.value === "tex" ||
              k.value === "identifier")
          ) {
            label = v.value;
            break;
          }
        }
        out += label;
      }
      continue;
    }
    out += ch;
  }
  return out;
}

/**
 * Returns the canonical keys of every active mark that would extend over text inserted at
 * `baseScalar`: a mark whose `[start, end]` range touches the insertion point. Inserted text
 * placed there inherits the mark, so the copy steps must clear these keys over the insertion.
 */
export function markKeysCapturingInsertion(
  marks: readonly MarkRangeView[],
  baseScalar: number,
): readonly string[] {
  const keys = new Set<string>();
  for (const mark of marks) {
    if (mark.value.kind === "bool" && !mark.value.value) continue;
    if (mark.start <= baseScalar && baseScalar <= mark.end) {
      keys.add(normalizeArcaMarkKey(mark.key));
    }
  }
  return Array.from(keys);
}

/**
 * Builds canonical host steps copying `[sliceStartScalar, sliceEndScalar)` from `source`
 * into `destTextIdHex` at `destBaseScalar`, preserving plain text runs, inline `U+FFFC`
 * atoms, and overlapping marks re-offset accurately.
 *
 * When `policy === "plain"`, only plain text is copied (zero `setMark`/`insertInline`)
 * so plain-policy components (`core.code-block`, `core.equation`) never reject the batch.
 */
export function buildRichTextCopySteps(
  source: ArcaTextNodeSnapshot,
  sliceStartScalar: number,
  sliceEndScalar: number,
  destTextIdHex: string,
  destBaseScalar: number,
  policy: "rich" | "plain" = "rich",
  clearInheritedKeys: readonly string[] = [],
): HostStepCommand[] {
  const scalars = Array.from(source.visibleText);
  const lo = Math.max(0, Math.min(scalars.length, sliceStartScalar));
  const hi = Math.max(lo, Math.min(scalars.length, sliceEndScalar));
  if (hi <= lo) {
    return [];
  }

  const normalizedDest = normalizeArcaHexId(destTextIdHex);

  if (policy === "plain") {
    const plain = extractPlainTextForCopy(source, lo, hi);
    if (plain.length === 0) {
      return [];
    }
    return [
      {
        kind: "insertText",
        textIdHex: normalizedDest,
        scalarIndex: destBaseScalar,
        text: plain,
      },
    ];
  }

  const inlinesByIdx = new Map<number, InlineView>();
  for (const inline of source.inlines) {
    if (
      inline.index >= lo &&
      inline.index < hi &&
      scalars[inline.index] === "\uFFFC" &&
      normalizeArcaInlineKind(inline.kind) !== null
    ) {
      inlinesByIdx.set(inline.index, inline);
    }
  }

  const steps: HostStepCommand[] = [];
  let cursor = lo;
  while (cursor < hi) {
    const inline = inlinesByIdx.get(cursor);
    if (inline) {
      const canonicalKind = normalizeArcaInlineKind(inline.kind)!;
      steps.push({
        kind: "insertInline",
        textIdHex: normalizedDest,
        scalarIndex: destBaseScalar + (cursor - lo),
        inlineKind: canonicalKind,
        value: inline.value,
      });
      cursor += 1;
      continue;
    }

    const runStart = cursor;
    let runText = "";
    while (cursor < hi && !inlinesByIdx.has(cursor)) {
      const ch = scalars[cursor]!;
      // Avoid emitting orphan bare U+FFFC without inline payload if corrupt source
      if (ch !== "\uFFFC") {
        runText += ch;
      }
      cursor += 1;
    }
    if (runText.length > 0) {
      steps.push({
        kind: "insertText",
        textIdHex: normalizedDest,
        scalarIndex: destBaseScalar + (runStart - lo),
        text: runText,
      });
    }
  }

  if (clearInheritedKeys.length > 0) {
    let insertedScalars = 0;
    for (const step of steps) {
      insertedScalars += step.kind === "insertText" ? countUnicodeScalars(step.text) : 1;
    }
    for (const key of clearInheritedKeys) {
      const canonicalKey = normalizeArcaMarkKey(key);
      steps.push({
        kind: "clearMark",
        textIdHex: normalizedDest,
        startScalar: destBaseScalar,
        endScalar: destBaseScalar + insertedScalars,
        key: canonicalKey,
        boundaryMode: defaultArcaMarkBoundaryMode(canonicalKey),
      });
    }
  }

  for (const mark of source.marks) {
    if (mark.value.kind === "bool" && !mark.value.value) {
      continue;
    }
    const mStart = Math.max(lo, mark.start);
    const mEnd = Math.min(hi, mark.end);
    if (mEnd <= mStart) {
      continue;
    }
    const canonicalKey = normalizeArcaMarkKey(mark.key);
    steps.push({
      kind: "setMark",
      textIdHex: normalizedDest,
      startScalar: destBaseScalar + (mStart - lo),
      endScalar: destBaseScalar + (mEnd - lo),
      key: canonicalKey,
      value: normalizeArcaMarkCborValue(canonicalKey, mark.value),
      boundaryMode: defaultArcaMarkBoundaryMode(canonicalKey),
    });
  }

  return steps;
}

/** Returns the target `type_id` string for an `ArcaBlockCreateSpec`. */
export function blockTypeIdForSpec(spec: ArcaBlockCreateSpec): string {
  switch (spec.kind) {
    case "paragraph":
    case "bulleted-list":
    case "numbered-list":
    case "task-list":
      return "core.paragraph";
    case "heading":
      return "core.heading";
    case "blockquote":
      return "core.blockquote";
    case "callout":
      return "core.callout";
    case "details":
      return "core.details";
    case "code-block":
      return "core.code-block";
    case "horizontal-rule":
      return "core.horizontal-rule";
    case "column-group":
      return "core.column-group";
    case "table":
      return "core.table";
    case "image":
      return "core.image";
    case "video":
      return "core.video";
    case "audio":
      return "core.audio";
    case "file":
      return "core.file";
    case "media-embed":
      return "core.media-embed";
    case "equation":
      return "core.equation";
    case "toc":
      return "core.toc";
    case "footnote-definition":
      return "core.footnote-definition";
    case "custom":
      return spec.typeId;
  }
}

/** Whether a block `typeId`'s primary owned text uses `"plain"` policy. */
export function textPolicyForBlockType(typeId: string): "rich" | "plain" {
  return typeId === "core.code-block" || typeId === "core.equation"
    ? "plain"
    : "rich";
}

/** Builds the canonical `initialFields` array for a `CreateComponent` step. */
export function initialFieldsForBlockSpec(
  spec: ArcaBlockCreateSpec,
): Array<readonly [string, CborValue]> {
  const fields: Array<readonly [string, CborValue]> = [];
  switch (spec.kind) {
    case "paragraph":
      if (spec.listType) {
        fields.push(["list_type", Cbor.text(spec.listType)]);
      }
      if (spec.listType === "task") {
        fields.push(["checked", Cbor.bool(spec.checked ?? false)]);
      } else if (spec.checked !== undefined) {
        fields.push(["checked", Cbor.bool(spec.checked)]);
      }
      if (spec.indent !== undefined && spec.indent > 0) {
        fields.push(["indent", Cbor.int(Math.min(8, Math.max(0, Math.trunc(spec.indent))))]);
      }
      if (spec.listId) {
        fields.push(["list_id", Cbor.text(spec.listId)]);
      }
      if (spec.listStyle) {
        fields.push(["list_style", Cbor.text(spec.listStyle)]);
      }
      if (spec.textAlign) {
        fields.push(["text_align", Cbor.text(spec.textAlign)]);
      }
      break;
    case "bulleted-list":
    case "numbered-list":
    case "task-list": {
      const listType: ArcaListKind =
        spec.kind === "bulleted-list"
          ? "bulleted"
          : spec.kind === "numbered-list"
            ? "numbered"
            : "task";
      fields.push(["list_type", Cbor.text(listType)]);
      if (listType === "task") {
        fields.push(["checked", Cbor.bool(spec.checked ?? false)]);
      }
      if (spec.indent !== undefined && spec.indent > 0) {
        fields.push(["indent", Cbor.int(Math.min(8, Math.max(0, Math.trunc(spec.indent))))]);
      }
      if (spec.listId) {
        fields.push(["list_id", Cbor.text(spec.listId)]);
      }
      if (spec.listStyle) {
        fields.push(["list_style", Cbor.text(spec.listStyle)]);
      }
      break;
    }
    case "heading": {
      const lvl = Math.min(6, Math.max(1, Math.trunc(spec.level)));
      fields.push(["level", Cbor.int(lvl)]);
      if (spec.listType) {
        fields.push(["list_type", Cbor.text(spec.listType)]);
      }
      if (spec.indent !== undefined && spec.indent > 0) {
        fields.push(["indent", Cbor.int(Math.min(8, Math.max(0, Math.trunc(spec.indent))))]);
      }
      if (spec.textAlign) {
        fields.push(["text_align", Cbor.text(spec.textAlign)]);
      }
      break;
    }
    case "callout":
      if (spec.icon) {
        fields.push(["icon", Cbor.text(spec.icon)]);
      }
      if (spec.variant) {
        fields.push(["variant", Cbor.text(spec.variant)]);
      }
      if (spec.backgroundColor) {
        fields.push(["background_color", Cbor.text(spec.backgroundColor)]);
      }
      break;
    case "code-block":
      if (spec.language) {
        fields.push(["language", Cbor.text(spec.language)]);
      }
      break;
    case "image":
    case "video":
    case "audio":
    case "file":
    case "media-embed":
      if (spec.url) {
        fields.push(["url", Cbor.text(spec.url)]);
      } else if (spec.kind === "media-embed") {
        fields.push(["url", Cbor.text(spec.sourceUrl ?? "https://arca9.dev")]);
      }
      if (spec.sourceUrl) {
        fields.push(["source_url", Cbor.text(spec.sourceUrl)]);
      }
      if (spec.alt !== undefined) {
        fields.push(["alt", Cbor.text(spec.alt)]);
      }
      if (spec.assetRef !== undefined && spec.assetRef.length > 0) {
        fields.push(["asset_ref", Cbor.text(spec.assetRef)]);
      }
      if (spec.provider) {
        fields.push(["provider", Cbor.text(spec.provider)]);
      }
      if (spec.kind === "media-embed" && spec.sourceKind) {
        fields.push(["source_kind", Cbor.text(spec.sourceKind)]);
      }
      if (spec.kind === "file" && spec.name) {
        fields.push(["name", Cbor.text(spec.name)]);
      }
      if (spec.align) {
        fields.push(["align", Cbor.text(spec.align)]);
      }
      if (spec.width !== undefined && spec.kind !== "audio") {
        if (typeof spec.width === "number") {
          if (Number.isFinite(spec.width) && spec.width > 0) {
            fields.push(["width", Cbor.text(String(spec.width))]);
          }
        } else {
          const trimmedWidth = spec.width.trim();
          if (trimmedWidth.length > 0) {
            fields.push(["width", Cbor.text(trimmedWidth)]);
          }
        }
      }
      if (spec.blob && spec.kind !== "media-embed") {
        fields.push(["blob", spec.blob]);
      }
      break;
    case "toc":
      if (spec.color) {
        fields.push(["color", Cbor.text(spec.color)]);
      }
      break;
    case "footnote-definition":
      fields.push(["identifier", Cbor.text(spec.identifier || "fn")]);
      break;
    case "custom":
      if (spec.initialFields) {
        for (const entry of spec.initialFields) {
          fields.push(entry);
        }
      }
      break;
    default:
      break;
  }
  return fields;
}

/** Resolves a pinned definition key from `registryKeys`, supporting optional explicit hash on `custom`. */
export function resolveBlockSpecDefinition(
  keys: readonly RegistryKey[],
  typeId: string,
  schemaVersion = 1,
  explicitHashHex?: string,
): PinnedDefinitionKey {
  if (explicitHashHex) {
    return Object.freeze({
      typeId,
      schemaVersion,
      definitionHashHex: normalizeArcaHexId(explicitHashHex),
    });
  }
  return resolveDefinition(keys, typeId, schemaVersion);
}

/**
 * Resolves a flexible `ArcaBlockPlacement` into exact `{ target, before, after }`
 * using the current sibling lists.
 */
export function resolveArcaPlacement(
  placement: ArcaBlockPlacement | undefined,
  getBlock: (blockId: string) => ArcaBlockNodeSnapshot | null,
  getChildren: (target: PlacementTarget) => readonly string[],
): ResolvedArcaPlacement {
  if (!placement) {
    const target: PlacementTarget = { kind: "scopeRoot" };
    const siblings = getChildren(target);
    const last = siblings[siblings.length - 1];
    return {
      target,
      before: last ? { kind: "component", componentIdHex: normalizeArcaHexId(last) } : { kind: "start" },
      after: { kind: "end" },
    };
  }

  if ("before" in placement && "after" in placement) {
    return {
      target: placement.target,
      before: placement.before,
      after: placement.after,
    };
  }

  if ("afterBlockId" in placement) {
    const refId = normalizeArcaHexId(placement.afterBlockId);
    const refBlock = getBlock(refId);
    if (!refBlock || refBlock.lifecycle.state !== "attached") {
      throw createArcaError(
        "InvalidRange",
        `afterBlockId ${refId} is not an attached block`,
      );
    }
    const target = refBlock.lifecycle.target;
    const siblings = getChildren(target).map(normalizeArcaHexId);
    const idx = siblings.indexOf(refId);
    const nextId = idx >= 0 ? siblings[idx + 1] : undefined;
    return {
      target,
      before: { kind: "component", componentIdHex: refId },
      after: nextId ? { kind: "component", componentIdHex: nextId } : { kind: "end" },
    };
  }

  if ("beforeBlockId" in placement) {
    const refId = normalizeArcaHexId(placement.beforeBlockId);
    const refBlock = getBlock(refId);
    if (!refBlock || refBlock.lifecycle.state !== "attached") {
      throw createArcaError(
        "InvalidRange",
        `beforeBlockId ${refId} is not an attached block`,
      );
    }
    const target = refBlock.lifecycle.target;
    const siblings = getChildren(target).map(normalizeArcaHexId);
    const idx = siblings.indexOf(refId);
    const prevId = idx > 0 ? siblings[idx - 1] : undefined;
    return {
      target,
      before: prevId ? { kind: "component", componentIdHex: prevId } : { kind: "start" },
      after: { kind: "component", componentIdHex: refId },
    };
  }

  const target = placement.target;
  const siblings = getChildren(target).map(normalizeArcaHexId);
  const idx =
    placement.index === undefined
      ? siblings.length
      : Math.max(0, Math.min(siblings.length, Math.trunc(placement.index)));
  const prevId = idx > 0 ? siblings[idx - 1] : undefined;
  const nextId = idx < siblings.length ? siblings[idx] : undefined;
  return {
    target,
    before: prevId ? { kind: "component", componentIdHex: prevId } : { kind: "start" },
    after: nextId ? { kind: "component", componentIdHex: nextId } : { kind: "end" },
  };
}

/** Computes the target `{ before, after }` neighbors for moving `blockId` by `delta` within its sibling list. */
export function computeMoveByDeltaNeighbors(
  siblings: readonly string[],
  blockId: string,
  delta: -1 | 1,
): { readonly before: BlockRef; readonly after: BlockRef } | null {
  const normalized = normalizeArcaHexId(blockId);
  const list = siblings.map(normalizeArcaHexId);
  const curIdx = list.indexOf(normalized);
  if (curIdx < 0) {
    return null;
  }
  const nextIdx = curIdx + delta;
  if (nextIdx < 0 || nextIdx >= list.length) {
    return null;
  }
  const without = list.filter((id) => id !== normalized);
  const prevId = nextIdx > 0 ? without[nextIdx - 1] : undefined;
  const nextId = nextIdx < without.length ? without[nextIdx] : undefined;
  return {
    before: prevId ? { kind: "component", componentIdHex: prevId } : { kind: "start" },
    after: nextId ? { kind: "component", componentIdHex: nextId } : { kind: "end" },
  };
}

/** Reads whether a `core.table-row@1` block currently has `header: true` on all `columnIds`. */
export function isTableRowHeader(
  rowBlock: ArcaBlockNodeSnapshot,
  columnIds: readonly string[],
): boolean {
  if (columnIds.length === 0) {
    return false;
  }
  const attrs = readBlockMapField(rowBlock, "cell_attributes");
  for (const rawColId of columnIds) {
    const colId = normalizeArcaHexId(rawColId);
    const val = attrs.get(colId);
    if (!val || val.kind !== "map") {
      return false;
    }
    let hasHeader = false;
    for (const [k, v] of val.value) {
      if (k.kind === "text" && k.value === "header" && v.kind === "bool" && v.value) {
        hasHeader = true;
        break;
      }
    }
    if (!hasHeader) {
      return false;
    }
  }
  return true;
}

/** Updates the `"header"` boolean inside a `cell_attributes[colId]` CBOR map while preserving other keys. */
export function withCellAttributeHeader(
  existing: CborValue | undefined,
  header: boolean,
): CborValue {
  const entries: Array<readonly [CborValue, CborValue]> = [];
  if (existing && existing.kind === "map") {
    for (const [k, v] of existing.value) {
      if (k.kind === "text" && k.value === "header") {
        continue;
      }
      entries.push([k, v]);
    }
  }
  entries.push([Cbor.text("header"), Cbor.bool(header)]);
  return Cbor.map(entries);
}

/** Copies inheritable list/alignment fields from a source paragraph/heading when splitting a block. */
export function inheritedSplitFields(
  sourceBlock: ArcaBlockNodeSnapshot,
): Array<readonly [string, CborValue]> {
  const fields: Array<readonly [string, CborValue]> = [];
  const listType = readBlockStringField(sourceBlock, "list_type");
  if (listType === "bulleted" || listType === "numbered" || listType === "task") {
    fields.push(["list_type", Cbor.text(listType)]);
    if (listType === "task") {
      fields.push(["checked", Cbor.bool(false)]);
    }
  }
  const indent = readBlockIntField(sourceBlock, "indent");
  if (indent !== null && indent > 0) {
    fields.push(["indent", Cbor.int(indent)]);
  }
  const listId = readBlockStringField(sourceBlock, "list_id");
  if (listId) {
    fields.push(["list_id", Cbor.text(listId)]);
  }
  const listStyle = readBlockStringField(sourceBlock, "list_style");
  if (listStyle) {
    fields.push(["list_style", Cbor.text(listStyle)]);
  }
  const textAlign = readBlockStringField(sourceBlock, "text_align");
  if (textAlign) {
    fields.push(["text_align", Cbor.text(textAlign)]);
  }
  return fields;
}

// MARK: - Numbered list identity and text merge targets (G8 items 5 and 7)

/**
 * Returns `true` when `block` owns a field named `text`. Only such blocks (paragraph, heading,
 * list items and custom blocks that follow the same field name) receive text merged from the
 * block that follows them; code blocks (`code`), equations (`tex`) and media (`caption`) never do.
 */
export function isArcaTextMergeTarget(block: ArcaBlockNodeSnapshot): boolean {
  return readBlockOwnedTextId(block, "text") !== null;
}

/**
 * Creates a fresh list identity: 24 lowercase hexadecimal characters drawn from
 * `crypto.getRandomValues` when the host provides it, from `Math.random` otherwise.
 * Fits the 64-byte `list_id` limit of the official registry.
 */
export function createArcaListId(): string {
  const cryptoLike = (
    globalThis as unknown as {
      readonly crypto?: { getRandomValues?: (array: Uint8Array) => Uint8Array };
    }
  ).crypto;
  const bytes = new Uint8Array(12);
  if (cryptoLike !== undefined && typeof cryptoLike.getRandomValues === "function") {
    cryptoLike.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  let out = "";
  for (let i = 0; i < bytes.length; i += 1) {
    out += bytes[i]!.toString(16).padStart(2, "0");
  }
  return out;
}

/** Inputs of `resolveNumberedListIdForNewItem`. */
export interface ArcaNumberedListIdInput {
  /** `list_type` of the block before the conversion, `null` when it had none. */
  readonly currentKind: string | null;
  /** Indent the block has after the conversion. */
  readonly indent: number;
  /** `listId` carried by the creation spec when the caller chose one. */
  readonly explicitListId: string | undefined;
  /** The sibling directly before the block in its slot, `null` when the block is first. */
  readonly previousSibling: ArcaBlockNodeSnapshot | null;
  /** Mints a fresh identity (`createArcaListId` in production). */
  readonly createListId: () => string;
}

/**
 * Decides the `list_id` of a block that becomes a numbered list item.
 *
 * - An explicit non-empty `listId` wins.
 * - A block that already is a numbered item keeps its identity (`undefined`: write nothing).
 * - When the previous sibling is a numbered item at the same indent or deeper (a nested item of the list directly above) the new item continues that list: it takes the previous item's `list_id` (`undefined` when that item has none, so the unnamed scope keeps counting).
 * - Otherwise the item starts a new list and gets a fresh identity, so its ordinal restarts at 1.
 *
 * Returns `undefined` when no `list_id` must be written.
 */
export function resolveNumberedListIdForNewItem(
  input: ArcaNumberedListIdInput,
): string | undefined {
  if (input.explicitListId !== undefined && input.explicitListId.length > 0) {
    return input.explicitListId;
  }
  if (input.currentKind === "numbered") {
    return undefined;
  }
  const previous = input.previousSibling;
  if (
    previous !== null &&
    readBlockStringField(previous, "list_type") === "numbered" &&
    (readBlockIntField(previous, "indent") ?? 0) >= input.indent
  ) {
    const previousListId = readBlockStringField(previous, "list_id");
    return previousListId !== null && previousListId.length > 0
      ? previousListId
      : undefined;
  }
  return input.createListId();
}

// MARK: - Container exit (G7)

/** Container types whose `content` slot is left when Enter is pressed on its empty last paragraph. */
export const ARCA_EXIT_CONTAINER_TYPE_IDS: ReadonlySet<string> = new Set([
  "core.blockquote",
  "core.callout",
  "core.details",
]);

/** The container an empty last paragraph would leave, and what the slot holds. */
export interface ArcaContainerExitContext {
  readonly containerId: string;
  /** Normalized ids of the `content` slot children, in order (the block is the last one). */
  readonly siblingIds: readonly string[];
  /** `true` when the block is the only child: it is then kept so the container is never emptied. */
  readonly isSoleChild: boolean;
}

/**
 * Decides whether Enter on `block` exits a container. Applies only to a `core.paragraph`
 * without `list_type` (list items exit their list first) that is the LAST child of the `content`
 * slot of a `core.blockquote`, `core.callout` or `core.details`. The caller checks that the block's
 * text is empty. Custom containers (a section) and every other slot (details `summary`, columns,
 * table cells) return `null`.
 */
export function resolveContainerExitContext(
  block: ArcaBlockNodeSnapshot,
  getBlock: (blockId: string) => ArcaBlockNodeSnapshot | null,
  getSlotChildren: (parentId: string, slot: string) => readonly string[],
): ArcaContainerExitContext | null {
  if (block.typeId !== "core.paragraph" || block.lifecycle.state !== "attached") {
    return null;
  }
  if (readBlockStringField(block, "list_type") !== null) {
    return null;
  }
  const target = block.lifecycle.target;
  if (target.kind !== "slot" || target.slot !== "content") {
    return null;
  }
  const containerId = normalizeArcaHexId(target.parentIdHex);
  const container = getBlock(containerId);
  if (container === null || !ARCA_EXIT_CONTAINER_TYPE_IDS.has(container.typeId)) {
    return null;
  }
  const siblingIds = getSlotChildren(containerId, "content").map(normalizeArcaHexId);
  if (siblingIds[siblingIds.length - 1] !== normalizeArcaHexId(block.id)) {
    return null;
  }
  return Object.freeze({
    containerId,
    siblingIds: Object.freeze(siblingIds),
    isSoleChild: siblingIds.length === 1,
  });
}

// MARK: - Column collapse & 1-column column-group unwrap (alpha.7)

export type ArcaColumnCollapsePlan =
  | {
      readonly kind: "remove-column";
      readonly columnId: string;
      readonly groupId: string;
    }
  | {
      readonly kind: "remove-group";
      readonly columnId: string;
      readonly groupId: string;
    }
  | {
      readonly kind: "unwrap-group";
      readonly removedColumnId: string;
      readonly survivingColumnId: string;
      readonly groupId: string;
      readonly groupTarget: PlacementTarget;
    };

export function samePlacementTarget(a: PlacementTarget, b: PlacementTarget): boolean {
  if (a.kind === "scopeRoot") return b.kind === "scopeRoot";
  return (
    b.kind === "slot" &&
    normalizeArcaHexId(a.parentIdHex) === normalizeArcaHexId(b.parentIdHex) &&
    a.slot === b.slot
  );
}

/** Computes the resulting child id array when `insertedId` is placed at `(before, after)`. */
export function insertIdAtBlockRef(
  siblings: readonly string[],
  insertedId: string,
  before: BlockRef,
  after: BlockRef,
): readonly string[] {
  const id = normalizeArcaHexId(insertedId);
  const base = siblings.map(normalizeArcaHexId).filter((s) => s !== id);
  let idx = base.length;
  if (before.kind === "start") {
    idx = 0;
  } else if (before.kind === "component") {
    const pos = base.indexOf(normalizeArcaHexId(before.componentIdHex));
    idx = pos >= 0 ? pos + 1 : base.length;
  } else if (after.kind === "component") {
    const pos = base.indexOf(normalizeArcaHexId(after.componentIdHex));
    idx = pos >= 0 ? pos : base.length;
  }
  base.splice(idx, 0, id);
  return base;
}

/**
 * Decides how a `core.column-group` should normalize when `columnId` loses its
 * last content child (`removedChildId !== null`) or is itself deleted (`removedChildId === null`):
 * - >= 2 columns left: remove only the emptied column.
 * - 1 column left: unwrap the surviving column's content directly into the group's parent slot.
 * - 0 columns left: remove the column-group itself.
 */
export function planColumnCollapseAfterRemoval(input: {
  readonly columnId: string;
  readonly removedChildId: string | null;
  readonly getBlock: (blockId: string) => ArcaBlockNodeSnapshot | null;
  readonly getSlotChildren: (parentId: string, slot: string) => readonly string[];
}): ArcaColumnCollapsePlan | null {
  const colId = normalizeArcaHexId(input.columnId);
  const column = input.getBlock(colId);
  if (!column || column.typeId !== "core.column" || column.lifecycle.state !== "attached") {
    return null;
  }
  const colTarget = column.lifecycle.target;
  if (colTarget.kind !== "slot" || colTarget.slot !== "columns") {
    return null;
  }
  const groupId = normalizeArcaHexId(colTarget.parentIdHex);
  const group = input.getBlock(groupId);
  if (!group || group.typeId !== "core.column-group" || group.lifecycle.state !== "attached") {
    return null;
  }

  if (input.removedChildId !== null) {
    const removed = normalizeArcaHexId(input.removedChildId);
    const remainingContent = input
      .getSlotChildren(colId, "content")
      .map(normalizeArcaHexId)
      .filter((id) => id !== removed);
    if (remainingContent.length > 0) {
      return null;
    }
  }

  const remainingColumns = input
    .getSlotChildren(groupId, "columns")
    .map(normalizeArcaHexId)
    .filter((id) => id !== colId);

  if (remainingColumns.length === 0) {
    return Object.freeze({ kind: "remove-group", columnId: colId, groupId });
  }
  if (remainingColumns.length === 1) {
    return Object.freeze({
      kind: "unwrap-group",
      removedColumnId: colId,
      survivingColumnId: remainingColumns[0]!,
      groupId,
      groupTarget: group.lifecycle.target,
    });
  }
  return Object.freeze({ kind: "remove-column", columnId: colId, groupId });
}
