// G1 flows: selection, copy, cut and paste across section blocks.
// Source of truth: A1-flows-order.md section 6.2 (G1-01..G1-07), expected RED on alpha.3.
import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

const MOD = process.platform === "darwin" ? "Meta" : "Control"; // same rule as DEMO/editor.playwright.mjs:8

// Local helper: document structure reduced to block type and text.
const sig = (bs) => bs.map(b => [b.type, b.text]);

export default [
  { id: "G1-01", gap: "G1", title: "Select block 1 middle .. block 3 middle, type X: ONE block (head + X + tail), ONE undo restores all three", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const verify = async (orig, exactTail) => {
        await h.waitConverged(page);
        const ctx = await h.blocks(page, "context");
        assert.equal(ctx.length, orig.length - 2, `three blocks must become one: context has ${ctx.length} blocks, texts ${JSON.stringify(ctx.map(b => b.text))}`);
        const merged = ctx[0];
        assert.equal(merged.id, orig[0].id, "the merged block must keep the first block's id");
        assert.ok(merged.text.startsWith("Alpha X"), `head + X expected, got ${JSON.stringify(merged.text)}`);
        const tail = merged.text.slice("Alpha X".length);
        if (exactTail) assert.equal(tail, "block three");
        else assert.ok(tail.length > 0 && tail.length < orig[2].text.length && orig[2].text.endsWith(tail), `tail ${JSON.stringify(tail)} must be a proper suffix of ${JSON.stringify(orig[2].text)}`);
        assert.deepEqual(sig(ctx.slice(1)), sig(orig.slice(3)), "blocks after the selection must be untouched");
        assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"), "replica B differs");
        await page.keyboard.press(`${MOD}+z`);                              // ONE undo
        await h.waitTree(page, tr => h.sec(tr, "context").blocks.length === orig.length, "ONE undo did not restore the three blocks");
        assert.deepEqual(sig(await h.blocks(page, "context")), sig(orig));
      };
      // K: keyboard
      let orig = await h.blocks(page, "context");
      await h.selectAcrossKeys(page, orig[0].id, 6, 2);
      await page.keyboard.type("X");
      await verify(orig, false);
      // M: mouse drag, exact
      await t.reset();
      orig = await h.blocks(page, "context");
      await h.selectAcrossDrag(page, orig[0].id, 6, orig[2].id, 8);
      await page.keyboard.type("X");
      await verify(orig, true);
    } },

  { id: "G1-02", gap: "G1", title: "Same selection, Backspace (and Delete): head + tail in ONE block", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const check = async (orig, exactTail) => {
        await h.waitConverged(page);
        const ctx = await h.blocks(page, "context");
        assert.equal(ctx.length, orig.length - 2, `three blocks must become one: ${JSON.stringify(ctx.map(b => b.text))}`);
        const merged = ctx[0];
        assert.equal(merged.id, orig[0].id);
        assert.ok(merged.text.startsWith("Alpha "), JSON.stringify(merged.text));
        const tail = merged.text.slice("Alpha ".length);
        if (exactTail) assert.equal(tail, "block three");
        else assert.ok(tail.length > 0 && tail.length < orig[2].text.length && orig[2].text.endsWith(tail), `tail ${JSON.stringify(tail)}`);
        assert.deepEqual(sig(ctx.slice(1)), sig(orig.slice(3)));
        assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      };
      let orig = await h.blocks(page, "context");
      await h.selectAcrossKeys(page, orig[0].id, 6, 2);
      await page.keyboard.press("Backspace");
      await check(orig, false);
      await t.reset();
      orig = await h.blocks(page, "context");
      await h.selectAcrossDrag(page, orig[0].id, 6, orig[2].id, 8);
      await page.keyboard.press("Delete");
      await check(orig, true);
    } },

  { id: "G1-03", gap: "G1", title: "Same selection, Mod+B: every covered range is bold, texts unchanged", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const orig = await h.blocks(page, "context");
      await h.selectAcrossDrag(page, orig[0].id, 6, orig[2].id, 8);
      await page.keyboard.press(`${MOD}+b`);
      await h.waitConverged(page);
      const ctx = await h.blocks(page, "context", "B");
      assert.deepEqual(sig(ctx.slice(0, 3)), sig(orig.slice(0, 3)), "texts must be unchanged");
      assert.deepEqual(h.coverage(ctx[0], "core.bold"), [[6, orig[0].text.length]], "C1 bold range");
      assert.deepEqual(h.coverage(ctx[1], "core.bold"), [[0, orig[1].text.length]], "C2 (fully covered) must be entirely bold");
      assert.deepEqual(h.coverage(ctx[2], "core.bold"), [[0, 8]], "C3 bold range");
      assert.deepEqual(h.coverage(ctx[3], "core.bold"), [[6, 11]], "R1 keeps only its seeded bold");
      // keyboard variant: same property, last block covered up to a proper non-empty prefix
      await t.reset();
      const o2 = await h.blocks(page, "context");
      await h.selectAcrossKeys(page, o2[0].id, 6, 2);
      await page.keyboard.press(`${MOD}+b`);
      await h.waitConverged(page);
      const c2 = await h.blocks(page, "context", "B");
      const cov3 = h.coverage(c2[2], "core.bold");
      assert.equal(cov3.length, 1, JSON.stringify(cov3));
      assert.equal(cov3[0][0], 0);
      assert.ok(cov3[0][1] > 0 && cov3[0][1] < o2[2].text.length, `C3 bold end ${cov3[0][1]}`);
      assert.deepEqual(h.coverage(c2[1], "core.bold"), [[0, o2[1].text.length]]);
    } },

  { id: "G1-04", gap: "G1", title: "Copy and cut a cross-block selection: text/plain, text/html (three block elements) and the private MIME", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const orig = await h.blocks(page, "context");
      const [R1, R2, R3] = orig.slice(3, 6);
      await h.selectAcrossDrag(page, R1.id, 6, R3.id, 7);
      const rec = await h.copyOrCut(page, "copy");
      if (!rec) t.skip(`copy command not delivered in ${t.browserName}`);
      if (rec.synthetic) t.note("synthetic copy fallback");
      const by = rec.byType;
      assert.ok(by["text/plain"] !== undefined, `the package wrote no text/plain on copy (setData log: ${JSON.stringify(rec.setData.map(x => x.type))})`);
      const lines = by["text/plain"].split("\n");
      assert.equal(lines.length, 3, JSON.stringify(by["text/plain"]));
      assert.equal(lines[0], "block eight");
      assert.match(lines[1], /^India\s.*nine$/);
      assert.equal(lines[2].replace(/^(?:- |\* |\d+\. )/, ""), "Juliet ");
      assert.ok(by["text/html"] !== undefined, "no text/html written");
      const nBlocks = await page.evaluate((html) => new DOMParser().parseFromString(html, "text/html").body.querySelectorAll("p,h1,h2,h3,h4,h5,h6,li,blockquote,pre").length, by["text/html"]);
      assert.equal(nBlocks, 3, "text/html must contain three block elements");
      const raw = by["application/x-arca9-blocks+json"];
      assert.ok(typeof raw === "string" && raw.length > 2, "private MIME application/x-arca9-blocks+json missing");
      const parsed = JSON.parse(raw);                                          // shape per G1-design.md
      assert.equal(parsed.version, 1);                                         // shape
      assert.deepEqual(parsed.blocks.map(b => b.type), ["core.paragraph", "core.heading", "core.paragraph"]);   // shape
      assert.equal(rec.defaultPrevented, true, "copy must preventDefault so the browser does not add its own serialization");
      // cut: same payload, document as in G1-02
      const cut = await h.copyOrCut(page, "cut");
      assert.ok(cut, "cut event not delivered");
      if (cut.synthetic) t.note("synthetic cut fallback");
      assert.deepEqual(cut.byType, by, "cut must write the same payload as copy");
      await h.waitConverged(page);
      const ctx = await h.blocks(page, "context");
      assert.equal(ctx.length, orig.length - 2);
      assert.equal(ctx[3].id, R1.id);
      assert.equal(ctx[3].text, "Hotel block ten");
      assert.deepEqual(h.coverage(ctx[3], "core.bold"), []);
      assert.deepEqual(sig(ctx.slice(0, 3)), sig(orig.slice(0, 3)));
      assert.equal(ctx[4].text, "Delta block four");
    } },

  { id: "G1-05", gap: "G1", title: "Paste the cut payload at the end of another section: types, marks and the mention atom come back; ONE undo removes them", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const orig = await h.blocks(page, "context");
      const [R1, , R3] = orig.slice(3, 6);
      await h.selectAcrossDrag(page, R1.id, 6, R3.id, 7);
      const cut = await h.copyOrCut(page, "cut");
      if (!cut) t.skip(`cut command not delivered in ${t.browserName}`);
      if (cut.synthetic) t.note("synthetic cut fallback");
      assert.ok(cut.byType["application/x-arca9-blocks+json"], "cut wrote no private MIME, nothing to paste");
      await h.waitConverged(page);
      const bcBefore = await h.blocks(page, "brand_core");                   // [B1, B2, B3, S]
      const S = bcBefore.at(-1);
      await h.ed(page, S.id).click();
      const r = await h.pasteData(page, h.ed(page, S.id), cut.byType);
      if (!r.supported) t.skip(`ClipboardEvent.clipboardData unsupported in ${t.browserName}`);
      assert.equal(r.defaultPrevented, true, "paste must be handled (preventDefault)");
      const tr = await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.length === bcBefore.length + 2, `paste did not recreate three blocks after B3: ${JSON.stringify(bcBefore.map(b => b.text))}`);
      const bs = h.sec(tr, "brand_core").blocks;
      assert.deepEqual(sig(bs.slice(0, 3)), sig(bcBefore.slice(0, 3)));
      const [p1, p2, p3] = bs.slice(3);
      assert.equal(p1.type, "core.paragraph"); assert.equal(p1.text, "block eight");
      assert.deepEqual(h.coverage(p1, "core.bold"), [[0, 5]], "bold mark of 'block' must survive");
      assert.equal(p2.type, "core.heading"); assert.equal(p2.fields.level, 2);
      assert.match(p2.text, /^India ￼ nine$/);
      assert.equal(p2.inlines.length, 1); assert.equal(p2.inlines[0].kind, "core.mention");
      assert.equal(p3.type, "core.paragraph"); assert.equal(p3.fields.list_type, "bulleted"); assert.equal(p3.text, "Juliet ");
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      await page.keyboard.press(`${MOD}+z`);                                 // ONE undo removes all pasted content
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.length === bcBefore.length, "ONE undo did not remove the pasted blocks");
      assert.deepEqual(sig(await h.blocks(page, "brand_core")), sig(bcBefore));
      assert.equal((await h.blocks(page, "context")).length, orig.length - 2, "the undo must not also undo the cut");
    } },

  { id: "G1-06", gap: "G1", title: "Paste plain text 'uno\\ndos\\ntres' into an empty paragraph: three paragraphs, ONE undo", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const before = await h.blocks(page, "brand_core");
      const S = before.at(-1);
      await h.ed(page, S.id).click();
      const r = await h.pasteData(page, h.ed(page, S.id), { "text/plain": "uno\ndos\ntres" });
      if (!r.supported) t.skip(`ClipboardEvent.clipboardData unsupported in ${t.browserName}`);
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.at(-1).text !== "", "the pasted text never arrived");
      const bs = await h.blocks(page, "brand_core");
      assert.deepEqual(sig(bs.slice(-3)), [["core.paragraph", "uno"], ["core.paragraph", "dos"], ["core.paragraph", "tres"]], `got ${JSON.stringify(sig(bs.slice(3)))}`);
      assert.equal(bs.length, before.length + 2);
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
      await page.keyboard.press(`${MOD}+z`);
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.length === before.length && h.sec(tr, "brand_core").blocks.at(-1).text === "", "ONE undo did not remove the pasted paragraphs");
      assert.deepEqual(sig(await h.blocks(page, "brand_core")), sig(before), "ONE undo must restore the brand_core blocks as they were before the paste");
    } },

  { id: "G1-07", gap: "G1", title: "Selection from the last block of context to the first of brand_core, Backspace: both sections intact, text removed in each, nothing merged", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const strip = (tr) => tr.map(s => ({ key: s.key, id: s.id, title: s.title, description: s.description, locked: s.locked }));
      const check = async (before, exactB1) => {
        await h.waitConverged(page);
        const after = await h.tree(page);
        assert.deepEqual(strip(after), strip(before), "sections (keys, ids, titles) must be untouched");
        assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.rootTypes()), ["com.irrumpe.section", "com.irrumpe.section", "com.irrumpe.section"]);
        const c4 = h.sec(before, "context").blocks.at(-1), b1 = h.sec(before, "brand_core").blocks[0];
        const c4a = h.sec(after, "context").blocks.at(-1), b1a = h.sec(after, "brand_core").blocks[0];
        assert.equal(h.sec(after, "context").blocks.length, h.sec(before, "context").blocks.length, "context must keep its block count (nothing merged across the boundary)");
        assert.equal(h.sec(after, "brand_core").blocks.length, h.sec(before, "brand_core").blocks.length);
        assert.equal(c4a.id, c4.id); assert.equal(b1a.id, b1.id);
        assert.equal(c4a.text, "Delta ", "tail of C4 must be removed");
        assert.ok(b1a.text !== b1.text && b1a.text.length > 0 && b1.text.endsWith(b1a.text), `head of B1 must be removed, got ${JSON.stringify(b1a.text)}`);
        if (exactB1) assert.equal(b1a.text, "block five");
      };
      let before = await h.tree(page);
      let C4 = h.sec(before, "context").blocks.at(-1), B1 = h.sec(before, "brand_core").blocks[0];
      await h.selectAcrossDrag(page, C4.id, 6, B1.id, 5);
      await page.keyboard.press("Backspace");
      await check(before, true);
      await t.reset();
      before = await h.tree(page);
      C4 = h.sec(before, "context").blocks.at(-1);
      await h.selectAcrossKeys(page, C4.id, 6, 1);
      await page.keyboard.press("Backspace");
      await check(before, false);
    } },
  // Added by the lead after the G1 review. Finding 1: text merged into a block must not inherit a mark it did not carry.
  { id: "G1-08", gap: "G1", title: "Backspace merges a plain paragraph into a paragraph that ENDS in bold: the merged text is not bold", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      assert.equal(S.text, "", "seed: the last block of brand_core is the empty scratch paragraph");
      await h.caretAt(page, S.id, 0);
      await page.keyboard.type("Hello world");
      await h.selectRange(page, S.id, 6, 11);
      await page.keyboard.press(`${MOD}+b`);
      await h.waitTree(page, (tr) => JSON.stringify(h.coverage(h.sec(tr, "brand_core").blocks.at(-1), "core.bold")) === "[[6,11]]", "bold over 'world' not applied");
      await h.caretAt(page, S.id, 11);
      await page.keyboard.press("Enter");
      await page.keyboard.type("plain");
      const two = await h.waitTree(page, (tr) => h.sec(tr, "brand_core").blocks.at(-1).text === "plain", "second paragraph not created");
      const second = h.sec(two, "brand_core").blocks.at(-1);
      await h.caretAt(page, second.id, 0);
      await page.keyboard.press("Backspace");
      const merged = await h.waitTree(page, (tr) => h.sec(tr, "brand_core").blocks.at(-1).text === "Hello worldplain", "the two paragraphs did not merge");
      const block = h.sec(merged, "brand_core").blocks.at(-1);
      assert.deepEqual(h.coverage(block, "core.bold"), [[6, 11]], "only 'world' may be bold after the merge");
      await h.waitConverged(page);
      assert.deepEqual(h.coverage(h.sec(await h.tree(page, "B"), "brand_core").blocks.at(-1), "core.bold"), [[6, 11]], "replica B must agree");
    } },
  // Finding 2: a slot that takes one child (a details summary) must accept a multi-line paste as flattened text, not fail.
  { id: "G1-09", gap: "G1", title: "Multi-line plain text pasted into a details summary stays in the summary as one block and reports no error", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      const made = await h.cmd(page, "createBlock", { spec: { kind: "details" }, placement: { afterBlockId: S.id } });
      assert.equal(made.ok, true, JSON.stringify(made));
      const details = await h.waitTree(page, (tr) => h.sec(tr, "brand_core").blocks.at(-1).type === "core.details" ? tr : null, "details block not created");
      const d = h.sec(details, "brand_core").blocks.at(-1);
      const summary = d.slots.summary?.[0];
      assert.ok(summary, `details has no summary child: ${JSON.stringify(Object.keys(d.slots))}`);
      await h.caretAt(page, summary.id, 0);
      await page.keyboard.type("Ti");
      const p = await h.pasteData(page, h.ed(page, summary.id), { "text/plain": "uno\ndos" });
      if (!p.supported) t.skip(`synthetic paste unsupported in ${t.browserName}`);
      const after = await h.waitTree(page, (tr) => { const x = h.sec(tr, "brand_core").blocks.at(-1); return (x.slots.summary?.[0]?.text ?? "").includes("dos") ? tr : null; }, "pasted text did not reach the summary");
      const dd = h.sec(after, "brand_core").blocks.at(-1);
      assert.equal(dd.slots.summary.length, 1, "the summary slot must keep exactly one block");
      assert.match(dd.slots.summary[0].text, /^Tiuno[\s\S]dos$/, `summary text ${JSON.stringify(dd.slots.summary[0].text)}`);
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), [], "no host error may be reported");
    } },
  // Finding 7 of the G1 review: a cut must not delete a whole block the clipboard cannot carry.
  { id: "G1-10", gap: "G1", title: "Cut over a range that contains a divider: the divider stays, both text ends are cut, nothing merges across it", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const orig = await h.blocks(page, "context");
      const [C1, C2] = orig;
      const made = await h.cmd(page, "createBlock", { spec: { kind: "horizontal-rule" }, placement: { afterBlockId: C1.id } });
      assert.equal(made.ok, true, JSON.stringify(made));
      const withRule = await h.waitTree(page, (tr) => h.sec(tr, "context").blocks[1]?.type === "core.horizontal-rule" ? tr : null, "divider not created after C1");
      const rule = h.sec(withRule, "context").blocks[1];
      await h.selectAcrossDrag(page, C1.id, 6, C2.id, 6);
      const cut = await h.copyOrCut(page, "cut");
      assert.ok(cut, "cut event not delivered");
      if (cut.synthetic) t.note("synthetic cut fallback");
      assert.equal(cut.byType["text/plain"], "block one\nblock two".replace("block two", "Bravo "), `text/plain ${JSON.stringify(cut.byType["text/plain"])}`);
      const after = await h.waitTree(page, (tr) => h.sec(tr, "context").blocks[0].text === "Alpha " ? tr : null, "the head block was not cut");
      const ctx = h.sec(after, "context").blocks;
      assert.equal(ctx.length, orig.length + 1, `context must keep every block plus the divider, got ${JSON.stringify(ctx.map(b => [b.type, b.text]))}`);
      assert.equal(ctx[1].id, rule.id, "the divider must stay where it was");
      assert.equal(ctx[1].type, "core.horizontal-rule");
      assert.equal(ctx[2].id, C2.id, "the end block must stay (nothing merges across a block that stays)");
      assert.equal(ctx[2].text, "block two");
    } },
];
