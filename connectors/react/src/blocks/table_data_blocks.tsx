import React, {
  createElement,
  useCallback,
  useRef,
  useSyncExternalStore,
  type CSSProperties,
} from "react";

import {
  decodeCborRoot,
  type CborValue,
  type DatasetFieldSpec,
  type FieldView,
} from "@arca9/collab/client";

import {
  buildDocumentTableLayout,
  compareUnicodeCodePoints,
  decodeStrictAsciiHexBytes,
} from "./derivations";
import type { ArcaBlockRenderContext, ArcaBlockRendererRegistry } from "./registry";
import { arcaStyled, resolveThemeChartColor, sanitizeCssColor } from "./theme";
import {
  getBlockSlotChildren,
  getBlockSortedSlotNames,
  normalizeArcaHexId,
  readBlockFieldValue,
  readBlockFloatField,
  readBlockMapField,
  readBlockStringField,
  type ArcaBlockChartPoint,
  type ArcaBlockNodeSnapshot,
  type ArcaBlockTableCellValue,
} from "./types";

// MARK: - 1, 2, 3. core.table@1, core.table-column@1, core.table-row@1

function resolveBorderCss(borders: Readonly<Record<string, FieldView>>): string | null {
  for (const side of ["top", "right", "bottom", "left"]) {
    const field = borders[side];
    if (!field || field.kind !== "value" || !field.isSet) {
      continue;
    }
    if (field.value.kind === "text") {
      return sanitizeCssColor(field.value.value);
    }
    if (field.value.kind === "map") {
      for (const [k, v] of field.value.value) {
        if (k.kind === "text" && k.value === "color" && v.kind === "text") {
          const color = sanitizeCssColor(v.value);
          if (color) {
            return color;
          }
        }
      }
    }
  }
  return null;
}

function ArcaDocumentTableBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { block, blockId, dataSource, unstyled } = context;
  const columnIds = getBlockSlotChildren(block, "columns");
  const rowIds = getBlockSlotChildren(block, "rows");
  const childIdsKey = `${blockId}|${columnIds.join(",")}|${rowIds.join(",")}`;

  const snapshotCacheRef = useRef<{
    readonly key: string;
    readonly refs: readonly (ArcaBlockNodeSnapshot | null)[];
  } | null>(null);

  // Subscribe ONLY to this table's own column & row blocks with a ref-keyed snapshot
  // cache inside getSnapshot so torn reads between render and commit are impossible.
  const subscribeChildren = useCallback(
    (listener: () => void) => {
      const unsubs: Array<() => void> = [];
      for (const colId of columnIds) {
        unsubs.push(dataSource.subscribeBlock(colId, listener));
      }
      for (const rowId of rowIds) {
        unsubs.push(dataSource.subscribeBlock(rowId, listener));
      }
      return () => {
        for (const unsub of unsubs) {
          unsub();
        }
      };
    },
    [dataSource, childIdsKey],
  );
  const getChildrenSnapshot = useCallback((): readonly (ArcaBlockNodeSnapshot | null)[] => {
    const nextRefs: Array<ArcaBlockNodeSnapshot | null> = [
      dataSource.getBlock(blockId),
    ];
    for (const colId of columnIds) {
      nextRefs.push(dataSource.getBlock(colId));
    }
    for (const rowId of rowIds) {
      nextRefs.push(dataSource.getBlock(rowId));
    }
    const prev = snapshotCacheRef.current;
    if (
      prev !== null &&
      prev.key === childIdsKey &&
      prev.refs.length === nextRefs.length &&
      prev.refs.every((entry, idx) => Object.is(entry, nextRefs[idx]))
    ) {
      return prev.refs;
    }
    const frozen = Object.freeze(nextRefs);
    snapshotCacheRef.current = { key: childIdsKey, refs: frozen };
    return frozen;
  }, [blockId, dataSource, childIdsKey]);
  useSyncExternalStore(
    subscribeChildren,
    getChildrenSnapshot,
    getChildrenSnapshot,
  );

  const layout = buildDocumentTableLayout(
    blockId,
    (id) => dataSource.getBlock(id),
    (parentId, slot) => dataSource.getSlotChildren(parentId, slot),
  );

  const marginLeft =
    layout.marginLeft !== null && Number.isFinite(layout.marginLeft) && layout.marginLeft > 0
      ? layout.marginLeft
      : 0;

  if (layout.columns.length === 0 || layout.rows.length === 0) {
    return createElement(
      "div",
      {
        "data-arca-block-id": blockId,
        "data-arca-block-type": block.typeId,
        "data-arca-table-empty": "true",
        style: arcaStyled(unstyled, {
          padding: "12px",
          borderRadius: "var(--arca-radius, 8px)",
          border: "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
          background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
          fontSize: "var(--arca-caption-font-size, 12px)",
          color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
          marginInlineStart: marginLeft > 0 ? `${marginLeft}px` : undefined,
        }),
      },
      "Empty table",
    );
  }

  return createElement(
    "div",
    {
      "data-arca-block-id": blockId,
      "data-arca-block-type": block.typeId,
      "data-arca-table": "true",
      style: arcaStyled(unstyled, {
        overflowX: "auto",
        marginInlineStart: marginLeft > 0 ? `${marginLeft}px` : undefined,
      }),
    },
    createElement(
      "table",
      {
        "data-arca-table-grid": "true",
        style: arcaStyled(unstyled, {
          width: "100%",
          borderCollapse: "collapse",
          tableLayout: "fixed",
          border: "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
        }),
      },
      createElement(
        "colgroup",
        null,
        ...layout.columns.map((col) => {
          const safeWidth =
            col.width !== null && Number.isFinite(col.width) && col.width > 0
              ? `${Math.min(640, Math.max(60, col.width))}px`
              : undefined;
          return createElement("col", {
            key: col.columnId,
            "data-arca-table-col-id": col.columnId,
            style: arcaStyled(unstyled, safeWidth ? { width: safeWidth } : {}),
          });
        }),
      ),
      createElement(
        "tbody",
        null,
        ...layout.rows.map((row) => {
          const safeHeight =
            row.height !== null && Number.isFinite(row.height) && row.height > 0
              ? `${Math.min(480, Math.max(28, row.height))}px`
              : undefined;
          return createElement(
            "tr",
            {
              key: row.rowId,
              "data-arca-table-row-id": row.rowId,
              style: arcaStyled(
                unstyled,
                safeHeight ? { height: safeHeight } : {},
              ),
            },
            ...row.cells.map((cell) => {
              const cellChildren = dataSource.getSlotChildren(
                cell.rowId,
                cell.slotName,
              );
              const safeBg = sanitizeCssColor(cell.background);
              const borderColor = resolveBorderCss(cell.borders);
              const cellTag = cell.isHeader ? "th" : "td";
              const cellStyle: CSSProperties = {
                verticalAlign: "top",
                textAlign: "start",
                padding: "7px 10px",
                border: `1px solid ${borderColor ?? "var(--arca-table-border, rgba(128, 128, 128, 0.28))"}`,
                background:
                  safeBg ??
                  (cell.isHeader
                    ? "var(--arca-table-header-bg, rgba(128, 128, 128, 0.11))"
                    : "var(--arca-surface-elevated, transparent)"),
                fontWeight: cell.isHeader ? 600 : undefined,
              };

              return createElement(
                cellTag,
                {
                  key: cell.id,
                  colSpan: cell.colSpan > 1 ? cell.colSpan : undefined,
                  rowSpan: cell.rowSpan > 1 ? cell.rowSpan : undefined,
                  "data-arca-table-cell": cell.slotName,
                  "data-arca-table-header": cell.isHeader ? "true" : undefined,
                  style: arcaStyled(unstyled, cellStyle),
                },
                ...cellChildren.map((childId) =>
                  createElement(
                    React.Fragment,
                    { key: normalizeArcaHexId(childId) },
                    context.renderBlock(childId),
                  ),
                ),
              );
            }),
          );
        }),
      ),
    ),
  );
}

function ArcaTableColumnStandaloneBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const width = readBlockFloatField(context.block, "width");
  const label =
    width !== null && Number.isFinite(width) && width > 0
      ? `${Math.round(width)} px`
      : "auto";
  return createElement(
    "div",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      style: arcaStyled(context.unstyled, {
        display: "inline-flex",
        padding: "4px 8px",
        borderRadius: "var(--arca-radius-sm, 5px)",
        background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
        fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
        fontSize: "var(--arca-caption-font-size, 12px)",
        color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
      }),
    },
    `Table Column (${label})`,
  );
}

function ArcaTableRowStandaloneBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const cellSlots = getBlockSortedSlotNames(context.block).filter((name) =>
    name.startsWith("cell:"),
  );
  return createElement(
    "div",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      style: arcaStyled(context.unstyled, {
        display: "flex",
        gap: "8px",
        alignItems: "flex-start",
      }),
    },
    cellSlots.length === 0
      ? createElement("span", null, "Table Row")
      : cellSlots.map((slotName) =>
          createElement(
            "div",
            {
              key: slotName,
              style: arcaStyled(context.unstyled, {
                flex: "1 1 0%",
                padding: "6px",
                border:
                  "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
                borderRadius: "var(--arca-radius-sm, 5px)",
              }),
            },
            context.renderSlot(slotName),
          ),
        ),
  );
}

// MARK: - 4. core.dataset@1

function parseRawDataset(block: ArcaBlockNodeSnapshot): {
  readonly columns: readonly DatasetFieldSpec[];
  readonly rows: ReadonlyArray<{
    readonly rowId: string;
    readonly cells: ReadonlyMap<string, CborValue>;
  }>;
} {
  const columns: DatasetFieldSpec[] = [];
  const rawCols = readBlockFieldValue(block, "columns");
  if (rawCols && rawCols.kind === "array") {
    for (const item of rawCols.value) {
      if (item.kind !== "map") {
        continue;
      }
      let fieldId: string | null = null;
      let fieldType: "Text" | "Int" | null = null;
      for (const [k, v] of item.value) {
        if (k.kind !== "text") {
          continue;
        }
        if (k.value === "field_id" && v.kind === "text") {
          fieldId = v.value;
        } else if (k.value === "type" && v.kind === "text") {
          if (v.value === "text") fieldType = "Text";
          else if (v.value === "int") fieldType = "Int";
        }
      }
      if (fieldId !== null && fieldType !== null) {
        columns.push(Object.freeze({ fieldId, fieldType }));
      }
    }
  }

  const rowsMap = new Map<string, Map<string, CborValue>>();
  for (const [keyHex, value] of readBlockMapField(block, "cells")) {
    const bytes = decodeStrictAsciiHexBytes(keyHex);
    if (!bytes) {
      continue;
    }
    try {
      const decoded = decodeCborRoot(bytes);
      if (
        decoded.kind === "array" &&
        decoded.value.length === 2 &&
        decoded.value[0]!.kind === "text" &&
        decoded.value[1]!.kind === "text"
      ) {
        const rowId = decoded.value[0]!.value;
        const fieldId = decoded.value[1]!.value;
        let row = rowsMap.get(rowId);
        if (!row) {
          row = new Map();
          rowsMap.set(rowId, row);
        }
        row.set(fieldId, value);
      }
    } catch {
      continue;
    }
  }

  const sortedRowIds = Array.from(rowsMap.keys()).sort(compareUnicodeCodePoints);
  return {
    columns,
    rows: sortedRowIds.map((rowId) => ({
      rowId,
      cells: rowsMap.get(rowId)!,
    })),
  };
}

