import assert from "node:assert/strict";
import test, { describe } from "node:test";

import { mentionValue, type HostStepCommand } from "@arca9/collab/client";

import {
  ArcaInMemoryBlockDataSource,
  buildDocumentRangeScript,
  buildSingleEditorRange,
  clipboardBlocksFromPlainText,
  isClipboardCarriedBlockType,
  readBlockPrimaryOwnedTextId,
  readBlockStringField,
  serializeDocumentRange,
  type ArcaDocumentRange,
  type ArcaSerializableSlice,
} from "./blocks";
import {
  createHostBackedBlockOps,
  type ArcaAtomicTxSession,
  type ArcaHostOpsBackend,
} from "./blocks/data_source_ops";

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

const point = (made: Made, utf16: number) => ({
  blockId: made.blockId,
  textId: made.textId,
  utf16,
});

const between = (...items: Made[]) =>
  items.map((m) => ({ blockId: m.blockId, textId: m.textId }));

const textOf = (ds: ArcaInMemoryBlockDataSource, made: Made): string =>
  ds.getText(made.textId)!.visibleText;

async function fourParagraphs() {
  const ds = new ArcaInMemoryBlockDataSource();
  const c1 = await paragraph(ds, "Alpha block one");
  const c2 = await paragraph(ds, "Bravo block two");
  const c3 = await paragraph(ds, "Charlie block three");
  const c4 = await paragraph(ds, "Delta block four");
  return { ds, c1, c2, c3, c4 };
}

describe("G1 range edit (in-memory source): G1-01, G1-02", () => {
  test("typing over a selection across three blocks makes one block and one undo restores all", async () => {
    const { ds, c1, c2, c3, c4 } = await fourParagraphs();
    const range: ArcaDocumentRange = { start: point(c1, 6), end: point(c3, 8), between: between(c2) };
    const result = await ds.replaceDocumentRange(range, { kind: "text", text: "X" });
    assert.equal(result.applied, true);
    assert.deepEqual([...ds.getRootChildren()], [c1.blockId, c4.blockId]);
    assert.equal(textOf(ds, c1), "Alpha Xblock three");
    assert.equal(result.focusBlockId, c1.blockId);
    assert.equal(result.focusTextId, c1.textId);
    assert.equal(result.focusUtf16Offset, 7);
    await ds.undo();
    assert.deepEqual([...ds.getRootChildren()], [c1.blockId, c2.blockId, c3.blockId, c4.blockId]);
    assert.equal(textOf(ds, c1), "Alpha block one");
    assert.equal(textOf(ds, c3), "Charlie block three");
  });

  test("deleting a selection gives head + tail in the first block", async () => {
    const { ds, c1, c2, c3 } = await fourParagraphs();
    const result = await ds.replaceDocumentRange(
      { start: point(c1, 6), end: point(c3, 8), between: between(c2) },
      null,
    );
    assert.equal(result.applied, true);
    assert.equal(textOf(ds, c1), "Alpha block three");
    assert.equal(ds.getRootChildren().length, 2);
    assert.equal(result.focusUtf16Offset, 6);
  });

  test("selecting to the very end of the last block merges nothing but removes the block", async () => {
    const { ds, c1, c2, c3, c4 } = await fourParagraphs();
    await ds.replaceDocumentRange(
      { start: point(c1, 0), end: point(c3, textOf(ds, c3).length), between: between(c2) },
      null,
    );
    assert.equal(textOf(ds, c1), "");
    assert.deepEqual([...ds.getRootChildren()], [c1.blockId, c4.blockId]);
  });

  test("same-editor delete and typed replacement", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const p = await paragraph(ds, "Hello world");
    await ds.replaceDocumentRange(buildSingleEditorRange(point(p, 0), 0, 5), { kind: "text", text: "Bye" });
    assert.equal(textOf(ds, p), "Bye world");
  });
});

