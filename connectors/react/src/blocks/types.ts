import type {
  CborValue,
  ComponentLifecycleView,
  ComponentReferenceSpec,
  ComponentView,
  DatasetFieldSpec,
  FieldView,
  InlineView,
  MarkRangeView,
  TextView,
} from "@arca9/collab/client";

import type { ArcaBlockCommandIntent } from "./command_refusal";
import type {
  ArcaBlockPasteLocation,
  ArcaEditorSelectionState,
  ArcaMentionTriggerEvent,
  ArcaSlashTriggerEvent,
} from "./editor_controller";
import type { ArcaDocumentSelectionState } from "./document_selection";
import type { ArcaTriggerKeyDownInput } from "./editor_controller";

import type { ReactNode } from "react";

import type {
  ArcaBlockDropIndicator,
  ArcaBlockDropPlacement,
  ArcaDropRefusalReason,
} from "./editor_controller";

/** Canonical `text_align` values defined by ADR-0023 decision 4. */
export type ArcaBlockTextAlignment =
  | "start"
  | "left"
  | "center"
  | "right"
  | "end"
  | "justify";

/** Canonical media box `align` values defined by ADR-0023 decision 1. */
export type ArcaMediaBoxAlignment = "left" | "center" | "right";

/** Flat list item classification defined by ADR-0023 decision 3. */
export type ArcaListKind = "bulleted" | "numbered" | "task";

/** Markdown block shortcut families recognized before Space (or `---` before Space/Enter). */
export type ArcaMarkdownShortcutKind =
  | "heading"
  | "bulleted-list"
  | "numbered-list"
  | "task-list"
  | "blockquote"
  | "horizontal-rule";

/**
 * Per-editor / per-view input shortcut configuration. Every option defaults to `true` when omitted.
 *
 * - `markdown`: enables or disables all markdown block shortcuts on Space, or restricts them to an allowlist.
 * - `horizontalRule`: controls `---` on Space and Enter; inherits `markdown` when omitted.
 * - `slashTrigger`: enables or disables `/` slash trigger detection (default `true`).
 * - `mentionTrigger`: enables or disables `@` mention trigger detection (default `true`).
 */
export interface ArcaEditorShortcutOptions {
  readonly markdown?: boolean | readonly ArcaMarkdownShortcutKind[];
  readonly horizontalRule?: boolean;
  readonly slashTrigger?: boolean;
  readonly mentionTrigger?: boolean;
}

/**
 * Immutable snapshot of a single component block decoupled from embedded vs thin storage.
 */
export interface ArcaBlockNodeSnapshot {
  readonly id: string;
  readonly typeId: string;
  readonly schemaVersion: number;
  readonly lifecycle: ComponentLifecycleView;
  readonly fields: ReadonlyMap<string, FieldView>;
  readonly slots: ReadonlyMap<string, readonly string[]>;
}

/**
 * Immutable snapshot of a single replicated text resource.
 */
export interface ArcaTextNodeSnapshot {
  readonly id: string;
  readonly visibleText: string;
  readonly marks: readonly MarkRangeView[];
  readonly inlines: readonly InlineView[];
}

/** Parsed presentation styles from a block's `profile_state` fields (ADR-0023 decision 4). */
export interface ArcaBlockStyle {
  readonly textAlign: ArcaBlockTextAlignment | null;
  readonly lineHeight: number | null;
  readonly indent: number;
  readonly textIndent: number;
  readonly mediaAlign: ArcaMediaBoxAlignment | null;
}

/** Per-level list configuration parsed from a list item's `list_levels` array. */
export interface ArcaListLevelConfig {
  readonly start: number | null;
  readonly restartAfter: number | null;
}

/** Derived flat-list projection entry for a single list-bearing block (ADR-0023 L1-L3). */
export interface ArcaListOrdinalEntry {
  readonly componentId: string;
  readonly kind: ArcaListKind;
  readonly indent: number;
  readonly ordinal: number | null;
  readonly marker: string;
  readonly checked: boolean | null;
  readonly listId: string | null;
  readonly listStyle: string | null;
}

