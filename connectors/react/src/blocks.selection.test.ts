import assert from "node:assert/strict";
import test, { describe } from "node:test";

import {
  ArcaInMemoryBlockDataSource,
  buildDocumentRange,
  buildSingleEditorRange,
  documentRangeTextSlices,
  listDocumentRangeIntents,
  markableTextSlices,
  nextGraphemeBoundary,
  nextWordBoundary,
  orderDocumentSelection,
  planDocumentRangeEdit,
  previousGraphemeBoundary,
  previousWordBoundary,
  readBlockPrimaryOwnedTextId,
  resolveDocumentRangeEffects,
  selectionCollapseDirection,
  selectionMoveKind,
  utf16ToScalarIndex,
  type ArcaDocumentRange,
} from "./blocks";

interface Made {
  readonly blockId: string;
  readonly textId: string;
}

async function paragraph(
  ds: ArcaInMemoryBlockDataSource,
  text: string,
  placement?: Parameters<ArcaInMemoryBlockDataSource["createBlock"]>[1],
): Promise<Made> {
  const created = await ds.createBlock({ kind: "paragraph", text }, placement);
  return { blockId: created.blockId, textId: created.textId! };
}

function point(made: Made, utf16: number) {
  return { blockId: made.blockId, textId: made.textId, utf16 };
}

describe("G1 selection model: ordering and range", () => {
  const refs = [
    { blockId: "b1", textId: "t1" },
    { blockId: "b2", textId: "t2" },
    { blockId: "b3", textId: "t3" },
    { blockId: "b4", textId: "t4" },
  ];

  test("orderDocumentSelection orders forward and backward selections", () => {
    const forward = orderDocumentSelection(
      { anchor: { blockId: "B1", textId: "T1", utf16: 2 }, focus: { blockId: "b3", textId: "t3", utf16: 5 } },
      refs,
    );
    assert.ok(forward);
    assert.equal(forward.forward, true);
    assert.equal(forward.start.textId, "t1");
    assert.equal(forward.end.textId, "t3");
    const backward = orderDocumentSelection(
      { anchor: { blockId: "b3", textId: "t3", utf16: 5 }, focus: { blockId: "b1", textId: "t1", utf16: 2 } },
      refs,
    );
    assert.ok(backward);
    assert.equal(backward.forward, false);
    assert.equal(backward.start.textId, "t1");
    assert.equal(backward.end.textId, "t3");
  });

  test("orderDocumentSelection rejects the same editor and unknown editors", () => {
    assert.equal(
      orderDocumentSelection(
        { anchor: { blockId: "b1", textId: "t1", utf16: 0 }, focus: { blockId: "b1", textId: "t1", utf16: 3 } },
        refs,
      ),
      null,
    );
    assert.equal(
      orderDocumentSelection(
        { anchor: { blockId: "b1", textId: "t1", utf16: 0 }, focus: { blockId: "zz", textId: "zz", utf16: 3 } },
        refs,
      ),
      null,
    );
  });

  test("buildDocumentRange lists the texts strictly between the end points", () => {
    const range = buildDocumentRange(
      { anchor: { blockId: "b4", textId: "t4", utf16: 1 }, focus: { blockId: "b1", textId: "t1", utf16: 2 } },
      refs,
    );
    assert.ok(range);
    assert.equal(range.start.textId, "t1");
    assert.equal(range.end.textId, "t4");
    assert.deepEqual(
      range.between.map((item) => item.textId),
      ["t2", "t3"],
    );
  });

  test("buildSingleEditorRange orders offsets", () => {
    const range = buildSingleEditorRange({ blockId: "B1", textId: "T1", utf16: 0 }, 9, 4);
    assert.equal(range.start.utf16, 4);
    assert.equal(range.end.utf16, 9);
    assert.equal(range.start.textId, "t1");
    assert.deepEqual(range.between, []);
  });

  test("utf16ToScalarIndex does not split surrogate pairs", () => {
    const text = "a\u{1F600}b";
    assert.equal(utf16ToScalarIndex(text, 0), 0);
    assert.equal(utf16ToScalarIndex(text, 1), 1);
    assert.equal(utf16ToScalarIndex(text, 2), 1);
    assert.equal(utf16ToScalarIndex(text, 3), 2);
    assert.equal(utf16ToScalarIndex(text, 99), 3);
  });
});