describe("G1 range edit (in-memory source): marks (G1-03)", () => {
  test("toggle sets the mark on every covered range, a second toggle clears it", async () => {
    const { ds, c1, c2, c3, c4 } = await fourParagraphs();
    const range: ArcaDocumentRange = { start: point(c1, 6), end: point(c3, 8), between: between(c2) };
    assert.equal(await ds.applyDocumentRangeMark(range, { key: "core.bold", mode: "toggle" }), true);
    const bold = (made: Made) =>
      ds
        .getText(made.textId)!
        .marks.filter((m) => m.key === "core.bold")
        .map((m) => [m.start, m.end]);
    assert.deepEqual(bold(c1), [[6, 15]]);
    assert.deepEqual(bold(c2), [[0, 15]]);
    assert.deepEqual(bold(c3), [[0, 8]]);
    assert.deepEqual(bold(c4), []);
    assert.equal(textOf(ds, c2), "Bravo block two");
    assert.equal(await ds.applyDocumentRangeMark(range, { key: "core.bold", mode: "toggle" }), false);
    assert.deepEqual(bold(c1), []);
    assert.deepEqual(bold(c2), []);
    assert.deepEqual(bold(c3), []);
  });

  test("a partially marked range toggles ON", async () => {
    const { ds, c1, c2, c3 } = await fourParagraphs();
    await ds.setTextMark(c2.textId, 0, 15, "core.bold", true);
    const range: ArcaDocumentRange = { start: point(c1, 6), end: point(c3, 8), between: between(c2) };
    assert.equal(await ds.applyDocumentRangeMark(range, { key: "core.bold", mode: "toggle" }), true);
  });
});

async function richTriple() {
  const ds = new ArcaInMemoryBlockDataSource();
  const r1 = await paragraph(ds, "Hotel block eight");
  await ds.setTextMark(r1.textId, 6, 11, "core.bold", true);
  const heading = await ds.createBlock({ kind: "heading", level: 2, text: "India  nine" });
  const r2: Made = { blockId: heading.blockId, textId: heading.textId! };
  await ds.insertTextInline(r2.textId, 6, "core.mention", mentionValue("user:ana", "Ana"));
  const bullet = await ds.createBlock({ kind: "bulleted-list", text: "Juliet block ten" });
  const r3: Made = { blockId: bullet.blockId, textId: bullet.textId! };
  const c4 = await paragraph(ds, "Delta block four");
  return { ds, r1, r2, r3, c4 };
}