/** One derived heading entry for `core.toc@1`. */
export interface ArcaTocEntry {
  readonly componentId: string;
  readonly level: number;
  readonly title: string;
}

/** One numbered `core.footnote-definition@1` block in document order. */
export interface ArcaFootnoteEntry {
  readonly componentId: string;
  readonly identifier: string;
  readonly ordinal: number;
}

/** Derived 1-based footnote ordinal map keyed by `identifier`. */
export interface ArcaFootnoteIndex {
  readonly entries: readonly ArcaFootnoteEntry[];
  readonly byIdentifier: ReadonlyMap<string, ArcaFootnoteEntry>;
}

/** Column specification derived from a `core.table-column@1` child. */
export interface ArcaTableColumnSpec {
  readonly columnId: string;
  readonly width: number | null;
}

/** One non-covered cell placement in a `core.table@1` grid. */
export interface ArcaTableCellLayout {
  readonly id: string;
  readonly rowId: string;
  readonly columnId: string;
  readonly slotName: string;
  readonly rowIndex: number;
  readonly colIndex: number;
  readonly rowSpan: number;
  readonly colSpan: number;
  readonly isHeader: boolean;
  readonly background: string | null;
  readonly borders: Readonly<Record<string, FieldView>>;
}

/** One row of a `core.table@1` layout containing only non-covered cells. */
export interface ArcaTableRowLayout {
  readonly rowId: string;
  readonly rowIndex: number;
  readonly height: number | null;
  readonly cells: readonly ArcaTableCellLayout[];
}

/** Resolved grid geometry for a `core.table@1` block obeying ADR-0023 M1-M3 covered-cell masking. */
export interface ArcaDocumentTableLayout {
  readonly tableId: string;
  readonly marginLeft: number | null;
  readonly columns: readonly ArcaTableColumnSpec[];
  readonly rows: readonly ArcaTableRowLayout[];
  readonly coveredPositions: ReadonlySet<string>;
}

/** Exact cell value in a derived `core.table-view@1` projection (`bigint` preserves Int64.min). */
export type ArcaBlockTableCellValue =
  | { readonly kind: "text"; readonly value: string }
  | { readonly kind: "int"; readonly value: bigint }
  | null;

export interface ArcaBlockTableCell {
  readonly fieldId: string;
  readonly value: ArcaBlockTableCellValue;
}

export interface ArcaBlockTableRow {
  readonly rowId: string;
  readonly cells: readonly ArcaBlockTableCell[];
}

/** WASM-free derived projection for `core.table-view@1`. */
export interface ArcaBlockTableProjection {
  readonly componentId: string;
  readonly datasetId: string;
  readonly fields: readonly DatasetFieldSpec[];
  readonly rows: readonly ArcaBlockTableRow[];
}

/** One point in a derived `core.chart-view@1` projection (`bigint` preserves Int64.min). */
export interface ArcaBlockChartPoint {
  readonly rowId: string;
  readonly label: string;
  readonly value: bigint;
}

/** WASM-free derived projection for `core.chart-view@1`. */
export interface ArcaBlockChartProjection {
  readonly componentId: string;
  readonly datasetId: string;
  readonly labelFieldId: string;
  readonly valueFieldId: string;
  readonly points: readonly ArcaBlockChartPoint[];
}

/**
 * Data handed to `ArcaBlockActions.renderInlineAtom`. `value` is the raw CBOR payload of the atom
 * (for a mention a map with `ref` and `label`); `scalarIndex` is the Unicode scalar index of the atom
 * in the text `textId`; `isEditable` is `true` when the atom is rendered inside a contenteditable editor.
 */
export interface ArcaInlineAtomRenderInfo {
  readonly kind:
    | "core.mention"
    | "core.date"
    | "core.inline-equation"
    | "core.footnote-reference";
  readonly value: CborValue;
  readonly textId: string;
  readonly scalarIndex: number;
  readonly isEditable: boolean;
}

/** Metadata passed to `ArcaBlockActions.resolveAssetURL` for official media blocks (ADR-0023 Amd. 1). */
export interface ArcaAssetUrlMeta {
  readonly blockId: string;
  readonly typeId: string;
  readonly mediaType: string | null;
}

