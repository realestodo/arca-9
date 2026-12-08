import {
  decodeCborRoot,
  type CborValue,
  type DatasetFieldSpec,
  type DatasetFieldTypeName,
  type FieldView,
} from "@arca9/collab/client";

import {
  getBlockSortedSlotNames,
  normalizeArcaHexId,
  readBlockBigIntField,
  readBlockBoolField,
  readBlockFieldValue,
  readBlockFloatField,
  readBlockIntField,
  readBlockMapField,
  readBlockOwnedTextId,
  readBlockReferenceField,
  readBlockStringField,
  type ArcaBlockChartPoint,
  type ArcaBlockChartProjection,
  type ArcaBlockNodeSnapshot,
  type ArcaBlockStyle,
  type ArcaBlockTableCell,
  type ArcaBlockTableCellValue,
  type ArcaBlockTableProjection,
  type ArcaBlockTableRow,
  type ArcaBlockTextAlignment,
  type ArcaDocumentTableLayout,
  type ArcaFootnoteEntry,
  type ArcaFootnoteIndex,
  type ArcaListKind,
  type ArcaListLevelConfig,
  type ArcaListOrdinalEntry,
  type ArcaMediaBoxAlignment,
  type ArcaTableCellLayout,
  type ArcaTableColumnSpec,
  type ArcaTableRowLayout,
  type ArcaTextNodeSnapshot,
  type ArcaTocEntry,
} from "./types";

const TEXT_ALIGNMENTS = new Set<ArcaBlockTextAlignment>([
  "start",
  "left",
  "center",
  "right",
  "end",
  "justify",
]);

const MEDIA_ALIGNMENTS = new Set<ArcaMediaBoxAlignment>([
  "left",
  "center",
  "right",
]);

const LIST_KINDS = new Set<ArcaListKind>(["bulleted", "numbered", "task"]);

const MIN_SAFE_BIGINT = BigInt(Number.MIN_SAFE_INTEGER);
const MAX_SAFE_BIGINT = BigInt(Number.MAX_SAFE_INTEGER);

function clampBigIntToInt(value: bigint, minVal: number, maxVal: number): number {
  const minBig = BigInt(minVal);
  const maxBig = BigInt(maxVal);
  if (value < minBig) {
    return minVal;
  }
  if (value > maxBig) {
    return maxVal;
  }
  return Number(value);
}

function cborIntToSafeNumber(value: CborValue): number | null {
  if (value.kind !== "uint" && value.kind !== "nint") {
    return null;
  }
  if (value.value < MIN_SAFE_BIGINT || value.value > MAX_SAFE_BIGINT) {
    return null;
  }
  return Number(value.value);
}

/**
 * Compares two JS strings by Unicode code point order (matching UTF-8 byte order
 * used by Rust `BTreeMap<String, _>` and Python `sorted(...)`).
 */
export function compareUnicodeCodePoints(a: string, b: string): number {
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    const cpA = a.codePointAt(i)!;
    const cpB = b.codePointAt(j)!;
    if (cpA !== cpB) {
      return cpA < cpB ? -1 : 1;
    }
    i += cpA > 0xffff ? 2 : 1;
    j += cpB > 0xffff ? 2 : 1;
  }
  if (i === a.length && j === b.length) {
    return 0;
  }
  return i === a.length ? -1 : 1;
}

/**
 * Returns deterministic document-order slot traversal order for a block
 * (matching SwiftUI `orderedTraversalSlotNames`).
 */
export function orderedTraversalSlotNames(
  block: ArcaBlockNodeSnapshot,
): readonly string[] {
  const available = getBlockSortedSlotNames(block);
  if (available.length === 0) {
    return available;
  }
  if (block.typeId === "core.details") {
    const ordered: string[] = [];
    if (block.slots.has("summary")) {
      ordered.push("summary");
    }
    if (block.slots.has("content")) {
      ordered.push("content");
    }
    for (const name of available) {
      if (name !== "summary" && name !== "content") {
        ordered.push(name);
      }
    }
    return Object.freeze(ordered);
  }
  if (block.typeId === "core.table") {
    const ordered: string[] = [];
    if (block.slots.has("rows")) {
      ordered.push("rows");
    }
    for (const name of available) {
      if (name !== "rows") {
        ordered.push(name);
      }
    }
    return Object.freeze(ordered);
  }
  return available;
}

// MARK: - Block Styles (ADR-0023 Decision 4)