describe("G1 selection model: boundaries and keys", () => {
  test("grapheme boundaries keep ZWJ families, flags and combining marks whole", () => {
    const family = "a\u{1F468}‍\u{1F469}‍\u{1F467}b";
    assert.equal(nextGraphemeBoundary(family, 1), 1 + 8);
    assert.equal(previousGraphemeBoundary(family, 9), 1);
    const flag = "\u{1F1E8}\u{1F1F1}x";
    assert.equal(nextGraphemeBoundary(flag, 0), 4);
    assert.equal(previousGraphemeBoundary(flag, 4), 0);
    const combining = "ñx";
    assert.equal(nextGraphemeBoundary(combining, 0), 2);
    assert.equal(previousGraphemeBoundary(combining, 2), 0);
    assert.equal(nextGraphemeBoundary("abc", 0), 1);
    assert.equal(previousGraphemeBoundary("abc", 3), 2);
    assert.equal(previousGraphemeBoundary("abc", 0), 0);
    assert.equal(nextGraphemeBoundary("abc", 3), 3);
  });

  test("word boundaries skip whitespace then a word", () => {
    const text = "foo bar  baz";
    assert.equal(nextWordBoundary(text, 0), 3);
    assert.equal(nextWordBoundary(text, 3), 7);
    assert.equal(previousWordBoundary(text, 12), 9);
    assert.equal(previousWordBoundary(text, 9), 4);
    assert.equal(previousWordBoundary(text, 0), 0);
    assert.equal(nextWordBoundary(text, 12), 12);
  });

  test("selectionMoveKind classifies Shift navigation", () => {
    assert.equal(selectionMoveKind({ key: "ArrowRight" }), "char");
    assert.equal(selectionMoveKind({ key: "ArrowLeft", altKey: true }), "word");
    assert.equal(selectionMoveKind({ key: "ArrowLeft", ctrlKey: true }), "word");
    assert.equal(selectionMoveKind({ key: "ArrowLeft", metaKey: true }), "line");
    assert.equal(selectionMoveKind({ key: "ArrowDown" }), "vertical");
    assert.equal(selectionMoveKind({ key: "ArrowUp", metaKey: true }), "doc");
    assert.equal(selectionMoveKind({ key: "ArrowUp", altKey: true }), null);
    assert.equal(selectionMoveKind({ key: "Home" }), "line");
    assert.equal(selectionMoveKind({ key: "End", ctrlKey: true }), "doc");
    assert.equal(selectionMoveKind({ key: "a" }), null);
  });

  test("selectionCollapseDirection maps navigation keys", () => {
    assert.equal(selectionCollapseDirection("ArrowLeft"), "start");
    assert.equal(selectionCollapseDirection("ArrowUp"), "start");
    assert.equal(selectionCollapseDirection("Home"), "start");
    assert.equal(selectionCollapseDirection("ArrowRight"), "end");
    assert.equal(selectionCollapseDirection("ArrowDown"), "end");
    assert.equal(selectionCollapseDirection("End"), "end");
    assert.equal(selectionCollapseDirection("x"), null);
  });
});