/**
 * Per-block-type media URL resolution mode controlling which media URL sources official media
 * renderers (`core.image`, `core.video`, `core.audio`, `core.file`, `core.media-embed`) may
 * resolve and emit into DOM `src`/`href` attributes or display text.
 *
 * - `"allow-external"` (default): resolves `asset_ref` via `resolveAssetURL`, then falls back to
 *   validated `url` / `source_url` / `blob.external_url`, then `resolveBlobURL(blob)`.
 * - `"resolved-only"`: resolves only via host resolvers `resolveAssetURL(asset_ref)` and
 *   `resolveBlobURL(blob)`; never falls back to `url`, `source_url`, or `blob.external_url`.
 * - `"asset-ref-only"`: resolves strictly via `resolveAssetURL(asset_ref)`; never falls back to
 *   `url`, `source_url`, `blob.external_url`, or `resolveBlobURL(blob)`.
 */
export type ArcaMediaUrlMode =
  | "allow-external"
  | "resolved-only"
  | "asset-ref-only";

/**
 * Per-definition media URL policy (Addendum F). Applies `default` to every official media block
 * unless `byDefinition` matches `${typeId}@${schemaVersion}` (checked first) or bare `typeId`.
 */
export interface ArcaMediaUrlPolicyByDefinition {
  readonly default: ArcaMediaUrlMode;
  readonly byDefinition?: Readonly<Record<string, ArcaMediaUrlMode>>;
}

/**
 * Allowlisted third-party embed player providers supported natively by `core.video` and
 * `core.media-embed` (`ADR-0031` Item 1).
 */
export type ArcaEmbedProviderId = "youtube" | "vimeo" | "loom" | "figma";

/**
 * Policy accepted by `ArcaBlockActions.mediaUrlPolicy`: either a single `ArcaMediaUrlMode`
 * applied globally to every official media block, or a per-definition
 * `ArcaMediaUrlPolicyByDefinition` object (for example `{ default: "asset-ref-only",
 * byDefinition: { "core.video": "allow-external", "core.media-embed": "allow-external" } }`).
 */
export type ArcaMediaUrlPolicy =
  | ArcaMediaUrlMode
  | ArcaMediaUrlPolicyByDefinition;

