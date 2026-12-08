import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

// Base flows B01-B08: the harness and the G0-b acceptance inside a section. Expected GREEN on alpha.3.
// Source: A1-flows-order.md, section 6.1. Helpers and the seed come from lib/helpers.mjs and the seed of section 3.
const MOD = process.platform === "darwin" ? "Meta" : "Control";   // same rule as DEMO/editor.playwright.mjs:8

export default [
  { id: "B01", gap: "base", title: "Lists: '- ', '* ', '1. ', Enter continues, Enter on empty exits, Tab and Shift+Tab", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const bc = () => h.blocks(page, "brand_core");
      const S = (await bc()).at(-1);
      assert.equal(S.type, "core.paragraph"); assert.equal(S.text, "");
      const n0 = (await bc()).length;                                        // 4
      const lt = (b) => b.fields.list_type ?? null;
      const ordinal = (id) => page.locator(`[data-harness-replica="A"] div[data-arca-block-id="${id}"]`).first().getAttribute("data-arca-list-ordinal");
      await h.caretAt(page, S.id, 0);

      // "- " -> bulleted, SAME block id
      await page.keyboard.type("- Bullet one");
      await h.waitTree(page, tr => { const b = h.sec(tr, "brand_core").blocks.at(-1); return b.id === S.id && lt(b) === "bulleted" && b.text === "Bullet one"; }, "'- ' did not turn the scratch paragraph into a bulleted item");
      // Enter continues the list
      await page.keyboard.press("Enter");
      await page.keyboard.type("Bullet two");
      await h.waitTree(page, tr => { const bs = h.sec(tr, "brand_core").blocks; return bs.length === n0 + 1 && lt(bs.at(-1)) === "bulleted" && bs.at(-1).text === "Bullet two"; }, "Enter did not continue the bulleted list");
      // Tab indents, Shift+Tab outdents
      await page.keyboard.press("Tab");
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.at(-1).fields.indent === 1, "Tab did not set indent 1");
      await page.keyboard.press("Shift+Tab");
      await h.waitTree(page, tr => (h.sec(tr, "brand_core").blocks.at(-1).fields.indent ?? 0) === 0, "Shift+Tab did not clear indent");
      // Enter makes an empty third item; Enter on the empty item exits the list (same block becomes a plain paragraph)
      await page.keyboard.press("Enter");
      await page.keyboard.press("Enter");
      await h.waitTree(page, tr => { const bs = h.sec(tr, "brand_core").blocks; return bs.length === n0 + 2 && bs.at(-1).text === "" && lt(bs.at(-1)) === null && lt(bs.at(-2)) === "bulleted"; }, "Enter on an empty item did not exit the list");

      // "* " variant on the (now plain, empty) last block
      await page.keyboard.type("* Star one");
      await page.keyboard.press("Enter");
      await page.keyboard.type("Star two");
      await h.waitTree(page, tr => { const bs = h.sec(tr, "brand_core").blocks; return bs.length === n0 + 3 && lt(bs.at(-2)) === "bulleted" && bs.at(-2).text === "Star one" && lt(bs.at(-1)) === "bulleted" && bs.at(-1).text === "Star two"; }, "'* ' list did not form");
      await page.keyboard.press("Enter");
      await page.keyboard.press("Enter");                                    // exit
      await h.waitTree(page, tr => { const b = h.sec(tr, "brand_core").blocks.at(-1); return b.text === "" && lt(b) === null; }, "second list did not exit");

      // "1. " variant: ordinals 1 and 2
      await page.keyboard.type("1. Num one");
      await page.keyboard.press("Enter");
      await page.keyboard.type("Num two");
      const tr = await h.waitTree(page, tr => { const bs = h.sec(tr, "brand_core").blocks; return lt(bs.at(-2)) === "numbered" && bs.at(-2).text === "Num one" && lt(bs.at(-1)) === "numbered" && bs.at(-1).text === "Num two"; }, "'1. ' list did not form");
      const [one, two] = h.sec(tr, "brand_core").blocks.slice(-2);
      assert.equal(await ordinal(one.id), "1");
      assert.equal(await ordinal(two.id), "2");

      // invariants: still three sections, every new block lives in brand_core.content, replica B identical, no errors
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },

  { id: "B02", gap: "base", title: "Marks: Mod+B, Mod+I, Mod+U on a range inside one block", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const C2 = (await h.blocks(page, "context"))[1];
      assert.equal(C2.text, "Bravo block two");
      await h.selectRange(page, C2.id, 6, 11);                               // "block"
      await page.keyboard.press(`${MOD}+b`);
      await page.keyboard.press(`${MOD}+i`);
      await page.keyboard.press(`${MOD}+u`);
      await h.waitConverged(page);
      const trB = await h.waitTree(page, tr => { const b = h.sec(tr, "context").blocks[1]; return ["core.bold", "core.italic", "core.underline"].every(k => JSON.stringify(h.coverage(b, k)) === "[[6,11]]"); }, "bold, italic and underline over [6,11) did not reach replica B", { replica: "B" });
      const b = h.sec(trB, "context").blocks[1];
      assert.equal(b.id, C2.id); assert.equal(b.text, "Bravo block two");
      const dom = await h.until(page, (id) => { const el = document.querySelector(`[data-harness-replica="B"] div[data-arca-block-id="${id}"]`); if (!el) return null; const d = { strong: el.querySelector("strong")?.textContent, em: el.querySelector("em")?.textContent, u: el.querySelector("u")?.textContent }; return d.strong === "block" && d.em === "block" && d.u === "block" ? d : null; }, C2.id, 3000, "replica B did not render bold, italic and underline over 'block'");
      assert.deepEqual(dom, { strong: "block", em: "block", u: "block" });
      await page.keyboard.press(`${MOD}+b`);                                 // toggle bold off (selection survives the toggle, RT:1776-1779)
      await h.waitTree(page, tr => h.coverage(h.sec(tr, "context").blocks[1], "core.bold").length === 0, "second Mod+B did not clear bold", { replica: "B" });
      // added per A1-flows-order section 4, rule 3 (full replica comparison after edits)
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      // added per A1-flows-order section 4, rule 4 (structure at the end of a B flow)
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },

  { id: "B03", gap: "base", title: "Slash: '/' opens the host menu, slashSelect('table') creates a table in the same section", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      await h.caretAt(page, S.id, 0);
      await page.keyboard.type("/");
      await h.until(page, () => !!document.querySelector('[data-harness-menu="slash"]'), null, 3000, "slash menu did not open after typing '/'");
      assert.ok((await page.evaluate(() => window.__SECTIONS__.events.slash)).some(e => e.phase === "open"), "events.slash has no 'open' record");
      const sel = await page.evaluate(() => window.__SECTIONS__.host.slashSelect("table")); assert.equal(sel.ok, true, JSON.stringify(sel));
      const tr = await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.some(b => b.type === "core.table"), "slashSelect('table') did not create a table inside brand_core");
      assert.ok(!h.sec(tr, "brand_core").blocks.some(b => b.text === "/"), "the '/' text must be consumed");
      await h.until(page, () => !document.querySelector('[data-harness-menu="slash"]'), null, 3000, "slash menu stayed open after selection");
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      await h.waitConverged(page);
      assert.ok(h.sec(await h.tree(page, "B"), "brand_core").blocks.some(b => b.type === "core.table"));
      // added per A1-flows-order section 4, rule 3 (full replica comparison after edits)
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },

  { id: "B04", gap: "base", title: "Mention: '@an' opens the host menu, mentionSelect inserts ONE atom and removes '@an'", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      await h.caretAt(page, S.id, 0);
      await page.keyboard.type("Hi @an");
      await h.until(page, () => !!document.querySelector('[data-harness-menu="mention"]'), null, 3000, "mention menu did not open after '@an'");
      const sel = await page.evaluate(() => window.__SECTIONS__.host.mentionSelect("user:ana", "Ana")); assert.equal(sel.ok, true, JSON.stringify(sel)); await h.settle(page);
      const tr = await h.waitTree(page, tr => { const b = h.sec(tr, "brand_core").blocks.at(-1); return b.inlines.length === 1; }, "mentionSelect did not insert an atom");
      const b = h.sec(tr, "brand_core").blocks.at(-1);
      assert.equal(b.id, S.id);
      assert.ok(b.text === "Hi ￼" || b.text === "Hi ￼ ", `'@an' must be replaced by exactly one atom (plus, once G4 lands, the one appended space); got ${JSON.stringify(b.text)}`);
      assert.equal(b.inlines[0].kind, "core.mention");
      assert.equal(b.inlines[0].offset, 3);
      assert.ok(JSON.stringify(b.inlines[0].value).includes("user:ana"));
      await h.waitConverged(page);
      await h.until(page, (id) => document.querySelectorAll(`[data-harness-replica="B"] div[data-arca-block-id="${id}"] [data-arca-inline="core.mention"]`).length === 1, S.id, 3000, "replica B did not render exactly one mention atom");
      await h.until(page, () => !document.querySelector('[data-harness-menu="mention"]'), null, 3000, "mention menu stayed open");
      // added per A1-flows-order section 4, rule 3 (full replica comparison after edits)
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      // added per A1-flows-order section 4, rule 4 (structure at the end of a B flow)
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },

  { id: "B05", gap: "base", title: "Paste hooks: a pasted file calls onPasteFiles, a bare URL calls onPasteUrl, both with the block id", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      await h.caretAt(page, S.id, 0);
      const f = await h.pasteData(page, h.ed(page, S.id), {}, { files: [{ name: "diagram.png", type: "image/png", content: "hello" }] });
      if (!f.supported) t.skip(`ClipboardEvent.clipboardData unsupported in ${t.browserName}`);
      const files = await h.until(page, () => { const e = window.__SECTIONS__.events.pasteFiles; return e.length ? e : null; }, null, 3000, "onPasteFiles was not called");
      assert.equal(files.length, 1); assert.equal(files[0].blockId, S.id); assert.deepEqual(files[0].names, ["diagram.png"]);
      await h.caretAt(page, S.id, 0);
      await h.pasteData(page, h.ed(page, S.id), { "text/plain": "https://example.com/spec" });
      const urls = await h.until(page, () => { const e = window.__SECTIONS__.events.pasteUrl; return e.length ? e : null; }, null, 3000, "onPasteUrl was not called");
      assert.equal(urls.length, 1); assert.equal(urls[0].blockId, S.id); assert.equal(urls[0].url, "https://example.com/spec");
      // added per A1-flows-order section 4, rules 3 and 4 (the URL paste may insert text: compare replicas and structure)
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },

  { id: "B06", gap: "base", title: "Containers: callout, toggle, column group and code block created inside a section and typed into", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const bc = () => h.blocks(page, "brand_core");
      const freshEmpty = async () => {
        const last = (await bc()).at(-1);
        if (last.type === "core.paragraph" && last.text === "" && (last.fields.list_type ?? null) === null) return last.id;
        const r = await h.cmd(page, "createBlock", { spec: { kind: "paragraph" }, placement: { afterBlockId: last.id } });
        assert.equal(r.ok, true, JSON.stringify(r));
        return r.result.blockId;
      };
      const run = async (item, text) => {
        const id = await freshEmpty();
        await h.ed(page, id).click();
        await page.keyboard.type("/");
        await h.until(page, () => !!document.querySelector('[data-harness-menu="slash"]'), null, 3000, `slash menu did not open for ${item}`);
        const before = await page.evaluate(() => document.activeElement?.getAttribute("data-arca-text-id") ?? null);
        const sel = await page.evaluate((i) => window.__SECTIONS__.host.slashSelect(i), item);
        assert.equal(sel.ok, true, `slashSelect(${item}) = ${JSON.stringify(sel)}`);
        await h.until(page, (b) => { const x = document.activeElement?.getAttribute?.("data-arca-text-id") ?? null; return x !== null && x !== b; }, before, 3000, `focus did not move into the new ${item} block`);
        await page.keyboard.type(text);
      };
      await run("callout", "Inside callout");
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.some(b => b.type === "core.callout" && b.slots.content?.[0]?.text === "Inside callout"), "callout did not get the typed text in its content paragraph");
      await run("details", "Toggle summary");
      await h.until(page, () => !!document.querySelector('[data-harness-replica="A"] [data-arca-details-content]'), null, 3000, "toggle content is not open after creation");
      await page.locator('[data-harness-replica="A"] [data-arca-details-content] [data-arca-rich-editor="true"]').first().click();
      await page.keyboard.type("Toggle body");
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.some(b => b.type === "core.details" && b.slots.summary?.[0]?.text === "Toggle summary" && b.slots.content?.[0]?.text === "Toggle body"), "toggle summary/content text missing");
      await run("code-block", "const x = 1;");
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.some(b => b.type === "core.code-block" && b.text === "const x = 1;"), "code block text missing");
      await run("column-group", "Column A text");
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.some(b => b.type === "core.column-group" && b.slots.columns?.[0]?.slots.content?.[0]?.text === "Column A text"), "column group first column text missing");
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },

  { id: "B07", gap: "base", title: "Table 3x3: text typed into two cells lands in those cells", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      const r = await h.cmd(page, "createBlock", { spec: { kind: "table", rows: 3, columns: 3, headerRow: false }, placement: { afterBlockId: S.id } });
      assert.equal(r.ok, true, JSON.stringify(r));
      const cell = (row, col) => page.locator('[data-harness-replica="A"] table[data-arca-table-grid] tbody tr').nth(row).locator("[data-arca-table-cell]").nth(col).locator('[data-arca-rich-editor="true"]');
      await cell(0, 0).click(); await page.keyboard.type("R1C1");
      await cell(2, 1).click(); await page.keyboard.type("R3C2");
      const tr = await h.waitTree(page, tr => { const t3 = h.sec(tr, "brand_core").blocks.find(b => b.id === r.result.blockId); return t3 && h.cellGrid(t3)[2][1] === "R3C2" && h.cellGrid(t3)[0][0] === "R1C1"; }, "typed cell text missing from the table");
      const grid = h.cellGrid(h.sec(tr, "brand_core").blocks.find(b => b.id === r.result.blockId));
      assert.deepEqual(grid, [["R1C1", "", ""], ["", "", ""], ["", "R3C2", ""]]);
      await h.waitConverged(page);
      assert.deepEqual(h.cellGrid(h.sec(await h.tree(page, "B"), "brand_core").blocks.find(b => b.id === r.result.blockId)), grid);
      // added per A1-flows-order section 4, rule 3 (full replica comparison after edits)
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      // added per A1-flows-order section 4, rule 4 (structure at the end of a B flow)
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },

  { id: "B08", gap: "base", title: "Section boundaries: Enter at the end creates a block in the SAME section; Backspace at offset 0 of a first block changes nothing outside", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const before = await h.tree(page);
      const C4 = h.sec(before, "context").blocks.at(-1);
      assert.equal(C4.text, "Delta block four");
      await h.caretAt(page, C4.id, C4.text.length);
      await page.keyboard.press("Enter");
      const tr = await h.waitTree(page, tr => h.sec(tr, "context").blocks.length === 8, "Enter at the end of the last block did not add a block to context");
      const ctx = h.sec(tr, "context").blocks;
      assert.equal(ctx.at(-1).type, "core.paragraph"); assert.equal(ctx.at(-1).text, "");
      assert.equal(ctx.at(-2).id, C4.id); assert.equal(ctx.at(-2).text, C4.text);
      for (const key of ["brand_core", "product"]) assert.deepEqual(h.sec(tr, key).blocks, h.sec(before, key).blocks, `${key} changed`);
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
      // Backspace at offset 0 of the first block of two sections: the whole document stays identical
      const snap = await h.tree(page);
      for (const key of ["context", "brand_core"]) {
        const first = h.sec(snap, key).blocks[0];
        await h.caretAt(page, first.id, 0);
        await page.keyboard.press("Backspace");
        await new Promise(r => setTimeout(r, 400));                        // let any async command land before comparing
        assert.deepEqual(await h.tree(page), snap, `Backspace at offset 0 of the first block of ${key} changed the document`);
      }
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
    } },
];