describe("G1 selection model: structural plan", () => {
  test("planDocumentRangeEdit siblings in one slot: the middle block is a tombstone candidate and the end merges", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const c1 = await paragraph(ds, "Alpha block one");
    const c2 = await paragraph(ds, "Bravo block two");
    const c3 = await paragraph(ds, "Charlie block three");
    await paragraph(ds, "Delta block four");
    const range: ArcaDocumentRange = {
      start: point(c1, 6),
      end: point(c3, 8),
      between: [{ blockId: c2.blockId, textId: c2.textId }],
    };
    const plan = planDocumentRangeEdit(range, ds);
    assert.ok(plan);
    assert.equal(plan.sameText, false);
    assert.deepEqual(plan.tombstoneCandidates, [c2.blockId]);
    assert.deepEqual(plan.clearTexts, []);
    assert.equal(plan.mergeEligible, true);
    assert.deepEqual(
      listDocumentRangeIntents(plan).map((i) => `${i.kind}:${i.blockId}`),
      [
        `editText:${c1.blockId}`,
        `editText:${c3.blockId}`,
        `delete:${c2.blockId}`,
        `delete:${c3.blockId}`,
      ],
    );
  });

  test("planDocumentRangeEdit cross-container: containers on the chains are never removed and nothing merges", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const first = await ds.createBlock({ kind: "callout", text: "First head" });
    const firstTail = await paragraph(ds, "First tail", {
      target: { kind: "slot", parentIdHex: first.blockId, slot: "content" },
    });
    const second = await ds.createBlock({ kind: "callout", text: "Second head" });
    const range: ArcaDocumentRange = {
      start: point(firstTail, 3),
      end: { blockId: second.childBlockIds![0]!, textId: second.textId!, utf16: 2 },
      between: [],
    };
    const plan = planDocumentRangeEdit(range, ds);
    assert.ok(plan);
    assert.deepEqual(plan.tombstoneCandidates, []);
    assert.equal(plan.mergeEligible, false);
  });

  test("planDocumentRangeEdit partly covered container: later children in its content slot are candidates, never the container", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const before = await paragraph(ds, "Before");
    const callout = await ds.createBlock({ kind: "callout", text: "c1" });
    const c1Text = callout.textId!;
    const c1Block = callout.childBlockIds![0]!;
    const c2 = await paragraph(ds, "c2 text", {
      target: { kind: "slot", parentIdHex: callout.blockId, slot: "content" },
    });
    const c3 = await paragraph(ds, "c3 text", {
      target: { kind: "slot", parentIdHex: callout.blockId, slot: "content" },
    });
    const after = await paragraph(ds, "After text");
    void before;
    void c1Text;
    void c1Block;
    const range: ArcaDocumentRange = {
      start: point(c2, 1),
      end: point(after, 2),
      between: [{ blockId: c3.blockId, textId: c3.textId }],
    };
    const plan = planDocumentRangeEdit(range, ds);
    assert.ok(plan);
    assert.deepEqual(plan.tombstoneCandidates, [c3.blockId]);
    assert.deepEqual(plan.clearTexts, []);
    assert.equal(plan.mergeEligible, false);
  });

  test("planDocumentRangeEdit table cells are cleared, never removed", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const table = await ds.createBlock({ kind: "table", rows: 2, columns: 2, headerRow: false });
    const columns = ds.getSlotChildren(table.blockId, "columns");
    const rows = ds.getSlotChildren(table.blockId, "rows");
    const cell = (r: number, c: number): Made => {
      const cellBlockId = ds.getSlotChildren(rows[r]!, `cell:${columns[c]!}`)[0]!;
      const textId = readBlockPrimaryOwnedTextId(ds.getBlock(cellBlockId)!)!;
      return { blockId: cellBlockId, textId };
    };
    const range: ArcaDocumentRange = {
      start: point(cell(0, 0), 0),
      end: point(cell(1, 1), 0),
      between: [cell(0, 1), cell(1, 0)].map((m) => ({ blockId: m.blockId, textId: m.textId })),
    };
    const plan = planDocumentRangeEdit(range, ds);
    assert.ok(plan);
    assert.deepEqual(plan.tombstoneCandidates, []);
    assert.equal(plan.clearTexts.length, 2);
    assert.equal(plan.mergeEligible, false);
  });

  test("planDocumentRangeEdit same text normalizes reversed offsets", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const p = await paragraph(ds, "Hello world");
    const plan = planDocumentRangeEdit(buildSingleEditorRange(point(p, 0), 8, 3), ds);
    assert.ok(plan);
    assert.equal(plan.sameText, true);
    assert.equal(plan.start.utf16, 3);
    assert.equal(plan.end.utf16, 8);
    assert.deepEqual(plan.tombstoneCandidates, []);
  });

  test("planDocumentRangeEdit returns null for a detached or unknown block", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const p = await paragraph(ds, "x");
    const range: ArcaDocumentRange = {
      start: point(p, 0),
      end: { blockId: "00000000000000000000000000000fff", textId: "00000000000000000000000000000fff", utf16: 0 },
      between: [],
    };
    assert.equal(planDocumentRangeEdit(range, ds), null);
  });

  test("resolveDocumentRangeEffects applies the guard decisions", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const c1 = await paragraph(ds, "Alpha block one");
    const c2 = await paragraph(ds, "Bravo block two");
    const c3 = await paragraph(ds, "Charlie block three");
    const plan = planDocumentRangeEdit(
      {
        start: point(c1, 6),
        end: point(c3, 8),
        between: [{ blockId: c2.blockId, textId: c2.textId }],
      },
      ds,
    )!;
    const open = resolveDocumentRangeEffects(plan, null);
    assert.deepEqual(open.tombstones, [c2.blockId]);
    assert.equal(open.merge, true);
    assert.equal(open.editStart, true);
    assert.equal(open.editEnd, true);

    const keepMiddle = resolveDocumentRangeEffects(plan, { refusedDeletes: new Set([c2.blockId]) });
    assert.deepEqual(keepMiddle.tombstones, []);
    assert.equal(keepMiddle.merge, false);

    const refusedEnd = resolveDocumentRangeEffects(plan, { refusedEdits: new Set([c3.blockId]) });
    assert.equal(refusedEnd.editEnd, false);
    assert.equal(refusedEnd.merge, false);

    const refusedEndDelete = resolveDocumentRangeEffects(plan, {
      refusedDeletes: new Set([c3.blockId]),
    });
    assert.equal(refusedEndDelete.merge, false);

    const refusedStart = resolveDocumentRangeEffects(plan, { refusedEdits: new Set([c1.blockId]) });
    assert.equal(refusedStart.editStart, false);
    assert.equal(refusedStart.merge, false);
  });
});