describe("G1 range edit (in-memory source): cut and paste (G1-04, G1-05, G1-06)", () => {
  test("cut removes the middle blocks and joins head and tail", async () => {
    const { ds, r1, r2, r3, c4 } = await richTriple();
    await ds.replaceDocumentRange({ start: point(r1, 6), end: point(r3, 7), between: between(r2) }, null);
    assert.deepEqual([...ds.getRootChildren()], [r1.blockId, c4.blockId]);
    assert.equal(textOf(ds, r1), "Hotel block ten");
    assert.deepEqual(ds.getText(r1.textId)!.marks.filter((m) => m.key === "core.bold"), []);
  });

  test("cut emits the clear that stops the start bold from spreading into the merged tail (host steps)", async () => {
    const { ds, r1, r2, r3 } = await richTriple();
    const steps: HostStepCommand[] = [];
    const backend: ArcaHostOpsBackend = {
      getRootChildren: () => ds.getRootChildren(),
      getBlock: (id) => ds.getBlock(id),
      getSlotChildren: (parentId, slot) => ds.getSlotChildren(parentId, slot),
      getText: (id) => ds.getText(id),
      getRegistryKeys: async () => [],
      runAtomic: async <T>(fn: (tx: ArcaAtomicTxSession) => Promise<T>) =>
        fn({
          step: async (cmd) => {
            steps.push(cmd);
            return [];
          },
          steps: async (cmds) => {
            steps.push(...cmds);
            return [];
          },
        }),
    };
    await createHostBackedBlockOps(backend).replaceDocumentRange(
      { start: point(r1, 6), end: point(r3, 7), between: between(r2) },
      null,
    );
    assert.deepEqual(steps, [
      { kind: "deleteText", textIdHex: r1.textId, startScalar: 6, endScalar: 17 },
      { kind: "insertText", textIdHex: r1.textId, scalarIndex: 6, text: "block ten" },
      {
        kind: "clearMark",
        textIdHex: r1.textId,
        startScalar: 6,
        endScalar: 15,
        key: "core.bold",
        boundaryMode: "Expanding",
      },
      { kind: "tombstoneComponent", componentIdHex: r2.blockId },
      { kind: "tombstoneComponent", componentIdHex: r3.blockId },
    ]);
  });

  test("pasting the copied payload recreates types, bold, the mention atom, in one undo step", async () => {
    const { ds, r1, r2, r3 } = await richTriple();
    const slice = (made: Made, from: number, to: number): ArcaSerializableSlice => ({
      block: ds.getBlock(made.blockId)!,
      text: ds.getText(made.textId)!,
      fromUtf16: from,
      toUtf16: to,
    });
    const payload = serializeDocumentRange([
      slice(r1, 6, 17),
      slice(r2, 0, ds.getText(r2.textId)!.visibleText.length),
      slice(r3, 0, 7),
    ]).payload;
    const target = await paragraph(ds, "");
    const before = ds.getRootChildren().length;
    const result = await ds.replaceDocumentRange(buildSingleEditorRange(point(target, 0), 0, 0), {
      kind: "blocks",
      blocks: payload.blocks,
    });
    assert.equal(result.applied, true);
    const roots = [...ds.getRootChildren()];
    assert.equal(roots.length, before + 2);
    const index = roots.indexOf(target.blockId);
    const second = ds.getBlock(roots[index + 1]!)!;
    const third = ds.getBlock(roots[index + 2]!)!;
    assert.equal(textOf(ds, target), "block eight");
    assert.deepEqual(
      ds.getText(target.textId)!.marks.filter((m) => m.key === "core.bold").map((m) => [m.start, m.end]),
      [[0, 5]],
    );
    assert.equal(second.typeId, "core.heading");
    const secondText = ds.getText(readBlockPrimaryOwnedTextId(second)!)!;
    assert.equal(secondText.visibleText, "India \uFFFC nine");
    assert.equal(secondText.inlines.length, 1);
    assert.equal(secondText.inlines[0]!.kind, "core.mention");
    assert.equal(third.typeId, "core.paragraph");
    assert.equal(readBlockStringField(third, "list_type"), "bulleted");
    assert.equal(ds.getText(readBlockPrimaryOwnedTextId(third)!)!.visibleText, "Juliet ");
    assert.equal(result.focusBlockId, third.id);
    assert.equal(result.focusUtf16Offset, 7);
    await ds.undo();
    assert.equal(ds.getRootChildren().length, before);
    assert.equal(textOf(ds, target), "");
  });

  test("multi-line plain text becomes one paragraph per line in one undo step", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const target = await paragraph(ds, "");
    await ds.replaceDocumentRange(buildSingleEditorRange(point(target, 0), 0, 0), {
      kind: "blocks",
      blocks: clipboardBlocksFromPlainText("uno\ndos\ntres"),
    });
    const roots = [...ds.getRootChildren()];
    assert.equal(roots.length, 3);
    assert.deepEqual(
      roots.map((id) => ds.getText(readBlockPrimaryOwnedTextId(ds.getBlock(id)!)!)!.visibleText),
      ["uno", "dos", "tres"],
    );
    await ds.undo();
    assert.equal(ds.getRootChildren().length, 1);
    assert.equal(textOf(ds, target), "");
  });

  test("multi-block paste in the middle of a paragraph moves the tail to the last created block", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const target = await paragraph(ds, "abcd");
    await ds.replaceDocumentRange(buildSingleEditorRange(point(target, 0), 2, 2), {
      kind: "blocks",
      blocks: clipboardBlocksFromPlainText("X\nY"),
    });
    const roots = [...ds.getRootChildren()];
    assert.equal(roots.length, 2);
    assert.equal(textOf(ds, target), "abX");
    assert.equal(ds.getText(readBlockPrimaryOwnedTextId(ds.getBlock(roots[1]!)!)!)!.visibleText, "Ycd");
  });

  test("a plain-policy start block receives the blocks as plain text and no block is created", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const code = await ds.createBlock({ kind: "code-block", code: "const a = 1;" });
    const made: Made = { blockId: code.blockId, textId: code.textId! };
    await ds.replaceDocumentRange(buildSingleEditorRange(point(made, 0), 5, 5), {
      kind: "blocks",
      blocks: clipboardBlocksFromPlainText("x\ny"),
    });
    assert.equal(ds.getRootChildren().length, 1);
    assert.equal(textOf(ds, made), "constx\ny a = 1;");
  });
});