function formatCborCell(val: CborValue | undefined): string {
  if (!val) {
    return "—";
  }
  switch (val.kind) {
    case "text":
      return val.value;
    case "uint":
    case "nint":
      return val.value.toString();
    case "bool":
      return val.value ? "true" : "false";
    default:
      return "—";
  }
}

function ArcaDatasetBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { block, blockId, unstyled } = context;
  const parsed = parseRawDataset(block);

  return createElement(
    "div",
    {
      "data-arca-block-id": blockId,
      "data-arca-block-type": block.typeId,
      "data-arca-dataset": "true",
      style: arcaStyled(unstyled, {
        borderRadius: "var(--arca-radius, 8px)",
        border: "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
        overflow: "hidden",
      }),
    },
    createElement(
      "div",
      {
        "data-arca-dataset-header": "true",
        style: arcaStyled(unstyled, {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "6px 12px",
          borderBottom:
            "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
          background: "var(--arca-code-header-bg, rgba(128, 128, 128, 0.12))",
          fontSize: "var(--arca-caption-font-size, 12px)",
          color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
        }),
      },
      createElement("span", null, "Dataset"),
      createElement(
        "span",
        {
          style: arcaStyled(unstyled, {
            fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          }),
        },
        `${parsed.columns.length} cols · ${parsed.rows.length} rows`,
      ),
    ),
    parsed.columns.length === 0
      ? createElement(
          "div",
          {
            style: arcaStyled(unstyled, {
              padding: "12px",
              fontSize: "var(--arca-caption-font-size, 12px)",
              color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
            }),
          },
          "No schema columns defined.",
        )
      : createElement(
          "div",
          { style: arcaStyled(unstyled, { overflowX: "auto" }) },
          createElement(
            "table",
            {
              style: arcaStyled(unstyled, {
                width: "100%",
                borderCollapse: "collapse",
                fontSize: "var(--arca-caption-font-size, 12px)",
              }),
            },
            createElement(
              "thead",
              null,
              createElement(
                "tr",
                null,
                createElement(
                  "th",
                  {
                    style: arcaStyled(unstyled, {
                      textAlign: "start",
                      padding: "6px 10px",
                      background:
                        "var(--arca-table-header-bg, rgba(128, 128, 128, 0.11))",
                      borderBottom:
                        "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
                    }),
                  },
                  "Row",
                ),
                ...parsed.columns.map((col) =>
                  createElement(
                    "th",
                    {
                      key: col.fieldId,
                      "data-field-type": col.fieldType,
                      style: arcaStyled(unstyled, {
                        textAlign: "start",
                        padding: "6px 10px",
                        background:
                          "var(--arca-table-header-bg, rgba(128, 128, 128, 0.11))",
                        borderBottom:
                          "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
                      }),
                    },
                    `${col.fieldId} (${col.fieldType})`,
                  ),
                ),
              ),
            ),
            createElement(
              "tbody",
              null,
              ...parsed.rows.map((row) =>
                createElement(
                  "tr",
                  { key: row.rowId, "data-row-id": row.rowId },
                  createElement(
                    "td",
                    {
                      style: arcaStyled(unstyled, {
                        padding: "6px 10px",
                        fontFamily:
                          "var(--arca-font-mono, ui-monospace, monospace)",
                        borderBottom:
                          "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.20))",
                      }),
                    },
                    row.rowId,
                  ),
                  ...parsed.columns.map((col) =>
                    createElement(
                      "td",
                      {
                        key: col.fieldId,
                        style: arcaStyled(unstyled, {
                          padding: "6px 10px",
                          fontVariantNumeric:
                            col.fieldType === "Int" ? "tabular-nums" : undefined,
                          borderBottom:
                            "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.20))",
                        }),
                      },
                      formatCborCell(row.cells.get(col.fieldId)),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
  );
}

// MARK: - 5. core.table-view@1

function formatProjectedCell(val: ArcaBlockTableCellValue): string {
  if (!val) {
    return "—";
  }
  return val.kind === "int" ? val.value.toString() : val.value;
}

function ArcaTableViewBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { block, blockId, dataSource, unstyled } = context;

  const subscribe = useCallback(
    (listener: () => void) =>
      dataSource.subscribeTableProjection(blockId, listener),
    [dataSource, blockId],
  );
  const getProjection = useCallback(
    () => dataSource.getTableProjection(blockId),
    [dataSource, blockId],
  );
  const projection = useSyncExternalStore(
    subscribe,
    getProjection,
    getProjection,
  );

  return createElement(
    "div",
    {
      "data-arca-block-id": blockId,
      "data-arca-block-type": block.typeId,
      "data-arca-table-view": "true",
      style: arcaStyled(unstyled, {
        borderRadius: "var(--arca-radius, 8px)",
        border: "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
        overflow: "hidden",
      }),
    },
    createElement(
      "div",
      {
        style: arcaStyled(unstyled, {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "6px 12px",
          borderBottom:
            "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
          background: "var(--arca-code-header-bg, rgba(128, 128, 128, 0.12))",
          fontSize: "var(--arca-caption-font-size, 12px)",
          color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
        }),
      },
      createElement("span", null, "Table View"),
      projection
        ? createElement(
            "span",
            {
              style: arcaStyled(unstyled, {
                fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
              }),
            },
            `${projection.rows.length} ${projection.rows.length === 1 ? "row" : "rows"}`,
          )
        : null,
    ),
    projection && projection.fields.length > 0
      ? createElement(
          "div",
          { style: arcaStyled(unstyled, { overflowX: "auto" }) },
          createElement(
            "table",
            {
              style: arcaStyled(unstyled, {
                width: "100%",
                borderCollapse: "collapse",
                fontSize: "var(--arca-caption-font-size, 12px)",
              }),
            },
            createElement(
              "thead",
              null,
              createElement(
                "tr",
                null,
                ...projection.fields.map((field) =>
                  createElement(
                    "th",
                    {
                      key: field.fieldId,
                      "data-field-type": field.fieldType,
                      style: arcaStyled(unstyled, {
                        textAlign: field.fieldType === "Int" ? "end" : "start",
                        padding: "6px 10px",
                        background:
                          "var(--arca-table-header-bg, rgba(128, 128, 128, 0.11))",
                        borderBottom:
                          "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.28))",
                      }),
                    },
                    field.fieldId,
                  ),
                ),
              ),
            ),
            createElement(
              "tbody",
              null,
              ...projection.rows.map((row) =>
                createElement(
                  "tr",
                  { key: row.rowId, "data-row-id": row.rowId },
                  ...projection.fields.map((field, colIdx) => {
                    const cell = row.cells[colIdx];
                    return createElement(
                      "td",
                      {
                        key: field.fieldId,
                        style: arcaStyled(unstyled, {
                          textAlign: field.fieldType === "Int" ? "end" : "start",
                          padding: "6px 10px",
                          fontVariantNumeric:
                            field.fieldType === "Int" ? "tabular-nums" : undefined,
                          borderBottom:
                            "1px solid var(--arca-table-border, rgba(128, 128, 128, 0.20))",
                        }),
                      },
                      formatProjectedCell(cell?.value ?? null),
                    );
                  }),
                ),
              ),
            ),
          ),
        )
      : createElement(
          "div",
          {
            style: arcaStyled(unstyled, {
              padding: "12px",
              fontSize: "var(--arca-caption-font-size, 12px)",
              color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
            }),
          },
          "Table projection unavailable.",
        ),
  );
}

// MARK: - 6. core.chart-view@1 (BigInt-Safe Bar Chart)

export interface ArcaChartBarMetric {
  readonly fraction: number;
  readonly isNegative: boolean;
  readonly isZero: boolean;
  readonly formattedValue: string;
}

/**
 * Exact `BigInt` magnitude bar calculation so `Int64.min` (`-9223372036854775808n`)
 * NEVER overflows or loses sign, `0n` stays strictly `0` (clean baseline), and
 * negative points are cleanly flagged.
 */
export function computeChartBarMetrics(
  points: readonly ArcaBlockChartPoint[],
): readonly ArcaChartBarMetric[] {
  let maxMagnitude = 1n;
  for (const point of points) {
    const absVal = point.value < 0n ? -point.value : point.value;
    if (absVal > maxMagnitude) {
      maxMagnitude = absVal;
    }
  }

  return Object.freeze(
    points.map((point) => {
      const isZero = point.value === 0n;
      const isNegative = point.value < 0n;
      let fraction = 0;
      if (!isZero) {
        const absVal = isNegative ? -point.value : point.value;
        // Scaled integer division avoids BigInt->Number overflow on arbitrary magnitudes
        const basisPoints = (absVal * 10000n) / maxMagnitude;
        const clamped = Number(basisPoints) / 10000;
        fraction = Number.isFinite(clamped)
          ? Math.min(1, Math.max(0, clamped))
          : 0;
      }
      return Object.freeze({
        fraction,
        isNegative,
        isZero,
        formattedValue: point.value.toString(),
      });
    }),
  );
}

function ArcaChartViewBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { block, blockId, dataSource, theme, unstyled } = context;
  const labelField = readBlockStringField(block, "label_field") ?? "label";
  const valueField = readBlockStringField(block, "value_field") ?? "value";

  const subscribe = useCallback(
    (listener: () => void) =>
      dataSource.subscribeChartProjection(blockId, listener),
    [dataSource, blockId],
  );
  const getProjection = useCallback(
    () => dataSource.getChartProjection(blockId),
    [dataSource, blockId],
  );
  const projection = useSyncExternalStore(
    subscribe,
    getProjection,
    getProjection,
  );

  const points = projection?.points ?? [];
  const metrics = computeChartBarMetrics(points);

  return createElement(
    "div",
    {
      "data-arca-block-id": blockId,
      "data-arca-block-type": block.typeId,
      "data-arca-chart-view": "true",
      style: arcaStyled(unstyled, {
        borderRadius: "var(--arca-radius, 8px)",
        border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
        overflow: "hidden",
      }),
    },
    createElement(
      "div",
      {
        style: arcaStyled(unstyled, {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "6px 12px",
          borderBottom: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
          background: "var(--arca-code-header-bg, rgba(128, 128, 128, 0.12))",
          fontSize: "var(--arca-caption-font-size, 12px)",
          color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
        }),
      },
      createElement("span", null, "Chart View"),
      createElement(
        "span",
        {
          style: arcaStyled(unstyled, {
            fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          }),
        },
        `${projection?.labelFieldId ?? labelField} → ${projection?.valueFieldId ?? valueField}`,
      ),
    ),
    points.length > 0
      ? createElement(
          "div",
          {
            role: "list",
            "aria-label": "Chart bars",
            style: arcaStyled(unstyled, {
              display: "flex",
              flexDirection: "column",
              gap: "8px",
              padding: "12px",
            }),
          },
          ...points.map((point, index) => {
            const metric = metrics[index]!;
            const barColor = metric.isNegative
              ? "var(--arca-danger, #dc2626)"
              : resolveThemeChartColor(theme, index);
            const widthPct = metric.isZero
              ? 0
              : Math.max(2, metric.fraction * 100);

            return createElement(
              "div",
              {
                key: point.rowId,
                role: "listitem",
                "data-arca-chart-row": point.rowId,
                "data-arca-chart-bar-zero": metric.isZero ? "true" : undefined,
                "data-arca-chart-bar-negative": metric.isNegative
                  ? "true"
                  : undefined,
                style: arcaStyled(unstyled, {
                  display: "grid",
                  gridTemplateColumns: "minmax(72px, 110px) 1fr auto",
                  alignItems: "center",
                  gap: "10px",
                  fontSize: "var(--arca-caption-font-size, 12px)",
                }),
              },
              createElement(
                "span",
                {
                  "data-arca-chart-label": "true",
                  style: arcaStyled(unstyled, {
                    textAlign: "end",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                    fontWeight: 500,
                  }),
                },
                point.label,
              ),
              createElement(
                "div",
                {
                  "data-arca-chart-track": "true",
                  style: arcaStyled(unstyled, {
                    height: "18px",
                    borderRadius: "4px",
                    background:
                      "var(--arca-surface-subtle, rgba(128, 128, 128, 0.12))",
                    display: "flex",
                    alignItems: "center",
                    overflow: "hidden",
                  }),
                },
                metric.isZero
                  ? createElement("span", {
                      "data-arca-chart-baseline": "true",
                      style: arcaStyled(unstyled, {
                        display: "block",
                        width: "2px",
                        height: "100%",
                        background:
                          "var(--arca-text-muted, rgba(128, 128, 128, 0.65))",
                      }),
                    })
                  : createElement("span", {
                      "data-arca-chart-fill": "true",
                      "data-arca-chart-sign": metric.isNegative
                        ? "negative"
                        : "positive",
                      style: arcaStyled(unstyled, {
                        display: "block",
                        width: `${widthPct}%`,
                        height: "100%",
                        borderRadius: "4px",
                        background: barColor,
                      }),
                    }),
              ),
              createElement(
                "span",
                {
                  "data-arca-chart-value": metric.formattedValue,
                  style: arcaStyled(unstyled, {
                    display: "inline-flex",
                    alignItems: "center",
                    gap: "4px",
                    fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
                    fontVariantNumeric: "tabular-nums",
                    color: metric.isNegative
                      ? "var(--arca-danger, #dc2626)"
                      : "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                  }),
                },
                metric.isNegative
                  ? createElement(
                      "span",
                      {
                        "aria-hidden": "true",
                        "data-arca-chart-minus-badge": "true",
                        style: arcaStyled(unstyled, {
                          padding: "0 4px",
                          borderRadius: "999px",
                          background: "rgba(220, 38, 38, 0.14)",
                          fontWeight: 700,
                        }),
                      },
                      "−",
                    )
                  : null,
                metric.formattedValue,
              ),
            );
          }),
        )
      : createElement(
          "div",
          {
            style: arcaStyled(unstyled, {
              padding: "12px",
              fontSize: "var(--arca-caption-font-size, 12px)",
              color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
            }),
          },
          projection === null
            ? "Chart projection unavailable."
            : "Dataset has no chartable data points yet.",
        ),
  );
}

/** Registers all 6 official table & data block renderers (`@1`). */
export function registerOfficialTableAndDataBlocks(
  registry: ArcaBlockRendererRegistry,
): void {
  registry.register(
    "core.table",
    (context) => createElement(ArcaDocumentTableBlock, { context }),
    1,
  );
  registry.register(
    "core.table-column",
    (context) => createElement(ArcaTableColumnStandaloneBlock, { context }),
    1,
  );
  registry.register(
    "core.table-row",
    (context) => createElement(ArcaTableRowStandaloneBlock, { context }),
    1,
  );
  registry.register(
    "core.dataset",
    (context) => createElement(ArcaDatasetBlock, { context }),
    1,
  );
  registry.register(
    "core.table-view",
    (context) => createElement(ArcaTableViewBlock, { context }),
    1,
  );
  registry.register(
    "core.chart-view",
    (context) => createElement(ArcaChartViewBlock, { context }),
    1,
  );
}
