import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

const MOD = process.platform === "darwin" ? "Meta" : "Control";   // same rule as DEMO/editor.playwright.mjs:8

export default [
  { id: "G6-01", gap: "G6", title: "Checkpoint, typing + split + mark + created block + deleted block while B appends elsewhere, discard: A equals the checkpoint tree plus B's paragraph", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const proj = (b) => ({ id: b.id, type: b.type, text: b.text, fields: b.fields, inlines: b.inlines, marks: Object.fromEntries(["core.bold", "core.italic", "core.underline"].map(k => [k, h.coverage(b, k)])) });
      const projSection = (tr, key) => h.sec(tr, key).blocks.map(proj);
      const cp = await page.evaluate(() => window.__SECTIONS__.host.checkpoint());
      assert.equal(cp.ok, true, `host.checkpoint() = ${JSON.stringify(cp)}`);
      const snap = await h.tree(page);
      const [C1, C2, C3, , , R3, C4] = h.sec(snap, "context").blocks;
      // 1 typing
      await h.caretAt(page, C1.id, C1.text.length);
      await page.keyboard.type(" typed");
      await h.waitTree(page, tr => h.sec(tr, "context").blocks[0].text === "Alpha block one typed", "typing did not land");
      // 2 split in the middle of C2
      await h.caretAt(page, C2.id, 5);
      await page.keyboard.press("Enter");
      await h.waitTree(page, tr => h.sec(tr, "context").blocks.length === 8, "split did not create a block");
      // 3 mark on C3 [0,7)
      await h.selectRange(page, C3.id, 0, 7);
      await page.keyboard.press(`${MOD}+b`);
      await h.waitTree(page, tr => JSON.stringify(h.coverage(h.sec(tr, "context").blocks.find(b => b.id === C3.id), "core.bold")) === "[[0,7]]", "mark did not land");
      // replica B appends to another section while A is mid-edit
      await page.evaluate(() => window.__SECTIONS__.remote.appendParagraph("brand_core", "FROM-B"));
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.at(-1).text === "FROM-B", "B's paragraph did not reach A");
      // 4 delete a block: empty C4, then Backspace at offset 0 merges the empty block away
      await h.selectRange(page, C4.id, 0, C4.text.length);
      await page.keyboard.press("Backspace");
      await h.waitTree(page, tr => h.sec(tr, "context").blocks.find(b => b.id === C4.id)?.text === "", "C4 text not cleared");
      await h.caretAt(page, C4.id, 0);
      await page.keyboard.press("Backspace");
      await h.waitTree(page, tr => !h.sec(tr, "context").blocks.some(b => b.id === C4.id), "C4 was not removed");
      // 5 create a block: Enter at the end of R3 (focus is there after the merge) and type
      await h.caretAt(page, R3.id, R3.text.length);
      await page.keyboard.press("Enter");
      await page.keyboard.type("made");
      await h.waitTree(page, tr => h.sec(tr, "context").blocks.some(b => b.text === "made"), "created block text did not land");
      await h.waitConverged(page);
      const res = await page.evaluate(() => window.__SECTIONS__.host.discard());
      assert.equal(res.ok, true, `host.discard() = ${JSON.stringify(res)}`);
      assert.ok(res.undone >= 1, `discard reported ${res.undone} undone step(s)`);
      await h.waitConverged(page);
      const tr = await h.tree(page);
      assert.deepEqual(projSection(tr, "context"), projSection(snap, "context"), "context differs from the checkpoint");
      assert.deepEqual(projSection(tr, "product"), projSection(snap, "product"), "product differs from the checkpoint");
      const bc = projSection(tr, "brand_core");
      assert.deepEqual(bc.slice(0, -1), projSection(snap, "brand_core"), "brand_core (without B's paragraph) differs from the checkpoint");
      assert.equal(bc.at(-1).text, "FROM-B", "B's concurrent paragraph was undone with the discard");
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
    } },

  { id: "G7-01", gap: "G7", title: "3x3 table: Tab walks cells in row order, Shift+Tab walks back, ArrowDown lands in the cell below", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const failures = [];
      const make = async () => {
        await t.reset();
        const S = (await h.blocks(page, "brand_core")).at(-1);
        const r = await h.cmd(page, "createBlock", { spec: { kind: "table", rows: 3, columns: 3, headerRow: false }, placement: { afterBlockId: S.id } });
        assert.equal(r.ok, true, JSON.stringify(r));
        const id = r.result.blockId;
        const table = async () => (await h.blocks(page, "brand_core")).find(b => b.id === id);
        return {
          id, table,
          grid: async () => h.cellGrid(await table()),
          cell: (row, col) => page.locator('[data-harness-replica="A"] table[data-arca-table-grid] tbody tr').nth(row).locator("[data-arca-table-cell]").nth(col).locator('[data-arca-rich-editor="true"]'),
          cellId: async (row, col) => { const tb = await table(); return tb.slots.rows[row].slots["cell:" + tb.slots.columns[col].id][0].id; },
        };
      };
      // (1) Tab walks in row order
      let T = await make();
      await T.cell(0, 0).click();
      const words = ["a1", "a2", "a3", "b1", "b2", "b3", "c1", "c2", "c3"];
      for (let i = 0; i < words.length; i += 1) { await page.keyboard.type(words[i]); if (i < words.length - 1) await page.keyboard.press("Tab"); }
      await pause(500);
      let g = await T.grid();
      if (JSON.stringify(g) !== JSON.stringify([["a1", "a2", "a3"], ["b1", "b2", "b3"], ["c1", "c2", "c3"]])) failures.push(`(1) Tab walk produced ${JSON.stringify(g)}`);
      // (2) Shift+Tab walks back: from cell (1,0) it must reach cell (0,2)
      T = await make();
      await T.cell(1, 0).click();
      await page.keyboard.press("Shift+Tab");
      await page.keyboard.type("Z");
      await pause(500);
      g = await T.grid();
      if (g[0][2] !== "Z") failures.push(`(2) Shift+Tab from (1,0): grid ${JSON.stringify(g)}, expected "Z" in (0,2)`);
      // (3) ArrowDown from the last line of cell (0,1) lands in cell (1,1)
      T = await make();
      await T.cell(0, 1).click();
      await page.keyboard.type("up");
      await pause(300);
      await h.caretAt(page, await T.cellId(0, 1), 2);
      await page.keyboard.press("ArrowDown");
      await page.keyboard.type("D");
      await pause(500);
      g = await T.grid();
      if (!g[1][1].includes("D") || g.flat().filter(c => c.includes("D")).length !== 1) failures.push(`(3) ArrowDown from (0,1): grid ${JSON.stringify(g)}, expected the "D" in (1,1) only`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G7-02", gap: "G7", title: "Enter on the empty last paragraph of a callout / blockquote / toggle content exits to a new paragraph AFTER the container", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const failures = [];
      const kinds = [
        { name: "callout", spec: { kind: "callout", text: "Callout text" }, type: "core.callout", inner: "Callout text" },
        { name: "blockquote", spec: { kind: "blockquote", text: "Quote text" }, type: "core.blockquote", inner: "Quote text" },
        { name: "toggle", spec: { kind: "details", summaryText: "Toggle summary", contentText: "Toggle body" }, type: "core.details", inner: "Toggle body" },
      ];
      for (const k of kinds) {
        await t.reset();
        const S = (await h.blocks(page, "brand_core")).at(-1);
        const r = await h.cmd(page, "createBlock", { spec: k.spec, placement: { afterBlockId: S.id } });
        assert.equal(r.ok, true, JSON.stringify(r));
        const cid = r.result.blockId;
        const container = async () => (await h.blocks(page, "brand_core")).find(b => b.id === cid);
        if (k.name === "toggle") {
          await page.locator(`[data-harness-replica="A"] [data-arca-details][data-arca-block-id="${cid}"] [data-arca-details-toggle]`).click();
          await h.until(page, () => !!document.querySelector('[data-harness-replica="A"] [data-arca-details-content]'), null, 3000, "toggle did not open");
        }
        const inner = (await container()).slots.content.at(-1);
        assert.equal(inner.text, k.inner);
        await h.caretAt(page, inner.id, inner.text.length);
        await page.keyboard.press("Enter");                                // first Enter: empty paragraph INSIDE the container (both today and target)
        await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.find(b => b.id === cid).slots.content.length === 2, `${k.name}: first Enter did not add an empty paragraph inside`);
        await page.keyboard.press("Enter");                                // second Enter on the empty last paragraph: must exit
        await pause(600);
        const c = await container();
        const bs = await h.blocks(page, "brand_core");
        const after = bs[bs.findIndex(b => b.id === cid) + 1];
        if (c.slots.content.length !== 1) failures.push(`${k.name}: content slot has ${c.slots.content.length} children after the second Enter, expected 1 (the empty paragraph must be removed)`);
        if (!after || after.type !== "core.paragraph" || after.text !== "") failures.push(`${k.name}: block after the container is ${JSON.stringify(after && [after.type, after.text])}, expected an empty paragraph`);
        else {
          const active = await page.evaluate(() => document.activeElement?.getAttribute("data-arca-block-id") ?? null);
          if (active !== after.id) failures.push(`${k.name}: the caret is not in the new paragraph (active block ${active})`);
        }
      }
      assert.equal(failures.length, 0, failures.join(" | "));
    } },
];