describe("G1 range edit (in-memory source): containers and structure (G1-07)", () => {
  test("a selection across two containers keeps both and merges nothing", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const first = await ds.createBlock({ kind: "callout", text: "Delta block four" });
    const second = await ds.createBlock({ kind: "callout", text: "Echo block five" });
    const start: Made = { blockId: first.childBlockIds![0]!, textId: first.textId! };
    const end: Made = { blockId: second.childBlockIds![0]!, textId: second.textId! };
    await ds.replaceDocumentRange({ start: point(start, 6), end: point(end, 5), between: [] }, null);
    assert.deepEqual([...ds.getRootChildren()], [first.blockId, second.blockId]);
    assert.equal(textOf(ds, start), "Delta ");
    assert.equal(textOf(ds, end), "block five");
    assert.equal(ds.getSlotChildren(first.blockId, "content").length, 1);
    assert.equal(ds.getSlotChildren(second.blockId, "content").length, 1);
  });

  test("table cells keep their blocks and only lose their text", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const table = await ds.createBlock({ kind: "table", rows: 2, columns: 2, headerRow: false });
    const columns = ds.getSlotChildren(table.blockId, "columns");
    const rows = ds.getSlotChildren(table.blockId, "rows");
    const cell = (r: number, c: number): Made => {
      const cellBlockId = ds.getSlotChildren(rows[r]!, `cell:${columns[c]!}`)[0]!;
      return { blockId: cellBlockId, textId: readBlockPrimaryOwnedTextId(ds.getBlock(cellBlockId)!)! };
    };
    for (const [r, c] of [[0, 0], [0, 1], [1, 0], [1, 1]] as const) {
      await ds.replaceTextUtf16Range(cell(r, c).textId, 0, 0, `r${r}c${c}`);
    }
    await ds.replaceDocumentRange(
      { start: point(cell(0, 0), 1), end: point(cell(1, 1), 3), between: between(cell(0, 1), cell(1, 0)) },
      null,
    );
    assert.equal(textOf(ds, cell(0, 0)), "r");
    assert.equal(textOf(ds, cell(0, 1)), "");
    assert.equal(textOf(ds, cell(1, 0)), "");
    assert.equal(textOf(ds, cell(1, 1)), "1");
    assert.equal(ds.getSlotChildren(table.blockId, "rows").length, 2);
    for (const r of [0, 1]) {
      for (const c of [0, 1]) {
        assert.equal(ds.getSlotChildren(rows[r]!, `cell:${columns[c]!}`).length, 1);
      }
    }
  });
});