/** Parses canonical presentation styles from a block snapshot. */
export function parseArcaBlockStyle(block: ArcaBlockNodeSnapshot): ArcaBlockStyle {
  const rawAlign = readBlockStringField(block, "text_align");
  const textAlign =
    rawAlign !== null && TEXT_ALIGNMENTS.has(rawAlign as ArcaBlockTextAlignment)
      ? (rawAlign as ArcaBlockTextAlignment)
      : null;

  const rawLineHeight = readBlockFloatField(block, "line_height");
  const lineHeight =
    rawLineHeight !== null && Number.isFinite(rawLineHeight) && rawLineHeight > 0
      ? rawLineHeight
      : null;

  const rawIndent = readBlockBigIntField(block, "indent");
  const indent = rawIndent !== null ? clampBigIntToInt(rawIndent, 0, 16) : 0;

  const rawTextIndent = readBlockBigIntField(block, "text_indent");
  const textIndent =
    rawTextIndent !== null ? clampBigIntToInt(rawTextIndent, -16, 16) : 0;

  const rawMediaAlign = readBlockStringField(block, "align");
  const mediaAlign =
    rawMediaAlign !== null &&
    MEDIA_ALIGNMENTS.has(rawMediaAlign as ArcaMediaBoxAlignment)
      ? (rawMediaAlign as ArcaMediaBoxAlignment)
      : null;

  return Object.freeze({
    textAlign,
    lineHeight,
    indent,
    textIndent,
    mediaAlign,
  });
}

// MARK: - Flat-List Ordinals (ADR-0023 Decision 3, L1-L3)

function formatAlpha(n: number, uppercase: boolean): string {
  if (!Number.isSafeInteger(n) || n <= 0) {
    return String(n);
  }
  const base = uppercase ? 65 : 97;
  let remaining = n;
  const chars: string[] = [];
  while (remaining > 0) {
    const offset = (remaining - 1) % 26;
    chars.push(String.fromCharCode(base + offset));
    remaining = Math.floor((remaining - 1) / 26);
  }
  chars.reverse();
  return chars.join("");
}

const ROMAN_NUMERALS: ReadonlyArray<readonly [number, string]> = [
  [1000, "M"],
  [900, "CM"],
  [500, "D"],
  [400, "CD"],
  [100, "C"],
  [90, "XC"],
  [50, "L"],
  [40, "XL"],
  [10, "X"],
  [9, "IX"],
  [5, "V"],
  [4, "IV"],
  [1, "I"],
];

function formatRoman(n: number, uppercase: boolean): string {
  if (!Number.isSafeInteger(n) || n < 1 || n > 3999) {
    return String(n);
  }
  let remaining = n;
  let out = "";
  for (const [value, symbol] of ROMAN_NUMERALS) {
    while (remaining >= value) {
      out += symbol;
      remaining -= value;
    }
  }
  return uppercase ? out : out.toLowerCase();
}

/** Formats a flat-list marker matching ADR-0023 L1-L3 and SwiftUI `ArcaFlatListOrdinals.formatMarker`. */
export function formatListMarker(
  kind: ArcaListKind,
  ordinal: number | null,
  indent: number,
  style: string | null,
  checked: boolean | null,
): string {
  if (kind === "task") {
    return checked === true ? "☑" : "☐";
  }
  if (kind === "bulleted") {
    switch (style?.toLowerCase()) {
      case "disc":
        return "•";
      case "circle":
        return "◦";
      case "square":
        return "▪";
      default: {
        const mod = ((indent % 3) + 3) % 3;
        return mod === 0 ? "•" : mod === 1 ? "◦" : "▪";
      }
    }
  }
  const n = ordinal ?? 1;
  switch ((style ?? "decimal").toLowerCase()) {
    case "lower-alpha":
    case "lower-latin":
      return `${formatAlpha(n, false)}.`;
    case "upper-alpha":
    case "upper-latin":
      return `${formatAlpha(n, true)}.`;
    case "lower-roman":
      return `${formatRoman(n, false)}.`;
    case "upper-roman":
      return `${formatRoman(n, true)}.`;
    default:
      return `${n}.`;
  }
}

/**
 * Pure ADR-0023 L1-L3 flat-list ordinal and marker derivation matching
 * `tools/oracle/catalog_replay.py::_derive_flat_list_ordinals` and SwiftUI `ArcaFlatListOrdinals`.
 */
