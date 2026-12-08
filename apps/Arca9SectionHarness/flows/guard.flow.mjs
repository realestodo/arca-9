// G2 guard flows for the Arca-9 section editor (acceptance of the command guard). Expected RED on alpha.3.
// Source: A1 flows work order, section 6.3. Helpers come only from lib/helpers.mjs.
import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

const MOD = process.platform === "darwin" ? "Meta" : "Control";   // same rule as DEMO/editor.playwright.mjs:8

export default [
  { id: "G2-01", gap: "G2", title: "lockSection('context', true): delete/move/convert/duplicate of the section are refused, rootTypes and stateHash unchanged", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const tr0 = await h.tree(page);
      const ctx = h.sec(tr0, "context");
      const lastSection = tr0.at(-1);
      await page.evaluate(() => window.__SECTIONS__.host.lockSection("context", true));
      const rootBefore = await page.evaluate(() => window.__SECTIONS__.rootTypes());
      const cases = [
        ["deleteBlock", { blockId: ctx.id }],
        ["moveBlock", { blockId: ctx.id, target: { kind: "scopeRoot" }, before: { kind: "component", componentIdHex: lastSection.id }, after: { kind: "end" } }],
        ["convertBlock", { blockId: ctx.id, spec: { kind: "paragraph" } }],
        ["duplicate", { blockId: ctx.id }],
      ];
      const failures = [];
      for (const [name, args] of cases) {
        const hashBefore = await page.evaluate(() => window.__SECTIONS__.stateHash());
        const res = await h.cmd(page, name, args);
        if (res.ok !== false || res.code !== "CommandRefused") failures.push(`${name}: expected {ok:false, code:"CommandRefused"}, got ${JSON.stringify(res)}`);
        const hashAfter = await page.evaluate(() => window.__SECTIONS__.stateHash());
        const rootAfter = await page.evaluate(() => window.__SECTIONS__.rootTypes());
        if (hashAfter !== hashBefore) failures.push(`${name}: stateHash changed`);
        if (JSON.stringify(rootAfter) !== JSON.stringify(rootBefore)) failures.push(`${name}: rootTypes changed to ${JSON.stringify(rootAfter)}`);
      }
      const prod = await h.blocks(page, "product");
      const ok = await h.cmd(page, "createBlock", { spec: { kind: "paragraph", text: "allowed" }, placement: { afterBlockId: prod.at(-1).id } });
      if (ok.ok !== true) failures.push(`positive control: createBlock in an unlocked section must succeed, got ${JSON.stringify(ok)}`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G2-02", gap: "G2", title: "All sections locked, product emptied: Backspace repeatedly leaves ONE empty paragraph with the caret in it; typing works", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      for (const k of ["context", "brand_core", "product"]) await page.evaluate((key) => window.__SECTIONS__.host.lockSection(key, true), k);
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const failures = [];
      const prod = await h.blocks(page, "product");
      // (a) G1 path: select all text of product with real input, delete it
      await h.selectAcrossShiftClick(page, prod[0].id, 0, prod.at(-1).id, prod.at(-1).text.length);
      await page.keyboard.press("Backspace");
      await pause(400);
      let now = await h.blocks(page, "product");
      if (!(now.length === 1 && now[0].type === "core.paragraph" && now[0].text === "")) failures.push(`(a) select-all + Backspace left ${now.length} blocks ${JSON.stringify(now.map(b => b.text))}, expected ONE empty paragraph`);
      // (b) reach "one empty paragraph" without G1: empty the last block, delete empty tail blocks, never touch the sole block
      for (let i = 0; i < 20; i += 1) {
        now = await h.blocks(page, "product");
        const last = now.at(-1);
        if (now.length === 1 && last.text === "") break;
        if (last.text.length > 0) { await h.selectRange(page, last.id, 0, last.text.length); await page.keyboard.press("Backspace"); }
        else { await h.caretAt(page, last.id, 0); await page.keyboard.press("Backspace"); }
        await pause(150);
      }
      now = await h.blocks(page, "product");
      assert.ok(now.length === 1 && now[0].text === "", `(b) could not reduce product to one empty paragraph: ${JSON.stringify(now.map(b => b.text))}`);
      // (c) Backspace repeatedly on the sole empty paragraph
      const sole = now[0];
      await h.caretAt(page, sole.id, 0);
      for (let i = 1; i <= 4; i += 1) {
        await page.keyboard.press("Backspace");
        await pause(250);
        const bs = await h.blocks(page, "product");
        if (bs.length !== 1 || bs[0].type !== "core.paragraph" || bs[0].text !== "") { failures.push(`(c) Backspace #${i}: product has ${bs.length} blocks ${JSON.stringify(bs.map(b => b.type))}, expected one empty paragraph`); break; }
        const active = await page.evaluate(() => document.activeElement?.getAttribute("data-arca-block-id") ?? null);
        if (active !== bs[0].id) failures.push(`(c) Backspace #${i}: caret left the empty paragraph (active block ${active})`);
      }
      // (d) typing works in it
      const bs = await h.blocks(page, "product");
      if (bs.length === 1) {
        await h.ed(page, bs[0].id).click();
        await page.keyboard.type("ok");
        try { await h.waitTree(page, tr => h.sec(tr, "product").blocks[0]?.text === "ok", "typed text missing"); } catch (e) { failures.push(`(d) typing into the surviving paragraph failed: ${e.message}`); }
      } else failures.push(`(d) no paragraph left to type into (product has ${bs.length} blocks)`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G2-03", gap: "G2", title: "setReadOnly(block): typing, Backspace, paste and Mod+B change nothing; the next block stays editable; Backspace at offset 0 of the next block does not merge into it", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const orig = await h.blocks(page, "context");
      const [, C2, C3] = orig;
      await page.evaluate((id) => window.__SECTIONS__.host.setReadOnly(id, true), C2.id);
      const failures = [];
      const c2 = async () => (await h.blocks(page, "context")).find(b => b.id === C2.id);
      const frame = page.locator(`[data-harness-replica="A"] div[data-arca-block-id="${C2.id}"]`).first();
      // (a) no editing host for the block
      const hosts = await page.locator(`[data-harness-replica="A"] div[data-arca-block-id="${C2.id}"] [contenteditable="true"]`).count();
      if (hosts !== 0) failures.push(`(a) the read-only block still renders ${hosts} contenteditable host(s)`);
      // (b) real input into it
      await frame.click();
      await page.keyboard.type("zzz");
      await page.keyboard.press("Backspace");
      await frame.click({ clickCount: 3 });
      await page.keyboard.press(`${MOD}+b`);
      const pasteTarget = (await h.ed(page, C2.id).count()) > 0 ? h.ed(page, C2.id) : frame;   // editing host while one exists (RED), else the block frame (GREEN)
      const p = await h.pasteData(page, pasteTarget, { "text/plain": "PASTED" });
      if (!p.supported) t.note(`G2-03 (b): the paste step was not exercised, ClipboardEvent.clipboardData unsupported in ${t.browserName}`);
      await pause(400);
      let cur = await c2();
      if (cur.text !== "Bravo block two" || h.coverage(cur, "core.bold").length) failures.push(`(b) typing/Backspace/paste/Mod+B changed the read-only block: ${JSON.stringify({ text: cur.text, bold: h.coverage(cur, "core.bold") })}`);
      // (c) programmatic edit through the guard
      const res = await h.cmd(page, "editText", { blockId: C2.id, startUtf16: 0, deleteLenUtf16: 0, text: "x" });
      if (res.ok !== false || res.code !== "CommandRefused") failures.push(`(c) editText on the read-only block: expected {ok:false, code:"CommandRefused"}, got ${JSON.stringify(res)}`);
      // (d) the next block is still editable
      await h.caretAt(page, C3.id, C3.text.length);
      await page.keyboard.type("!");
      try { await h.waitTree(page, tr => h.sec(tr, "context").blocks[2].text === "Charlie block three!", "C3 not editable"); } catch (e) { failures.push(`(d) ${e.message}`); }
      // (e) Backspace at offset 0 of C3 must not merge into the read-only C2
      const before = await h.blocks(page, "context");
      await h.caretAt(page, C3.id, 0);
      await page.keyboard.press("Backspace");
      await pause(400);
      const after = await h.blocks(page, "context");
      if (after.length !== before.length) failures.push(`(e) Backspace at offset 0 of C3 changed the block count from ${before.length} to ${after.length}`);
      cur = after.find(b => b.id === C2.id);
      if (!cur || cur.text !== "Bravo block two") failures.push(`(e) read-only C2 text is now ${JSON.stringify(cur?.text)}`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G2-04", gap: "G2", title: "Alt+ArrowUp on the first block and Alt+ArrowDown on the last never move a block out of the section; moveBlock to the root is refused", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const failures = [];
      const before = await h.tree(page);
      const ctx = h.sec(before, "context").blocks;
      const first = ctx[0], last = ctx.at(-1);
      // (a) edges: nothing moves
      await h.caretAt(page, first.id, 3); await page.keyboard.press("Alt+ArrowUp"); await pause(300);
      await h.caretAt(page, last.id, 3); await page.keyboard.press("Alt+ArrowDown"); await pause(300);
      if (JSON.stringify(await h.tree(page)) !== JSON.stringify(before)) failures.push("(a) Alt+Arrow at the section edges changed the document");
      // control: Alt+ArrowDown on the first block swaps it with the second, inside the same section; Alt+ArrowUp swaps back
      await h.caretAt(page, first.id, 3); await page.keyboard.press("Alt+ArrowDown");
      await h.waitTree(page, tr => h.sec(tr, "context").blocks[1]?.id === first.id, "control failed: Alt+ArrowDown did not move the first block down inside the section");
      await h.caretAt(page, first.id, 3); await page.keyboard.press("Alt+ArrowUp"); await pause(400);
      // (b) harness policy: a paragraph may not be moved to the ScopeRoot
      const rootBefore = await page.evaluate(() => window.__SECTIONS__.rootTypes());
      const lastSection = before.at(-1);
      const res = await h.cmd(page, "moveBlock", { blockId: first.id, target: { kind: "scopeRoot" }, before: { kind: "component", componentIdHex: lastSection.id }, after: { kind: "end" } });
      if (res.ok !== false || res.code !== "CommandRefused") failures.push(`(b) moveBlock to root: expected {ok:false, code:"CommandRefused"}, got ${JSON.stringify(res)}`);
      const rootAfter = await page.evaluate(() => window.__SECTIONS__.rootTypes());
      if (JSON.stringify(rootAfter) !== JSON.stringify(rootBefore)) failures.push(`(b) rootTypes changed to ${JSON.stringify(rootAfter)}`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },
  // Added by the lead after the G2 order (its open decision 5): no other flow proves duplicateBlock SUCCEEDING on the engine.
  { id: "G2-05", gap: "G2", title: "duplicate copies a marked paragraph and a heading with a mention atom right after the original; one undo removes the last copy", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const ctx = h.sec(await h.tree(page), "context").blocks;
      const R1 = ctx[3], R2 = ctx[4];
      for (const src of [R1, R2]) {
        const res = await h.cmd(page, "duplicate", { blockId: src.id });
        assert.equal(res.ok, true, `duplicate(${src.id}) = ${JSON.stringify(res)}`);
      }
      const after = h.sec(await h.tree(page), "context").blocks;
      const c1 = after[after.findIndex((b) => b.id === R1.id) + 1];
      const c2 = after[after.findIndex((b) => b.id === R2.id) + 1];
      assert.notEqual(c1.id, R1.id);
      assert.equal(c1.text, R1.text);
      assert.deepEqual(h.coverage(c1, "core.bold"), h.coverage(R1, "core.bold"));
      assert.equal(c2.type, "core.heading");
      assert.deepEqual(c2.fields, R2.fields);
      assert.deepEqual(c2.inlines, R2.inlines);
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      await h.caretAt(page, after[0].id, 0);
      await page.keyboard.press(`${MOD}+z`);
      await h.waitTree(page, (tr) => { const bs = h.sec(tr, "context").blocks; return !bs.some((b) => b.id === c2.id) && bs.some((b) => b.id === c1.id); }, "one undo must remove exactly the last copy");
      const end = h.sec(await h.tree(page), "context").blocks;
      assert.equal(end.length, ctx.length + 1, "after one undo exactly one copy remains");
    } },
];
