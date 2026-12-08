import assert from "node:assert/strict";
import test, { describe } from "node:test";

import type { PlacementTarget } from "@arca9/collab/client";

import {
  collectBlockSubtreeIds,
  findEnclosingTableCell,
  resolveTableCellStep,
  type ArcaBlockNodeSnapshot,
  type ArcaDocumentTableLayout,
  type ArcaTableCellLayout,
} from "./blocks";

function cell(rowIndex: number, colIndex: number, rowSpan = 1, colSpan = 1): ArcaTableCellLayout {
  const rowId = `r${rowIndex}`;
  const columnId = `c${colIndex}`;
  return {
    id: `${rowId}:${columnId}`,
    rowId,
    columnId,
    slotName: `cell:${columnId}`,
    rowIndex,
    colIndex,
    rowSpan,
    colSpan,
    isHeader: false,
    background: null,
    borders: {},
  };
}

function layoutOf(
  rows: ReadonlyArray<readonly ArcaTableCellLayout[]>,
  columnCount: number,
): ArcaDocumentTableLayout {
  return {
    tableId: "t1",
    marginLeft: null,
    columns: Array.from({ length: columnCount }, (_, index) => ({ columnId: `c${index}`, width: null })),
    rows: rows.map((cells, rowIndex) => ({ rowId: `r${rowIndex}`, rowIndex, height: null, cells })),
    coveredPositions: new Set<string>(),
  };
}

function grid(rowCount: number, columnCount: number): ArcaTableCellLayout[][] {
  return Array.from({ length: rowCount }, (_, r) =>
    Array.from({ length: columnCount }, (_, c) => cell(r, c)),
  );
}

const at = (r: number, c: number) => ({ rowId: `r${r}`, columnId: `c${c}` });

function snapshot(
  id: string,
  typeId: string,
  target: PlacementTarget | null,
  slots: ReadonlyArray<readonly [string, readonly string[]]> = [],
): ArcaBlockNodeSnapshot {
  return {
    id,
    typeId,
    schemaVersion: 1,
    lifecycle: target === null ? { state: "detached" } : { state: "attached", target, index: 0 },
    fields: new Map(),
    slots: new Map(slots),
  };
}

function lookup(
  blocks: readonly ArcaBlockNodeSnapshot[],
): (id: string) => ArcaBlockNodeSnapshot | null {
  const byId = new Map(blocks.map((block) => [block.id, block] as const));
  return (id) => byId.get(id) ?? null;
}

describe("G7 table cell stepping", () => {
  test("next and previous follow row order and stop at the table edges", () => {
    const layout = layoutOf(grid(3, 3), 3);
    assert.equal(resolveTableCellStep(layout, at(0, 0), "next")?.id, "r0:c1");
    assert.equal(resolveTableCellStep(layout, at(0, 2), "next")?.id, "r1:c0");
    assert.equal(resolveTableCellStep(layout, at(2, 2), "next"), null);
    assert.equal(resolveTableCellStep(layout, at(1, 0), "previous")?.id, "r0:c2");
    assert.equal(resolveTableCellStep(layout, at(0, 0), "previous"), null);
  });

  test("below and above keep the column and stop at the table edges", () => {
    const layout = layoutOf(grid(3, 3), 3);
    assert.equal(resolveTableCellStep(layout, at(0, 1), "below")?.id, "r1:c1");
    assert.equal(resolveTableCellStep(layout, at(1, 2), "above")?.id, "r0:c2");
    assert.equal(resolveTableCellStep(layout, at(2, 1), "below"), null);
    assert.equal(resolveTableCellStep(layout, at(0, 1), "above"), null);
  });

  test("a cell that spans two columns is one step and covers both columns vertically", () => {
    const layout = layoutOf(
      [
        [cell(0, 0, 1, 2), cell(0, 2)],
        [cell(1, 0), cell(1, 1), cell(1, 2)],
      ],
      3,
    );
    assert.equal(resolveTableCellStep(layout, at(0, 0), "next")?.id, "r0:c2");
    assert.equal(resolveTableCellStep(layout, at(0, 0), "below")?.id, "r1:c0");
    assert.equal(resolveTableCellStep(layout, at(1, 1), "above")?.id, "r0:c0");
    assert.equal(resolveTableCellStep(layout, at(1, 2), "above")?.id, "r0:c2");
  });

  test("a cell that spans two rows is skipped by below and found by above", () => {
    const layout = layoutOf(
      [
        [cell(0, 0, 2, 1), cell(0, 1), cell(0, 2)],
        [cell(1, 1), cell(1, 2)],
        [cell(2, 0), cell(2, 1), cell(2, 2)],
      ],
      3,
    );
    assert.equal(resolveTableCellStep(layout, at(0, 0), "below")?.id, "r2:c0");
    assert.equal(resolveTableCellStep(layout, at(2, 0), "above")?.id, "r0:c0");
    assert.equal(resolveTableCellStep(layout, at(0, 2), "next")?.id, "r1:c1");
    assert.equal(resolveTableCellStep(layout, at(1, 1), "previous")?.id, "r0:c2");
  });

  test("a cell that is not rendered (covered or unknown) returns null for every step", () => {
    const layout = layoutOf(grid(2, 2), 2);
    for (const step of ["next", "previous", "below", "above"] as const) {
      assert.equal(resolveTableCellStep(layout, { rowId: "r9", columnId: "c9" }, step), null);
    }
  });

  test("ids are compared case-insensitively", () => {
    const layout = layoutOf(grid(2, 2), 2);
    assert.equal(resolveTableCellStep(layout, { rowId: "R0", columnId: "C0" }, "next")?.id, "r0:c1");
  });
});