export function computeFlatListOrdinals(
  rootChildren: readonly string[],
  blockLookup: (blockId: string) => ArcaBlockNodeSnapshot | null,
  slotChildrenLookup: (parentId: string, slot: string) => readonly string[],
): ReadonlyMap<string, ArcaListOrdinalEntry> {
  // Keyed by scopeKey -> Map<indent, ordinal>
  const counters = new Map<string, Map<number, number>>();
  const levelConfigs = new Map<string, readonly ArcaListLevelConfig[]>();
  const result = new Map<string, ArcaListOrdinalEntry>();
  const visited = new Set<string>();

  const stack: Array<{ readonly rawId: string; readonly containerKey: string }> = [];
  for (let i = rootChildren.length - 1; i >= 0; i -= 1) {
    stack.push({ rawId: rootChildren[i]!, containerKey: "scopeRoot" });
  }

  while (stack.length > 0) {
    const { rawId, containerKey } = stack.pop()!;
    const cid = normalizeArcaHexId(rawId);
    if (visited.has(cid)) {
      continue;
    }
    visited.add(cid);
    const block = blockLookup(cid);
    if (!block) {
      continue;
    }

    // L1: no visible valid list_type => non-list item (does not reset counters).
    const rawType = readBlockStringField(block, "list_type");
    if (rawType !== null && LIST_KINDS.has(rawType as ArcaListKind)) {
      const kind = rawType as ArcaListKind;
      const rawIndent = readBlockBigIntField(block, "indent");
      const indent = rawIndent !== null ? clampBigIntToInt(rawIndent, 0, 16) : 0;
      const rawListId = readBlockStringField(block, "list_id");
      const normalizedListId =
        rawListId !== null && rawListId.length > 0 ? rawListId : null;
      const scopeKey =
        normalizedListId !== null
          ? `named:${normalizedListId}`
          : `unnamed:${containerKey}`;

      const listStart = readBlockIntField(block, "list_start");
      const listRestart = readBlockIntField(block, "list_restart");
      const listStyle = readBlockStringField(block, "list_style");
      const checkedRaw = readBlockBoolField(block, "checked");

      const rawLevels = readBlockFieldValue(block, "list_levels");
      if (rawLevels !== null && rawLevels.kind === "array") {
        const parsedLevels: ArcaListLevelConfig[] = [];
        for (const entry of rawLevels.value) {
          if (entry.kind === "map") {
            let startVal: number | null = null;
            let restartAfterVal: number | null = null;
            for (const [k, v] of entry.value) {
              if (k.kind !== "text") {
                continue;
              }
              if (k.value === "start") {
                startVal = cborIntToSafeNumber(v);
              } else if (k.value === "restart_after") {
                restartAfterVal = cborIntToSafeNumber(v);
              }
            }
            parsedLevels.push(
              Object.freeze({ start: startVal, restartAfter: restartAfterVal }),
            );
          } else {
            parsedLevels.push(Object.freeze({ start: null, restartAfter: null }));
          }
        }
        levelConfigs.set(scopeKey, Object.freeze(parsedLevels));
      }

      // L2: checked is ignored unless list_type == "task".
      const effectiveChecked = kind === "task" ? checkedRaw : null;

      // L3: honor list_levels restart_after for deeper levels in the same list scope.
      const levelsForList = levelConfigs.get(scopeKey) ?? [];
      const scopeCounters = counters.get(scopeKey);
      if (scopeCounters) {
        for (const existingIndent of Array.from(scopeCounters.keys())) {
          if (existingIndent <= indent) {
            continue;
          }
          if (existingIndent < levelsForList.length) {
            const restartAfter = levelsForList[existingIndent]!.restartAfter;
            if (restartAfter !== null && indent <= restartAfter) {
              scopeCounters.delete(existingIndent);
            }
          }
        }
      }

      let ordinal: number | null = null;
      if (kind === "numbered") {
        let activeCounters = counters.get(scopeKey);
        if (!activeCounters) {
          activeCounters = new Map<number, number>();
          counters.set(scopeKey, activeCounters);
        }
        const levelStart =
          indent < levelsForList.length && levelsForList[indent]!.start !== null
            ? levelsForList[indent]!.start!
            : 1;
        let computed: number;
        if (listRestart !== null) {
          computed = listRestart;
        } else if (activeCounters.has(indent)) {
          computed = activeCounters.get(indent)! + 1;
        } else if (listStart !== null) {
          computed = listStart;
        } else {
          computed = levelStart;
        }
        activeCounters.set(indent, computed);
        ordinal = computed;
      }

      const marker = formatListMarker(
        kind,
        ordinal,
        indent,
        listStyle,
        effectiveChecked,
      );
      result.set(
        cid,
        Object.freeze({
          componentId: cid,
          kind,
          indent,
          ordinal,
          marker,
          checked: effectiveChecked,
          listId: normalizedListId,
          listStyle,
        }),
      );
    }

    const slotNames = orderedTraversalSlotNames(block);
    for (let s = slotNames.length - 1; s >= 0; s -= 1) {
      const slotName = slotNames[s]!;
      const children = slotChildrenLookup(cid, slotName);
      if (children.length > 0) {
        const childContainerKey = `slot:${cid}:${slotName}`;
        for (let c = children.length - 1; c >= 0; c -= 1) {
          stack.push({ rawId: children[c]!, containerKey: childContainerKey });
        }
      }
    }
  }

  return result;
}