/** Host-supplied interactive callbacks invoked by block and rich-text renderers. */
export interface ArcaBlockActions {
  readonly onSelectHeading?: (blockId: string) => void;
  readonly onActivateLink?: (url: string) => void;
  readonly onActivateMention?: (ref: string, label: string | null) => void;
  readonly onActivateFootnote?: (identifier: string) => void;
  readonly onOpenMedia?: (blockId: string, url: string | null) => void;
  readonly resolveAssetURL?: (
    assetRef: string,
    meta: ArcaAssetUrlMeta,
  ) => string | null | undefined;
  readonly resolveBlobURL?: (sha256: Uint8Array, mediaType: string) => string | null;
  /**
   * Controls which media URL sources official media renderers may resolve (defaults to
   * `"allow-external"` for backward compatibility). Accepts a single `ArcaMediaUrlMode` or a
   * per-definition `{ default, byDefinition }` policy (e.g. `"asset-ref-only"` by default with
   * `"allow-external"` for `"core.video"` and `"core.media-embed"`).
   */
  readonly mediaUrlPolicy?: ArcaMediaUrlPolicy;
  /**
   * Allowlist of third-party embed player providers rendered inside sandboxed `<iframe>` players
   * on `core.video` and `core.media-embed` blocks. Defaults to `["youtube", "vimeo", "loom", "figma"]`.
   * Pass `[]` to disable all third-party iframes and render link cards only.
   */
  readonly allowedEmbedProviders?: readonly ArcaEmbedProviderId[];
  readonly onError?: (error: unknown) => void;
  readonly onSelectionChange?: (selection: ArcaEditorSelectionState | null) => void;
  readonly onSlashTrigger?: (trigger: ArcaSlashTriggerEvent | null) => void;
  readonly onMentionTrigger?: (trigger: ArcaMentionTriggerEvent | null) => void;
  readonly onPasteFiles?: (
    files: readonly File[],
    ctx: ArcaBlockPasteLocation,
  ) => boolean | Promise<boolean>;
  readonly onPasteUrl?: (
    url: string,
    ctx: ArcaBlockPasteLocation,
  ) => boolean | Promise<boolean>;
  /**
   * Files dropped on an editable `ArcaDocumentView`. The package cancels the browser default
   * (no navigation, no native insert) whether or not this hook exists, then calls it with the files
   * and the resolved placement. The resolved value is awaited so that a rejection reaches `onError`;
   * it is not used otherwise.
   */
  readonly onDropFiles?: (
    files: readonly File[],
    placement: ArcaBlockDropPlacement,
  ) => boolean | Promise<boolean>;
  /** A drop the package refused (a dragged HTML image, or a drop that resolves to no target). */
  readonly onDropRefused?: (reason: ArcaDropRefusalReason) => void;
  /**
   * The drop line of a block drag started with `ArcaEditorController.startBlockDrag`; `null` clears it.
   * `rect` is the client rectangle of the anchor block: draw the line on its top edge for
   * `position: "before"` and on its bottom edge for `"after"`. Give the line `pointer-events: none`.
   */
  readonly onBlockDropIndicator?: (indicator: ArcaBlockDropIndicator | null) => void;
  /**
   * Renders one inline atom (`core.mention`, `core.date`, `core.inline-equation`,
   * `core.footnote-reference`) through the host. `defaultNode` is the package's own chip. The returned
   * node is wrapped by the package in a non-editable span that carries the `data-arca-inline*`
   * attributes, so offsets and caret exclusion never depend on the host markup. Returning
   * `undefined` means "use the default chip"; returning `null` renders nothing inside the wrapper.
   */
  readonly renderInlineAtom?: (
    atom: ArcaInlineAtomRenderInfo,
    defaultNode: ReactNode,
  ) => ReactNode;
  readonly onBeforeBlockDelete?: (blockId: string) => boolean;
  /**
   * Keyboard hook for an open slash or mention menu. Called from the focused editor's `keydown`, before
   * any other handling, only when that editor owns an open trigger and the key is Enter, ArrowUp,
   * ArrowDown, Tab or Escape pressed without Ctrl, Meta or Alt. Return `true` to claim the key: the
   * editor then calls `preventDefault()` and does nothing else (no split, no caret move, no indent).
   * Return `false` (or omit the hook) to keep the default behaviour. Escape always ends with the trigger
   * cancelled, whatever the hook returns. Not called during IME composition.
   */
  readonly onTriggerKeyDown?: (input: ArcaTriggerKeyDownInput) => boolean;
  /** Fires when a selection that spans several editors is created, changed or cleared (`null`). */
  readonly onDocumentSelectionChange?: (
    selection: ArcaDocumentSelectionState | null,
  ) => void;
  /**
   * Called when the host policy of a guarded data source refused a command that the editor started. The editor treats the
   * refusal as a silent no-op (it never reaches `onError`); this hook only tells the host which command was refused.
   */
  readonly onCommandRefused?: (intent: ArcaBlockCommandIntent) => void;
}

const EMPTY_STRING_ARRAY: readonly string[] = Object.freeze([]);
const EMPTY_CBOR_MAP: ReadonlyMap<string, CborValue> = new Map();
const MIN_SAFE_BIGINT = BigInt(Number.MIN_SAFE_INTEGER);
const MAX_SAFE_BIGINT = BigInt(Number.MAX_SAFE_INTEGER);
const STRICT_DECIMAL_PATTERN = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/;

/** Normalizes a 16-byte hex identifier to lowercase. */
export function normalizeArcaHexId(id: string): string {
  return id.toLowerCase();
}

/** Extracts the raw CBOR value of a set scalar/profile field, or `null` if unset or another kind. */
export function readBlockFieldValue(
  block: ArcaBlockNodeSnapshot,
  name: string,
): CborValue | null {
  const field = block.fields.get(name);
  if (!field || field.kind !== "value" || !field.isSet) {
    return null;
  }
  return field.value;
}

