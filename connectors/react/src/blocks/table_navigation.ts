import {
  normalizeArcaHexId,
  type ArcaBlockNodeSnapshot,
  type ArcaDocumentTableLayout,
  type ArcaTableCellLayout,
} from "./types";

const CELL_SLOT_PREFIX = "cell:";
const MAX_ANCESTOR_DEPTH = 64;

/** The table cell that contains a block, found by walking the block's parent chain. */
export interface ArcaEnclosingTableCell {
  readonly tableId: string;
  readonly rowId: string;
  readonly columnId: string;
  readonly slotName: string;
  /** The block that sits directly in the cell slot (the block itself, or the ancestor that contains it). */
  readonly topBlockId: string;
}

/** Direction of a table cell step. `next` and `previous` follow grid order; `below` and `above` keep the column. */
export type ArcaTableCellStep = "next" | "previous" | "below" | "above";

/**
 * Walks from `blockId` up through slot parents until a slot named `cell:<columnId>` of a
 * `core.table-row` that sits in the `rows` slot of a `core.table` is found. Returns `null` for
 * blocks that are not inside a table cell, detached blocks and broken parent chains.
 */
export function findEnclosingTableCell(
  getBlock: (blockId: string) => ArcaBlockNodeSnapshot | null,
  blockId: string,
): ArcaEnclosingTableCell | null {
  let currentId = normalizeArcaHexId(blockId);
  for (let depth = 0; depth < MAX_ANCESTOR_DEPTH; depth += 1) {
    const block = getBlock(currentId);
    if (block === null || block.lifecycle.state !== "attached") {
      return null;
    }
    const target = block.lifecycle.target;
    if (target.kind !== "slot") {
      return null;
    }
    const parentId = normalizeArcaHexId(target.parentIdHex);
    const parent = getBlock(parentId);
    if (parent === null) {
      return null;
    }
    if (target.slot.startsWith(CELL_SLOT_PREFIX) && parent.typeId === "core.table-row") {
      if (parent.lifecycle.state !== "attached") {
        return null;
      }
      const rowTarget = parent.lifecycle.target;
      if (rowTarget.kind !== "slot" || rowTarget.slot !== "rows") {
        return null;
      }
      const tableId = normalizeArcaHexId(rowTarget.parentIdHex);
      const table = getBlock(tableId);
      if (table === null || table.typeId !== "core.table") {
        return null;
      }
      return Object.freeze({
        tableId,
        rowId: parentId,
        columnId: normalizeArcaHexId(target.slot.slice(CELL_SLOT_PREFIX.length)),
        slotName: target.slot,
        topBlockId: currentId,
      });
    }
    currentId = parentId;
  }
  return null;
}

/**
 * Resolves the neighbour of the cell identified by `from` in a derived table layout.
 * `next` and `previous` walk the non-covered cells in row order; `below` and `above` pick the
 * cell whose span covers the row after (or before) the origin cell in the origin's first column.
 * Returns `null` at the table edge or when `from` is not a rendered cell of the layout.
 */
export function resolveTableCellStep(
  layout: ArcaDocumentTableLayout,
  from: { readonly rowId: string; readonly columnId: string },
  step: ArcaTableCellStep,
): ArcaTableCellLayout | null {
  const rowId = normalizeArcaHexId(from.rowId);
  const columnId = normalizeArcaHexId(from.columnId);
  const ordered: ArcaTableCellLayout[] = [];
  for (const row of layout.rows) {
    for (const cell of row.cells) {
      ordered.push(cell);
    }
  }
  const index = ordered.findIndex(
    (cell) =>
      normalizeArcaHexId(cell.rowId) === rowId &&
      normalizeArcaHexId(cell.columnId) === columnId,
  );
  if (index < 0) {
    return null;
  }
  const origin = ordered[index]!;
  if (step === "next") {
    return ordered[index + 1] ?? null;
  }
  if (step === "previous") {
    return index > 0 ? ordered[index - 1]! : null;
  }
  const targetRow = step === "below" ? origin.rowIndex + origin.rowSpan : origin.rowIndex - 1;
  if (targetRow < 0 || targetRow >= layout.rows.length) {
    return null;
  }
  for (const cell of ordered) {
    if (
      cell.rowIndex <= targetRow &&
      targetRow < cell.rowIndex + cell.rowSpan &&
      cell.colIndex <= origin.colIndex &&
      origin.colIndex < cell.colIndex + cell.colSpan
    ) {
      return cell;
    }
  }
  return null;
}

/** Collects `rootIds` and every block below them through all slots (cycle safe), normalized. */
export function collectBlockSubtreeIds(
  getBlock: (blockId: string) => ArcaBlockNodeSnapshot | null,
  rootIds: readonly string[],
): ReadonlySet<string> {
  const seen = new Set<string>();
  const pending = rootIds.map(normalizeArcaHexId);
  while (pending.length > 0) {
    const id = pending.pop()!;
    if (seen.has(id)) {
      continue;
    }
    seen.add(id);
    const block = getBlock(id);
    if (block === null) {
      continue;
    }
    for (const children of block.slots.values()) {
      for (const child of children) {
        pending.push(normalizeArcaHexId(child));
      }
    }
  }
  return seen;
}