// MARK: - Table of Contents (ADR-0023 Decision 1)

/** Extracts heading outline entries in scope document order with cyclic-slot protection. */
export function computeTableOfContents(
  rootChildren: readonly string[],
  blockLookup: (blockId: string) => ArcaBlockNodeSnapshot | null,
  slotChildrenLookup: (parentId: string, slot: string) => readonly string[],
  textLookup: (textId: string) => ArcaTextNodeSnapshot | null,
): readonly ArcaTocEntry[] {
  const entries: ArcaTocEntry[] = [];
  const visited = new Set<string>();

  const stack: string[] = [];
  for (let i = rootChildren.length - 1; i >= 0; i -= 1) {
    stack.push(rootChildren[i]!);
  }

  while (stack.length > 0) {
    const cid = normalizeArcaHexId(stack.pop()!);
    if (visited.has(cid)) {
      continue;
    }
    visited.add(cid);
    const block = blockLookup(cid);
    if (!block) {
      continue;
    }
    if (block.typeId === "core.heading") {
      const rawLevel = readBlockBigIntField(block, "level");
      const level = rawLevel !== null ? clampBigIntToInt(rawLevel, 1, 6) : 1;
      const textId = readBlockOwnedTextId(block, "text");
      const title =
        textId !== null ? (textLookup(textId)?.visibleText ?? "") : "";
      entries.push(
        Object.freeze({
          componentId: cid,
          level,
          title,
        }),
      );
    }
    const slotNames = orderedTraversalSlotNames(block);
    for (let s = slotNames.length - 1; s >= 0; s -= 1) {
      const children = slotChildrenLookup(cid, slotNames[s]!);
      for (let c = children.length - 1; c >= 0; c -= 1) {
        stack.push(children[c]!);
      }
    }
  }

  return Object.freeze(entries);
}

// MARK: - Footnote Index (ADR-0023 Decision 1)

const EMPTY_FOOTNOTE_INDEX: ArcaFootnoteIndex = Object.freeze({
  entries: Object.freeze([]),
  byIdentifier: new Map(),
});

/** Extracts 1-based footnote ordinals keyed by `identifier` with cyclic-slot protection. */
export function computeFootnoteIndex(
  rootChildren: readonly string[],
  blockLookup: (blockId: string) => ArcaBlockNodeSnapshot | null,
  slotChildrenLookup: (parentId: string, slot: string) => readonly string[],
): ArcaFootnoteIndex {
  const entries: ArcaFootnoteEntry[] = [];
  const byIdentifier = new Map<string, ArcaFootnoteEntry>();
  const visited = new Set<string>();

  const stack: string[] = [];
  for (let i = rootChildren.length - 1; i >= 0; i -= 1) {
    stack.push(rootChildren[i]!);
  }

  while (stack.length > 0) {
    const cid = normalizeArcaHexId(stack.pop()!);
    if (visited.has(cid)) {
      continue;
    }
    visited.add(cid);
    const block = blockLookup(cid);
    if (!block) {
      continue;
    }
    if (block.typeId === "core.footnote-definition") {
      const identifier = readBlockStringField(block, "identifier");
      if (identifier !== null && identifier.length > 0 && !byIdentifier.has(identifier)) {
        const entry = Object.freeze({
          componentId: cid,
          identifier,
          ordinal: entries.length + 1,
        });
        entries.push(entry);
        byIdentifier.set(identifier, entry);
      }
    }
    const slotNames = orderedTraversalSlotNames(block);
    for (let s = slotNames.length - 1; s >= 0; s -= 1) {
      const children = slotChildrenLookup(cid, slotNames[s]!);
      for (let c = children.length - 1; c >= 0; c -= 1) {
        stack.push(children[c]!);
      }
    }
  }

  if (entries.length === 0) {
    return EMPTY_FOOTNOTE_INDEX;
  }
  return Object.freeze({
    entries: Object.freeze(entries),
    byIdentifier,
  });
}