/** Reads a visible UTF-8 string field from a block snapshot. */
export function readBlockStringField(
  block: ArcaBlockNodeSnapshot,
  name: string,
): string | null {
  const value = readBlockFieldValue(block, name);
  return value !== null && value.kind === "text" ? value.value : null;
}

/** Reads an exact signed/unsigned integer CBOR field as `bigint`. */
export function readBlockBigIntField(
  block: ArcaBlockNodeSnapshot,
  name: string,
): bigint | null {
  const value = readBlockFieldValue(block, name);
  if (value !== null && (value.kind === "uint" || value.kind === "nint")) {
    return value.value;
  }
  return null;
}

/** Reads an integer CBOR field as a JavaScript safe integer, returning `null` if out of safe range. */
export function readBlockIntField(
  block: ArcaBlockNodeSnapshot,
  name: string,
): number | null {
  const big = readBlockBigIntField(block, name);
  if (big === null || big < MIN_SAFE_BIGINT || big > MAX_SAFE_BIGINT) {
    return null;
  }
  return Number(big);
}

/** Reads a boolean CBOR field from a block snapshot. */
export function readBlockBoolField(
  block: ArcaBlockNodeSnapshot,
  name: string,
): boolean | null {
  const value = readBlockFieldValue(block, name);
  return value !== null && value.kind === "bool" ? value.value : null;
}