describe("G7 enclosing table cell", () => {
  const table = snapshot("t1", "core.table", { kind: "scopeRoot" });
  const row = snapshot("r1", "core.table-row", { kind: "slot", parentIdHex: "t1", slot: "rows" });
  const paragraph = snapshot("p1", "core.paragraph", { kind: "slot", parentIdHex: "r1", slot: "cell:col1" });

  test("a paragraph in a cell slot resolves to its table, row and column", () => {
    const found = findEnclosingTableCell(lookup([table, row, paragraph]), "P1");
    assert.deepEqual(found, {
      tableId: "t1",
      rowId: "r1",
      columnId: "col1",
      slotName: "cell:col1",
      topBlockId: "p1",
    });
  });

  test("a paragraph nested in a callout inside a cell resolves to the same cell with the callout as top block", () => {
    const callout = snapshot("c1", "core.callout", { kind: "slot", parentIdHex: "r1", slot: "cell:col1" });
    const inner = snapshot("q1", "core.paragraph", { kind: "slot", parentIdHex: "c1", slot: "content" });
    const found = findEnclosingTableCell(lookup([table, row, callout, inner]), "q1");
    assert.equal(found?.tableId, "t1");
    assert.equal(found?.columnId, "col1");
    assert.equal(found?.topBlockId, "c1");
  });

  test("blocks outside a table, detached blocks and broken chains resolve to null", () => {
    const section = snapshot("s1", "com.irrumpe.section", { kind: "scopeRoot" });
    const inSection = snapshot("p2", "core.paragraph", { kind: "slot", parentIdHex: "s1", slot: "content" });
    const atRoot = snapshot("p3", "core.paragraph", { kind: "scopeRoot" });
    const detached = snapshot("p4", "core.paragraph", null);
    const orphanCell = snapshot("p5", "core.paragraph", { kind: "slot", parentIdHex: "missing", slot: "cell:col1" });
    const rowOutsideTable = snapshot("r2", "core.table-row", { kind: "slot", parentIdHex: "s1", slot: "rows" });
    const inRowOutsideTable = snapshot("p6", "core.paragraph", { kind: "slot", parentIdHex: "r2", slot: "cell:col1" });
    const get = lookup([table, row, section, inSection, atRoot, detached, orphanCell, rowOutsideTable, inRowOutsideTable]);
    for (const id of ["p2", "p3", "p4", "p5", "p6", "nope"]) {
      assert.equal(findEnclosingTableCell(get, id), null, id);
    }
  });

  test("collectBlockSubtreeIds returns the roots and every descendant through all slots", () => {
    const outer = snapshot("a1", "core.callout", { kind: "scopeRoot" }, [["content", ["b1", "b2"]]]);
    const childA = snapshot("b1", "core.paragraph", { kind: "slot", parentIdHex: "a1", slot: "content" });
    const childB = snapshot("b2", "core.callout", { kind: "slot", parentIdHex: "a1", slot: "content" }, [["content", ["c1"]]]);
    const grandchild = snapshot("c1", "core.paragraph", { kind: "slot", parentIdHex: "b2", slot: "content" });
    const ids = collectBlockSubtreeIds(lookup([outer, childA, childB, grandchild]), ["A1"]);
    assert.deepEqual([...ids].sort(), ["a1", "b1", "b2", "c1"]);
  });
});