export function getFootnoteOrdinal(
  index: ArcaFootnoteIndex,
  identifier: string,
): number | null {
  return index.byIdentifier.get(identifier)?.ordinal ?? null;
}

export function getFootnoteComponentId(
  index: ArcaFootnoteIndex,
  identifier: string,
): string | null {
  return index.byIdentifier.get(identifier)?.componentId ?? null;
}

// MARK: - Document Table Layout (ADR-0023 Decision 2, M1-M3)

function gridPosKey(rowIndex: number, colIndex: number): string {
  return `${rowIndex}:${colIndex}`;
}

export function isTableCellCovered(
  layout: ArcaDocumentTableLayout,
  rowIndex: number,
  colIndex: number,
): boolean {
  return layout.coveredPositions.has(gridPosKey(rowIndex, colIndex));
}

/**
 * Resolves `core.table@1` grid geometry obeying ADR-0023 M1-M3 covered-cell masking
 * with concurrent overlapping-span clamping so covered cells never stack or double-render.
 */
export function buildDocumentTableLayout(
  tableId: string,
  blockLookup: (blockId: string) => ArcaBlockNodeSnapshot | null,
  slotChildrenLookup: (parentId: string, slot: string) => readonly string[],
): ArcaDocumentTableLayout {
  const normalizedTableId = normalizeArcaHexId(tableId);
  const tableBlock = blockLookup(normalizedTableId);
  const marginLeft = tableBlock ? readBlockFloatField(tableBlock, "margin_left") : null;

  const columnIds = slotChildrenLookup(normalizedTableId, "columns").map(normalizeArcaHexId);
  const rowIds = slotChildrenLookup(normalizedTableId, "rows").map(normalizeArcaHexId);

  const columns: ArcaTableColumnSpec[] = columnIds.map((colId) => {
    const colBlock = blockLookup(colId);
    return Object.freeze({
      columnId: colId,
      width: colBlock ? readBlockFloatField(colBlock, "width") : null,
    });
  });

  const covered = new Set<string>();
  const rows: ArcaTableRowLayout[] = [];

  for (let rowIndex = 0; rowIndex < rowIds.length; rowIndex += 1) {
    const rowId = rowIds[rowIndex]!;
    const rowBlock = blockLookup(rowId);
    const rowHeight = rowBlock ? readBlockFloatField(rowBlock, "height") : null;
    const cellAttrs = rowBlock ? readBlockMapField(rowBlock, "cell_attributes") : null;

    const rowCells: ArcaTableCellLayout[] = [];

    for (let colIndex = 0; colIndex < columns.length; colIndex += 1) {
      if (covered.has(gridPosKey(rowIndex, colIndex))) {
        continue;
      }
      const colSpec = columns[colIndex]!;
      const colHex = colSpec.columnId;
      let isHeader = false;
      let background: string | null = null;
      const borders: Record<string, FieldView> = {};
      let rawColSpan = 1;
      let rawRowSpan = 1;

      const attrValue = cellAttrs?.get(colHex) ?? null;
      if (attrValue !== null && attrValue.kind === "map") {
        for (const [k, v] of attrValue.value) {
          if (k.kind !== "text") {
            continue;
          }
          switch (k.value) {
            case "header":
              if (v.kind === "bool") {
                isHeader = v.value;
              }
              break;
            case "background":
              if (v.kind === "text") {
                background = v.value;
              }
              break;
            case "col_span": {
              const span = cborIntToSafeNumber(v);
              if (span !== null) {
                rawColSpan = span;
              } else if (v.kind === "uint" || v.kind === "nint") {
                rawColSpan = clampBigIntToInt(v.value, 1, columns.length);
              }
              break;
            }
            case "row_span": {
              const span = cborIntToSafeNumber(v);
              if (span !== null) {
                rawRowSpan = span;
              } else if (v.kind === "uint" || v.kind === "nint") {
                rawRowSpan = clampBigIntToInt(v.value, 1, rowIds.length);
              }
              break;
            }
            case "borders":
              if (v.kind === "map") {
                for (const [sideKey, sideValue] of v.value) {
                  if (sideKey.kind === "text") {
                    borders[sideKey.value] = Object.freeze({
                      kind: "value",
                      isSet: true,
                      value: sideValue,
                    });
                  }
                }
              }
              break;
            default:
              break;
          }
        }
      }

      const maxColSpanByBounds = Math.max(
        1,
        Math.min(rawColSpan, Math.max(1, columns.length - colIndex)),
      );
      let clampedColSpan = 1;
      for (let c = colIndex + 1; c < colIndex + maxColSpanByBounds; c += 1) {
        if (covered.has(gridPosKey(rowIndex, c))) {
          break;
        }
        clampedColSpan += 1;
      }

      const maxRowSpanByBounds = Math.max(
        1,
        Math.min(rawRowSpan, Math.max(1, rowIds.length - rowIndex)),
      );
      let clampedRowSpan = 1;
      rowSpanLoop: for (let r = rowIndex + 1; r < rowIndex + maxRowSpanByBounds; r += 1) {
        for (let c = colIndex; c < colIndex + clampedColSpan; c += 1) {
          if (covered.has(gridPosKey(r, c))) {
            break rowSpanLoop;
          }
        }
        clampedRowSpan += 1;
      }

      if (clampedColSpan > 1 || clampedRowSpan > 1) {
        for (let r = rowIndex; r < rowIndex + clampedRowSpan; r += 1) {
          for (let c = colIndex; c < colIndex + clampedColSpan; c += 1) {
            if (r !== rowIndex || c !== colIndex) {
              covered.add(gridPosKey(r, c));
            }
          }
        }
      }

      rowCells.push(
        Object.freeze({
          id: `${rowId}:${colHex}`,
          rowId,
          columnId: colHex,
          slotName: `cell:${colHex}`,
          rowIndex,
          colIndex,
          rowSpan: clampedRowSpan,
          colSpan: clampedColSpan,
          isHeader,
          background,
          borders: Object.freeze(borders),
        }),
      );
    }

    rows.push(
      Object.freeze({
        rowId,
        rowIndex,
        height: rowHeight,
        cells: Object.freeze(rowCells),
      }),
    );
  }

  return Object.freeze({
    tableId: normalizedTableId,
    marginLeft,
    columns: Object.freeze(columns),
    rows: Object.freeze(rows),
    coveredPositions: covered,
  });
}