/** Reads a finite floating-point number from an integer or decimal-string CBOR field. */
export function readBlockFloatField(
  block: ArcaBlockNodeSnapshot,
  name: string,
): number | null {
  const value = readBlockFieldValue(block, name);
  if (value === null) {
    return null;
  }
  if (value.kind === "uint" || value.kind === "nint") {
    const num = Number(value.value);
    return Number.isFinite(num) ? num : null;
  }
  if (value.kind === "text") {
    const trimmed = value.value.trim();
    if (trimmed.length === 0 || !STRICT_DECIMAL_PATTERN.test(trimmed)) {
      return null;
    }
    const parsed = Number(trimmed);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

/** Reads a `profile_map` field as a readonly `Map<string, CborValue>`. */
export function readBlockMapField(
  block: ArcaBlockNodeSnapshot,
  name: string,
): ReadonlyMap<string, CborValue> {
  const field = block.fields.get(name);
  if (!field || field.kind !== "map") {
    return EMPTY_CBOR_MAP;
  }
  return field.entries;
}

/** Reads the lowercase hex identity of an owned `RText` field (defaults to `"text"`). */
export function readBlockOwnedTextId(
  block: ArcaBlockNodeSnapshot,
  name = "text",
): string | null {
  const field = block.fields.get(name);
  if (!field || field.kind !== "ownedText") {
    return null;
  }
  return normalizeArcaHexId(field.textIdHex);
}

/** Returns `true` when markdown shortcut family `kind` is enabled by `shortcuts`. */
export function isArcaMarkdownShortcutEnabled(
  shortcuts: ArcaEditorShortcutOptions | undefined,
  kind: ArcaMarkdownShortcutKind,
): boolean {
  if (kind === "horizontal-rule" && shortcuts?.horizontalRule !== undefined) {
    return shortcuts.horizontalRule;
  }
  const md = shortcuts?.markdown;
  if (md === undefined || md === true) {
    return true;
  }
  if (md === false) {
    return false;
  }
  return md.includes(kind);
}

/**
 * Resolves the owned `RText` field name for `textId` on `block` (when matched), or falls back
 * to the block's primary owned text field name (`"text"` if owned, else lexicographically first).
 */
export function resolveBlockOwnedTextFieldName(
  block: ArcaBlockNodeSnapshot | null,
  textId?: string | null,
): string | undefined {
  if (block === null) {
    return undefined;
  }
  if (textId !== undefined && textId !== null) {
    const tid = normalizeArcaHexId(textId);
    for (const [name, field] of block.fields) {
      if (field.kind === "ownedText" && normalizeArcaHexId(field.textIdHex) === tid) {
        return name;
      }
    }
  }
  const direct = block.fields.get("text");
  if (direct !== undefined && direct.kind === "ownedText") {
    return "text";
  }
  let bestKey: string | undefined;
  for (const [key, field] of block.fields) {
    if (field.kind === "ownedText") {
      if (bestKey === undefined || key < bestKey) {
        bestKey = key;
      }
    }
  }
  return bestKey;
}

/** Returns `"text"` if owned, otherwise the lexicographically first owned `RText` field id. */
export function readBlockPrimaryOwnedTextId(
  block: ArcaBlockNodeSnapshot,
): string | null {
  const direct = readBlockOwnedTextId(block, "text");
  if (direct !== null) {
    return direct;
  }
  let bestKey: string | null = null;
  let bestId: string | null = null;
  for (const [key, field] of block.fields) {
    if (field.kind === "ownedText") {
      if (bestKey === null || key < bestKey) {
        bestKey = key;
        bestId = normalizeArcaHexId(field.textIdHex);
      }
    }
  }
  return bestId;
}

/** Reads a component reference field from a block snapshot. */
export function readBlockReferenceField(
  block: ArcaBlockNodeSnapshot,
  name: string,
): ComponentReferenceSpec | null {
  const field = block.fields.get(name);
  if (!field || field.kind !== "reference") {
    return null;
  }
  return Object.freeze({
    targetScopeIdHex: normalizeArcaHexId(field.reference.targetScopeIdHex),
    targetComponentIdHex: normalizeArcaHexId(field.reference.targetComponentIdHex),
  });
}

/** Returns the ordered attached child component IDs inside `slotName`. */
export function getBlockSlotChildren(
  block: ArcaBlockNodeSnapshot,
  slotName: string,
): readonly string[] {
  return block.slots.get(slotName) ?? EMPTY_STRING_ARRAY;
}

/** Returns all slot names on `block` sorted in deterministic lexicographic order. */
export function getBlockSortedSlotNames(
  block: ArcaBlockNodeSnapshot,
): readonly string[] {
  if (block.slots.size === 0) {
    return EMPTY_STRING_ARRAY;
  }
  const names = Array.from(block.slots.keys());
  names.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  return Object.freeze(names);
}

/** Converts a read-surface `ComponentView` into an immutable `ArcaBlockNodeSnapshot`. */
export function blockSnapshotFromComponentView(
  view: ComponentView,
): ArcaBlockNodeSnapshot {
  const fields = new Map<string, FieldView>();
  for (const [name, field] of view.fields) {
    if (field.kind === "ownedText") {
      fields.set(
        name,
        Object.freeze({
          kind: "ownedText",
          textIdHex: normalizeArcaHexId(field.textIdHex),
        }),
      );
    } else if (field.kind === "reference") {
      fields.set(
        name,
        Object.freeze({
          kind: "reference",
          reference: Object.freeze({
            targetScopeIdHex: normalizeArcaHexId(field.reference.targetScopeIdHex),
            targetComponentIdHex: normalizeArcaHexId(
              field.reference.targetComponentIdHex,
            ),
          }),
        }),
      );
    } else if (field.kind === "map") {
      fields.set(
        name,
        Object.freeze({
          kind: "map",
          entries: new Map(field.entries),
        }),
      );
    } else {
      fields.set(name, field);
    }
  }

  const slots = new Map<string, readonly string[]>();
  for (const slotView of view.slots) {
    slots.set(
      slotView.slot,
      Object.freeze(slotView.childrenIdHex.map(normalizeArcaHexId)),
    );
  }

  return Object.freeze({
    id: normalizeArcaHexId(view.componentIdHex),
    typeId: view.definition.typeId,
    schemaVersion: view.definition.schemaVersion,
    lifecycle: view.lifecycle,
    fields,
    slots,
  });
}

/** Converts a read-surface `TextView` into an immutable `ArcaTextNodeSnapshot`. */
export function textSnapshotFromTextView(view: TextView): ArcaTextNodeSnapshot {
  return Object.freeze({
    id: normalizeArcaHexId(view.textIdHex),
    visibleText: view.visible,
    marks: Object.freeze([...view.marks]),
    inlines: Object.freeze([...view.inlines]),
  });
}
