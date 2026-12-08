import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

const MOD = process.platform === "darwin" ? "Meta" : "Control";   // same rule as DEMO/editor.playwright.mjs:8

// Non-throwing settle check for the soft checks of G4-03 and G4-04. Resolves true when the slash or mention
// menu is present (present === true) or absent (present === false) before timeoutMs, false otherwise. The
// deadline runs inside the page, so no fixed sleep is used, and no assertion is wrapped in try/catch: the
// caller records the failure message and the flow's final assert.equal reports it.
const menuSettles = (page, kind, present, timeoutMs) => page.evaluate(
  ([k, want, ms]) => new Promise((resolve) => {
    const start = Date.now();
    const tick = () => {
      if (!!document.querySelector(`[data-harness-menu="${k}"]`) === want) return resolve(true);
      if (Date.now() - start >= ms) return resolve(false);
      setTimeout(tick, 50);
    };
    tick();
  }),
  [kind, present, timeoutMs],
);

export default [
  { id: "G4-01", gap: "G4", title: "Slash menu open: ArrowDown, ArrowDown, Enter select the third item; no block split, caret stays; triggerKeys recorded", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const failures = [];
      const t0 = await h.tree(page);
      const before = h.sec(t0, "brand_core").blocks;
      const S = before.at(-1);
      await h.caretAt(page, S.id, 0);
      await page.keyboard.type("/");
      await h.until(page, () => !!document.querySelector('[data-harness-menu="slash"]'), null, 3000, "slash menu did not open after '/'");
      const ids = await page.evaluate(() => [...document.querySelectorAll('[data-harness-menu="slash"] [data-harness-item]')].map(e => e.getAttribute("data-harness-item")));
      assert.ok(ids.length >= 3, `the harness slash menu needs >= 3 items, has ${JSON.stringify(ids)}`);
      await page.keyboard.press("ArrowDown");
      await page.keyboard.press("ArrowDown");
      const active = await page.evaluate(() => document.querySelector('[data-harness-menu="slash"] [data-harness-item][aria-selected="true"]')?.getAttribute("data-harness-item") ?? null);
      const inBlock = await page.evaluate(() => document.activeElement?.getAttribute("data-arca-block-id") ?? null);
      if (active !== ids[2]) failures.push(`after ArrowDown x2 the active item is ${JSON.stringify(active)}, expected the third (${JSON.stringify(ids[2])})`);
      if (inBlock !== S.id) failures.push(`the caret left the block: active block ${inBlock}, expected ${S.id}`);
      await page.keyboard.press("Enter");
      await new Promise(r => setTimeout(r, 500));
      const keys = (await page.evaluate(() => window.__SECTIONS__.events.triggerKeys)).map(e => e.key);
      if (JSON.stringify(keys) !== JSON.stringify(["ArrowDown", "ArrowDown", "Enter"])) failures.push(`events.triggerKeys = ${JSON.stringify(keys)}`);
      const sel = (await page.evaluate(() => window.__SECTIONS__.events.slash)).filter(e => e.phase === "select").at(-1);
      if (!sel || sel.itemId !== ids[2]) failures.push(`events.slash has no 'select' of ${JSON.stringify(ids[2])}: ${JSON.stringify(sel)}`);
      const tr = await h.tree(page);
      const bs = h.sec(tr, "brand_core").blocks;
      if (bs.some(b => b.text === "/")) failures.push("the '/' text is still in the document (the menu item was not applied)");
      if (bs.length !== before.length) failures.push(`brand_core has ${bs.length} blocks, expected ${before.length} (a split or an unwanted block exists)`);
      for (const key of ["context", "product"]) if (JSON.stringify(h.sec(tr, key).blocks) !== JSON.stringify(h.sec(t0, key).blocks)) failures.push(`${key} changed`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G4-02", gap: "G4", title: "Escape: empty query removes the '/' and the menu stays closed; with query 'ta' the text stays and the menu stays closed", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const menuOpen = () => page.evaluate(() => !!document.querySelector('[data-harness-menu="slash"]'));
      const failures = [];
      const scratch = async () => (await h.blocks(page, "brand_core")).at(-1);
      const textOf = async (id) => (await h.blocks(page, "brand_core")).find(b => b.id === id)?.text;
      // case 1: empty query
      let S = await scratch();
      await h.caretAt(page, S.id, 0);
      await page.keyboard.type("/");
      await h.until(page, () => !!document.querySelector('[data-harness-menu="slash"]'), null, 3000, "slash menu did not open");
      await page.keyboard.press("Escape");
      await pause(400);
      if (await textOf(S.id) !== "") failures.push(`case 1: after Escape the text is ${JSON.stringify(await textOf(S.id))}, expected "" ('/' removed)`);
      if (await menuOpen()) failures.push("case 1: menu still open after Escape");
      await page.keyboard.type("abc");
      await pause(400);
      if (await menuOpen()) failures.push("case 1: menu reopened while typing on after Escape");
      // case 2: query 'ta'
      await t.reset();
      S = await scratch();
      await h.caretAt(page, S.id, 0);
      await page.keyboard.type("/ta");
      await h.until(page, () => !!document.querySelector('[data-harness-menu="slash"]'), null, 3000, "slash menu did not open for '/ta'");
      await page.keyboard.press("Escape");
      await pause(400);
      if (await textOf(S.id) !== "/ta") failures.push(`case 2: after Escape the text is ${JSON.stringify(await textOf(S.id))}, expected "/ta"`);
      if (await menuOpen()) failures.push("case 2: menu still open after Escape");
      await page.keyboard.type("b");
      await pause(400);
      if (await textOf(S.id) !== "/tab") failures.push(`case 2: typing on gave ${JSON.stringify(await textOf(S.id))}, expected "/tab"`);
      if (await menuOpen()) failures.push("case 2: menu reopened when typing on after Escape (the cancel must be sticky)");
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G4-03", gap: "G4", title: "Clicking outside the document closes an open slash menu and an open mention menu", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const failures = [];
      for (const [kind, typed] of [["slash", "/"], ["mention", "Hi @an"]]) {
        await t.reset();
        const S = (await h.blocks(page, "brand_core")).at(-1);
        await h.caretAt(page, S.id, 0);
        await page.keyboard.type(typed);
        await h.until(page, (k) => !!document.querySelector(`[data-harness-menu="${k}"]`), kind, 3000, `${kind} menu did not open`);
        const p = await h.outsidePoint(page);
        await page.mouse.click(p.x, p.y);
        if (!(await menuSettles(page, kind, false, 2000))) failures.push(`${kind} menu stayed open after clicking outside the document`);
        const last = (await page.evaluate((k) => window.__SECTIONS__.events[k], kind)).at(-1);
        if (last?.phase !== "close") failures.push(`${kind}: last event is ${JSON.stringify(last)}, expected phase "close"`);
      }
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G4-04", gap: "G4", title: "Mention opens after '(' and after ','; after insertion the text continues with exactly one space", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const failures = [];
      for (const lead of ["Ping (", "Cc a,"]) {
        const last = (await h.blocks(page, "brand_core")).at(-1);
        const r = await h.cmd(page, "createBlock", { spec: { kind: "paragraph" }, placement: { afterBlockId: last.id } });
        assert.equal(r.ok, true, JSON.stringify(r));
        const id = r.result.blockId;
        await h.ed(page, id).click();
        await page.keyboard.type(`${lead}@an`);
        if (!(await menuSettles(page, "mention", true, 2000))) { failures.push(`'${lead}@an': the mention menu did not open`); continue; }
        const sel = await page.evaluate(() => window.__SECTIONS__.host.mentionSelect("user:ana", "Ana")); assert.equal(sel.ok, true, JSON.stringify(sel)); await h.settle(page);
        await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.find(b => b.id === id)?.inlines.length === 1, `'${lead}@an': no atom inserted`);
        await page.keyboard.type("ok");
        await h.waitTree(page, tr => (h.sec(tr, "brand_core").blocks.find(b => b.id === id)?.text ?? "").endsWith("ok"), "typed text missing");
        const text = (await h.blocks(page, "brand_core")).find(b => b.id === id).text;
        if (text !== `${lead}￼ ok`) failures.push(`'${lead}@an': text is ${JSON.stringify(text)}, expected ${JSON.stringify(`${lead}￼ ok`)} (one space after the atom)`);
      }
      assert.equal(failures.length, 0, failures.join(" | "));
    } },
];