describe("G1 selection model: slices", () => {
  test("documentRangeTextSlices covers start tail, whole middle texts and end head", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const c1 = await paragraph(ds, "Alpha block one");
    const c2 = await paragraph(ds, "Bravo block two");
    const c3 = await paragraph(ds, "Charlie block three");
    const slices = documentRangeTextSlices(
      { start: point(c1, 6), end: point(c3, 8), between: [{ blockId: c2.blockId, textId: c2.textId }] },
      (id) => ds.getText(id),
    );
    assert.deepEqual(
      slices.map((s) => [s.blockId, s.fromUtf16, s.toUtf16]),
      [
        [c1.blockId, 6, 15],
        [c2.blockId, 0, 15],
        [c3.blockId, 0, 8],
      ],
    );
  });

  test("markableTextSlices skips plain code blocks and refused blocks", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const c1 = await paragraph(ds, "Alpha block one");
    const code = await ds.createBlock({ kind: "code-block", code: "x = 1" });
    const c3 = await paragraph(ds, "Charlie block three");
    const range: ArcaDocumentRange = {
      start: point(c1, 6),
      end: point(c3, 8),
      between: [{ blockId: code.blockId, textId: code.textId! }],
    };
    const all = markableTextSlices(range, ds, null);
    assert.deepEqual(
      all.map((s) => s.blockId),
      [c1.blockId, c3.blockId],
    );
    const withRefusal = markableTextSlices(range, ds, { refusedEdits: new Set([c3.blockId]) });
    assert.deepEqual(
      withRefusal.map((s) => s.blockId),
      [c1.blockId],
    );
    assert.equal(all[0]!.startScalar, 6);
    assert.equal(all[0]!.endScalar, 15);
  });
});