// MARK: - Strict ASCII Hex Decoder & Pure Dataset Projections (ADR-0023 D1-D5 & V1-V2)

function asciiHexNibble(code: number): number {
  if (code >= 0x30 && code <= 0x39) {
    return code - 0x30;
  }
  if (code >= 0x61 && code <= 0x66) {
    return code - 0x61 + 10;
  }
  if (code >= 0x41 && code <= 0x46) {
    return code - 0x41 + 10;
  }
  return -1;
}

/**
 * Decodes strictly ASCII hexadecimal bytes without ever throwing.
 * Returns `null` on non-ASCII code points (e.g., `"é"`, `"🚀"`), odd length, or non-hex bytes.
 */
export function decodeStrictAsciiHexBytes(hex: string): Uint8Array | null {
  if (hex.length % 2 !== 0) {
    return null;
  }
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.byteLength; i += 1) {
    const hi = asciiHexNibble(hex.charCodeAt(i * 2));
    const lo = asciiHexNibble(hex.charCodeAt(i * 2 + 1));
    if (hi < 0 || lo < 0) {
      return null;
    }
    out[i] = (hi << 4) | lo;
  }
  return out;
}

function parseDatasetColumns(dataset: ArcaBlockNodeSnapshot): readonly DatasetFieldSpec[] {
  const rawCols = readBlockFieldValue(dataset, "columns");
  if (rawCols === null || rawCols.kind !== "array") {
    return [];
  }
  const result: DatasetFieldSpec[] = [];
  for (const item of rawCols.value) {
    if (item.kind !== "map") {
      continue;
    }
    let fieldId: string | null = null;
    let fieldType: DatasetFieldTypeName | null = null;
    for (const [k, v] of item.value) {
      if (k.kind !== "text") {
        continue;
      }
      if (k.value === "field_id" && v.kind === "text") {
        fieldId = v.value;
      } else if (k.value === "type" && v.kind === "text") {
        if (v.value === "text") {
          fieldType = "Text";
        } else if (v.value === "int") {
          fieldType = "Int";
        }
      }
    }
    if (fieldId !== null && fieldType !== null) {
      result.push(Object.freeze({ fieldId, fieldType }));
    }
  }
  return Object.freeze(result);
}