describe("G1 range edit (in-memory source): guard decisions", () => {
  test("a refused whole block stays with its text and the rest is applied", async () => {
    const { ds, c1, c2, c3, c4 } = await fourParagraphs();
    await ds.replaceDocumentRange(
      { start: point(c1, 6), end: point(c3, 8), between: between(c2) },
      null,
      { refusedDeletes: new Set([c2.blockId]) },
    );
    assert.deepEqual([...ds.getRootChildren()], [c1.blockId, c2.blockId, c3.blockId, c4.blockId]);
    assert.equal(textOf(ds, c2), "Bravo block two");
    assert.equal(textOf(ds, c1), "Alpha ");
    assert.equal(textOf(ds, c3), "block three");
  });

  test("a refused whole block between the ends is kept and nothing merges across it", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const first = await paragraph(ds, "Alpha one");
    const rule = await ds.createBlock({ kind: "horizontal-rule" });
    const last = await paragraph(ds, "Bravo two");
    await ds.replaceDocumentRange(
      { start: point(first, 6), end: point(last, 6), between: [] },
      null,
      { refusedDeletes: new Set([rule.blockId]) },
    );
    assert.deepEqual([...ds.getRootChildren()], [first.blockId, rule.blockId, last.blockId]);
    assert.equal(ds.getBlock(rule.blockId) !== null, true);
    assert.equal(textOf(ds, first), "Alpha ");
    assert.equal(textOf(ds, last), "two");
  });

  test("a refused end edge keeps its text and does not merge", async () => {
    const { ds, c1, c2, c3, c4 } = await fourParagraphs();
    await ds.replaceDocumentRange(
      { start: point(c1, 6), end: point(c3, 8), between: between(c2) },
      null,
      { refusedEdits: new Set([c3.blockId]) },
    );
    assert.deepEqual([...ds.getRootChildren()], [c1.blockId, c3.blockId, c4.blockId]);
    assert.equal(textOf(ds, c3), "Charlie block three");
    assert.equal(textOf(ds, c1), "Alpha ");
  });

  test("a refused start edge with a replacement changes nothing", async () => {
    const { ds, c1, c2, c3 } = await fourParagraphs();
    const before = [...ds.getRootChildren()];
    const result = await ds.replaceDocumentRange(
      { start: point(c1, 6), end: point(c3, 8), between: between(c2) },
      { kind: "text", text: "X" },
      { refusedEdits: new Set([c1.blockId]) },
    );
    assert.equal(result.applied, false);
    assert.deepEqual([...ds.getRootChildren()], before);
    assert.equal(textOf(ds, c1), "Alpha block one");
    assert.equal(textOf(ds, c3), "Charlie block three");
  });

  test("refused mark edits skip those blocks", async () => {
    const { ds, c1, c2, c3 } = await fourParagraphs();
    await ds.applyDocumentRangeMark(
      { start: point(c1, 6), end: point(c3, 8), between: between(c2) },
      { key: "core.bold", mode: "set" },
      { refusedEdits: new Set([c2.blockId]) },
    );
    assert.equal(ds.getText(c2.textId)!.marks.length, 0);
    assert.equal(ds.getText(c1.textId)!.marks.length, 1);
    assert.equal(ds.getText(c3.textId)!.marks.length, 1);
  });
});

describe("cut keeps what the clipboard cannot carry (A1)", () => {
  test("only paragraphs, headings and code blocks are carried with their own type", () => {
    assert.equal(isClipboardCarriedBlockType("core.paragraph"), true);
    assert.equal(isClipboardCarriedBlockType("core.heading"), true);
    assert.equal(isClipboardCarriedBlockType("core.code-block"), true);
    assert.equal(isClipboardCarriedBlockType("core.image"), false);
    assert.equal(isClipboardCarriedBlockType("core.table"), false);
    assert.equal(isClipboardCarriedBlockType("core.horizontal-rule"), false);
  });
});

describe("G1 range script", () => {
  test("buildDocumentRangeScript returns null for an empty same-editor range without a replacement", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const p = await paragraph(ds, "Hello");
    assert.equal(buildDocumentRangeScript(buildSingleEditorRange(point(p, 0), 2, 2), null, null, ds), null);
  });

  test("buildDocumentRangeScript lists tombstones, merge and caret", async () => {
    const { ds, c1, c2, c3 } = await fourParagraphs();
    const script = buildDocumentRangeScript(
      { start: point(c1, 6), end: point(c3, 8), between: between(c2) },
      { kind: "text", text: "X" },
      null,
      ds,
    );
    assert.ok(script);
    assert.deepEqual(script.tombstones, [c2.blockId, c3.blockId]);
    assert.equal(script.start.deleteFromScalar, 6);
    assert.equal(script.start.deleteToScalar, 15);
    assert.equal(script.start.insertText, "X");
    assert.ok(script.tail);
    assert.equal(script.tail.into, "start");
    assert.equal(script.tail.intoScalar, 7);
    assert.equal(script.tail.copy.fromScalar, 8);
    assert.equal(script.caret.where, "start");
    assert.equal(script.caret.utf16, 7);
    assert.equal(script.endDelete, null);
  });
});
