// Work order A1, section 6.6: drag and drop flows G5-01 and G5-03.
// Helpers are imported from ../lib/helpers.mjs only.
import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

export default [
  { id: "G5-01", gap: "G5", title: "A file dropped over the second block calls onDropFiles with that block and a position; no navigation", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      t.note("Real OS file drops are not automated: this flow uses synthetic DragEvents from h.dropFiles (ruling 16); the manual checklist stays with the lead.");
      const before = await h.tree(page);
      const ctxSection = h.sec(before, "context");
      const C2 = ctxSection.blocks[1];
      const url0 = page.url();
      let navs = 0;
      page.on("framenavigated", () => { navs += 1; });
      const failures = [];
      const file = [{ name: "brand.png", type: "image/png", content: "png-bytes" }];
      const lower = await h.dropFiles(page, h.ed(page, C2.id), file, { vertical: "lower" });
      if (!lower.supported) t.skip(`DragEvent dataTransfer unsupported in ${t.browserName}`);
      if (lower.dragover !== true) failures.push("dragover was not default-prevented (the drop would not be accepted)");
      if (lower.drop !== true) failures.push("drop was not default-prevented (a real browser would navigate to the file)");
      const upper = await h.dropFiles(page, h.ed(page, C2.id), file, { vertical: "upper" });
      if (upper.drop !== true) failures.push("upper-half drop was not default-prevented");
      await new Promise(r => setTimeout(r, 500));
      const evs = await page.evaluate(() => window.__SECTIONS__.events.dropFiles);
      if (evs.length !== 2) failures.push(`events.dropFiles has ${evs.length} records, expected 2`);
      else {
        for (const [i, pos] of [[0, "after"], [1, "before"]]) {
          const p = evs[i].placement;
          if (JSON.stringify(evs[i].names) !== JSON.stringify(["brand.png"])) failures.push(`drop ${i}: names ${JSON.stringify(evs[i].names)}`);
          if (p.blockId !== C2.id) failures.push(`drop ${i}: placement.blockId ${p.blockId}, expected ${C2.id}`);
          if (p.position !== pos) failures.push(`drop ${i}: placement.position ${p.position}, expected ${pos}`);
          const tg = p.target; if (!tg || tg.kind !== "slot" || tg.parentIdHex !== ctxSection.id || tg.slot !== "content") failures.push(`drop ${i}: placement.target ${JSON.stringify(p.target)}`);
          if (!Number.isInteger(p.index)) failures.push(`drop ${i}: placement.index ${p.index}`);
        }
      }
      if (page.url() !== url0 || navs !== 0) failures.push(`the page navigated (${navs} navigation event(s), url ${page.url()})`);
      if (JSON.stringify(await h.tree(page)) !== JSON.stringify(before)) failures.push("the document changed although the host only records drops");
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G5-02", gap: "G5", title: "Image intake: placement recorded, a remote paragraph lands above, the image is created right after the block it was dropped on, same section", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      t.note("Real OS file drops are not automated: this flow uses synthetic DragEvents from h.dropFiles (ruling 16); the manual checklist stays with the lead.");
      const orig = await h.blocks(page, "context");
      const C2 = orig[1];
      const r = await h.dropFiles(page, h.ed(page, C2.id), [{ name: "brand.png", type: "image/png", content: "x" }], { vertical: "lower" });
      if (!r.supported) t.skip(`DragEvent dataTransfer unsupported in ${t.browserName}`);
      const evs = await h.until(page, () => { const e = window.__SECTIONS__.events.dropFiles; return e.length ? e : null; }, null, 3000, "onDropFiles was not called: the host never received a placement");
      const placement = evs[0].placement;
      assert.equal(placement.blockId, C2.id);
      assert.equal(placement.position, "after");
      await page.evaluate((id) => window.__SECTIONS__.remote.insertParagraph("context", { beforeBlockId: id }, "FROM-B"), C2.id);
      await h.waitTree(page, tr => h.sec(tr, "context").blocks.some(b => b.text === "FROM-B"), "the remote paragraph did not reach replica A");
      const anchor = placement.position === "after" ? { afterBlockId: placement.blockId } : { beforeBlockId: placement.blockId };
      const res = await h.cmd(page, "createBlock", { spec: { kind: "image", url: "https://example.com/brand.png", caption: "brand.png" }, placement: anchor });
      assert.equal(res.ok, true, JSON.stringify(res));
      const ctx = await h.blocks(page, "context");
      const order = ctx.slice(0, 6).map(b => (b.id === res.result.blockId ? "IMG" : b.text));
      assert.deepEqual(order, ["Alpha block one", "FROM-B", "Bravo block two", "IMG", "Charlie block three", "Hotel block eight"]);
      assert.equal(ctx.find(b => b.id === res.result.blockId).type, "core.image");
      assert.equal(ctx.length, orig.length + 2);
      for (const key of ["brand_core", "product"]) assert.ok(!h.sec(await h.tree(page), key).blocks.some(b => b.type === "core.image"), `the image leaked into ${key}`);
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
    } },

  { id: "G5-03", gap: "G5", title: "Block drag: block 3 dropped on the upper half of block 1 becomes first; indicator shown; a drop outside any section is refused", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const pause = (ms) => new Promise(r => setTimeout(r, ms));
      const indicators = () => page.evaluate(() => document.querySelectorAll("[data-harness-drop-indicator]").length);
      const startDrag = async (id) => {
        const grab = await h.pointOf(page, id, 2);
        await page.mouse.move(grab.x, grab.y);
        await page.mouse.down();
        const started = await page.evaluate((b) => window.__SECTIONS__.host.startBlockDrag(b), id);
        if (!started || started.ok !== true) { await page.mouse.up(); assert.fail(`host.startBlockDrag(${id}) = ${JSON.stringify(started)}`); }
      };
      const orig = await h.blocks(page, "context");
      const [C1, , C3] = orig;
      // part 1: move block 3 to the top
      await startDrag(C3.id);
      const b1 = await h.ed(page, C1.id).boundingBox();
      await page.mouse.move(b1.x + 30, b1.y + b1.height * 0.25, { steps: 12 });
      await h.until(page, () => document.querySelectorAll("[data-harness-drop-indicator]").length === 1, null, 2000, "no [data-harness-drop-indicator] while hovering the upper half of block 1");
      await page.mouse.up();
      await h.waitTree(page, tr => h.sec(tr, "context").blocks[0].id === C3.id, "block 3 is not first in the section after the drop");
      const ctx = await h.blocks(page, "context");
      assert.deepEqual(ctx.map(b => b.id), [C3.id, ...orig.filter(b => b.id !== C3.id).map(b => b.id)]);
      await h.until(page, () => document.querySelectorAll("[data-harness-drop-indicator]").length === 0, null, 2000, "the indicator stayed after the drop");
      const drops = await page.evaluate(() => window.__SECTIONS__.events.blockDrop);
      assert.equal(drops.length, 1); assert.equal(drops[0].accepted, true); assert.equal(drops[0].blockId, C3.id);
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      // part 2: a drop outside any section is refused
      const snap = await h.tree(page);
      const C4 = h.sec(snap, "context").blocks.at(-1);
      await startDrag(C4.id);
      const out = await h.outsidePoint(page);
      await page.mouse.move(out.x, out.y, { steps: 12 });
      await pause(300);
      assert.equal(await indicators(), 0, "an indicator is drawn over a point outside every section");
      await page.mouse.up();
      await pause(400);
      const drops2 = await page.evaluate(() => window.__SECTIONS__.events.blockDrop);
      assert.equal(drops2.length, 2);
      assert.equal(drops2[1].blockId, C4.id); assert.equal(drops2[1].accepted, false, "a drop outside any section was accepted");
      assert.deepEqual(await h.tree(page), snap, "the refused drop changed the document");
    } },
];