function parseDatasetCells(
  dataset: ArcaBlockNodeSnapshot,
): Map<string, Map<string, CborValue>> {
  const rows = new Map<string, Map<string, CborValue>>();
  const cellsMap = readBlockMapField(dataset, "cells");
  for (const [keyHex, cellVal] of cellsMap) {
    const keyBytes = decodeStrictAsciiHexBytes(keyHex);
    if (keyBytes === null) {
      continue;
    }
    try {
      const decoded = decodeCborRoot(keyBytes);
      if (
        decoded.kind !== "array" ||
        decoded.value.length !== 2 ||
        decoded.value[0]!.kind !== "text" ||
        decoded.value[1]!.kind !== "text"
      ) {
        continue;
      }
      const rowId = decoded.value[0]!.value;
      const fieldId = decoded.value[1]!.value;
      let row = rows.get(rowId);
      if (!row) {
        row = new Map<string, CborValue>();
        rows.set(rowId, row);
      }
      row.set(fieldId, cellVal);
    } catch {
      continue;
    }
  }
  return rows;
}

/**
 * Pure WASM-free derivation of `ArcaBlockTableProjection` from loaded `core.table-view@1`
 * and `core.dataset@1` block snapshots. Preserves full signed 64-bit `bigint` values.
 */
export function deriveDatasetTableProjection(
  viewId: string,
  blockLookup: (blockId: string) => ArcaBlockNodeSnapshot | null,
): ArcaBlockTableProjection | null {
  const normalizedViewId = normalizeArcaHexId(viewId);
  const view = blockLookup(normalizedViewId);
  if (
    !view ||
    view.typeId !== "core.table-view" ||
    view.lifecycle.state === "tombstoned"
  ) {
    return null;
  }
  const sourceRef = readBlockReferenceField(view, "source");
  if (!sourceRef) {
    return null;
  }
  const dataset = blockLookup(sourceRef.targetComponentIdHex);
  if (
    !dataset ||
    dataset.typeId !== "core.dataset" ||
    dataset.lifecycle.state === "tombstoned"
  ) {
    return null;
  }

  const columns = parseDatasetColumns(dataset);
  if (columns.length === 0) {
    return null;
  }

  const rowsMap = parseDatasetCells(dataset);
  const sortedRowIds = Array.from(rowsMap.keys()).sort(compareUnicodeCodePoints);

  const projectedRows: ArcaBlockTableRow[] = sortedRowIds.map((rowId) => {
    const rowCells = rowsMap.get(rowId)!;
    const cells: ArcaBlockTableCell[] = columns.map((col) => {
      const raw = rowCells.get(col.fieldId);
      if (!raw) {
        return Object.freeze({ fieldId: col.fieldId, value: null });
      }
      let value: ArcaBlockTableCellValue = null;
      if (col.fieldType === "Text" && raw.kind === "text") {
        value = Object.freeze({ kind: "text", value: raw.value });
      } else if (
        col.fieldType === "Int" &&
        (raw.kind === "uint" || raw.kind === "nint")
      ) {
        value = Object.freeze({ kind: "int", value: raw.value });
      }
      return Object.freeze({ fieldId: col.fieldId, value });
    });
    return Object.freeze({ rowId, cells: Object.freeze(cells) });
  });

  return Object.freeze({
    componentId: normalizedViewId,
    datasetId: sourceRef.targetComponentIdHex,
    fields: columns,
    rows: Object.freeze(projectedRows),
  });
}

/**
 * Pure WASM-free derivation of `ArcaBlockChartProjection` from loaded `core.chart-view@1`
 * and `core.dataset@1` block snapshots. Preserves `Int64.min` (`-9223372036854775808n`)
 * via exact `bigint` values and enforces ADR-0023 rule V2.
 */
export function deriveDatasetChartProjection(
  viewId: string,
  blockLookup: (blockId: string) => ArcaBlockNodeSnapshot | null,
): ArcaBlockChartProjection | null {
  const normalizedViewId = normalizeArcaHexId(viewId);
  const view = blockLookup(normalizedViewId);
  if (
    !view ||
    view.typeId !== "core.chart-view" ||
    view.lifecycle.state === "tombstoned"
  ) {
    return null;
  }
  const labelField = readBlockStringField(view, "label_field");
  const valueField = readBlockStringField(view, "value_field");
  if (!labelField || !valueField) {
    return null;
  }
  const sourceRef = readBlockReferenceField(view, "source");
  if (!sourceRef) {
    return null;
  }
  const dataset = blockLookup(sourceRef.targetComponentIdHex);
  if (
    !dataset ||
    dataset.typeId !== "core.dataset" ||
    dataset.lifecycle.state === "tombstoned"
  ) {
    return null;
  }

  const columns = parseDatasetColumns(dataset);
  const typeByField = new Map<string, DatasetFieldTypeName>();
  for (const col of columns) {
    // Deterministic last-wins on duplicate column keys.
    typeByField.set(col.fieldId, col.fieldType);
  }
  // ADR-0023 rule V2: label_field must be "text" and value_field must be "int".
  if (
    typeByField.get(labelField) !== "Text" ||
    typeByField.get(valueField) !== "Int"
  ) {
    return null;
  }

  const rowsMap = parseDatasetCells(dataset);
  const sortedRowIds = Array.from(rowsMap.keys()).sort(compareUnicodeCodePoints);

  const points: ArcaBlockChartPoint[] = [];
  for (const rowId of sortedRowIds) {
    const rowCells = rowsMap.get(rowId)!;
    const lbl = rowCells.get(labelField);
    const val = rowCells.get(valueField);
    if (
      lbl &&
      lbl.kind === "text" &&
      val &&
      (val.kind === "uint" || val.kind === "nint")
    ) {
      points.push(
        Object.freeze({
          rowId,
          label: lbl.value,
          value: val.value,
        }),
      );
    }
  }

  return Object.freeze({
    componentId: normalizedViewId,
    datasetId: sourceRef.targetComponentIdHex,
    labelFieldId: labelField,
    valueFieldId: valueField,
    points: Object.freeze(points),
  });
}

// MARK: - Remote Media URL Allowlist

/**
 * Restricts remote media and link URLs strictly to `http:` / `https:` with a non-empty hostname.
 * Rejects `javascript:`, `file:`, `data:`, `vbscript:`, schemeless paths, and malformed URLs.
 */
export function validateRemoteMediaUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || !/^https?:\/\/[^/\s?#\\]/i.test(trimmed)) {
    return null;
  }
  try {
    const parsed = new URL(trimmed);
    const protocol = parsed.protocol.toLowerCase();
    if (protocol !== "http:" && protocol !== "https:") {
      return null;
    }
    if (parsed.hostname.length === 0) {
      return null;
    }
    return parsed.href;
  } catch {
    return null;
  }
}

// MARK: - Link Scheme Allowlist

/** URL schemes a rendered `core.link` mark may use unless the host configures `linkSchemes`. */
export const DEFAULT_ARCA_LINK_SCHEMES: readonly string[] = Object.freeze([
  "http",
  "https",
  "mailto",
  "tel",
]);

/** Schemes that are refused even when a host lists them. */
const ALWAYS_REFUSED_LINK_SCHEMES: ReadonlySet<string> = new Set([
  "javascript",
  "data",
  "vbscript",
]);

function normalizeLinkSchemeName(raw: string): string {
  return raw.trim().toLowerCase().replace(/:$/, "");
}

/**
 * The one predicate for link URLs (rendered `core.link` marks, pasted `<a href>`, auto-link over a
 * selection). The URL is parsed first, so tricks such as embedded tabs or newlines cannot hide a
 * script scheme; the returned value is the normalized `URL.href`, never the raw input. `http` and
 * `https` keep the strict rule of `validateRemoteMediaUrl` (explicit `//` and a non-empty host); every
 * other scheme needs a non-empty remainder (`mailto:` alone is refused). `javascript`, `data` and
 * `vbscript` are refused whatever the list says. Entries of `schemes` are compared case-insensitively
 * and a trailing colon is ignored. An empty list refuses every link.
 */
export function validateArcaLinkUrl(
  raw: string,
  schemes: readonly string[] = DEFAULT_ARCA_LINK_SCHEMES,
): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return null;
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  const scheme = parsed.protocol.slice(0, -1).toLowerCase();
  if (scheme.length === 0 || ALWAYS_REFUSED_LINK_SCHEMES.has(scheme)) {
    return null;
  }
  let allowed = false;
  for (const entry of schemes) {
    if (normalizeLinkSchemeName(entry) === scheme) {
      allowed = true;
      break;
    }
  }
  if (!allowed) {
    return null;
  }
  if (scheme === "http" || scheme === "https") {
    if (!/^https?:\/\/[^/\s?#\\]/i.test(trimmed) || parsed.hostname.length === 0) {
      return null;
    }
  } else if (parsed.href.length <= parsed.protocol.length) {
    return null;
  }
  return parsed.href;
}
