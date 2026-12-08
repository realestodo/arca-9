// Defect flows of the Arca-9 section editor (A1 acceptance): G8-01..G8-08, G10-01, G10-02.
// Every flow is declared expected "red" (A1 rulings, section 1). Helpers come only from ../lib/helpers.mjs.
import assert from "node:assert/strict";
import * as h from "../lib/helpers.mjs";

const pause = (ms) => new Promise(r => setTimeout(r, ms));
const mk = async (page, spec, afterId) => {
  const after = afterId ?? (await h.blocks(page, "brand_core")).at(-1).id;
  const r = await h.cmd(page, "createBlock", { spec, placement: { afterBlockId: after } });
  assert.equal(r.ok, true, JSON.stringify(r));
  return r.result;                                                       // {blockId, textId, ...}
};
const brandBlock = async (page, id) => (await h.blocks(page, "brand_core")).find(b => b.id === id);

export default [
  { id: "G8-01", gap: "G8", title: "Code block: Shift+Tab on a line that starts with four spaces leaves two; never inserts", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const code = await mk(page, { kind: "code-block", language: "typescript", code: "    foo\nbar" });
      const text = async () => (await brandBlock(page, code.blockId)).text;
      const failures = [];
      await h.caretAt(page, code.blockId, 6);                              // inside "    fo|o"
      await page.keyboard.press("Shift+Tab");
      await pause(400);
      const t1 = await text();
      if (t1 !== "  foo\nbar") failures.push(`indented line: ${JSON.stringify(t1)}, expected ${JSON.stringify("  foo\nbar")}`);
      await h.caretAt(page, code.blockId, t1.indexOf("bar") + 1);          // inside "b|ar", a line with no leading spaces
      await page.keyboard.press("Shift+Tab");
      await pause(400);
      const t2 = await text();
      if (t2 !== t1) failures.push(`line without indentation changed: ${JSON.stringify(t1)} -> ${JSON.stringify(t2)} (Shift+Tab must never insert)`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G8-02", gap: "G8", title: "createBlock(column-group, 6 columns) yields 5 columns and no error", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      const res = await h.cmd(page, "createBlock", { spec: { kind: "column-group", columnCount: 6 }, placement: { afterBlockId: S.id } });
      assert.equal(res.ok, true, `createBlock(column-group, 6) = ${JSON.stringify(res)}`);
      const g = await brandBlock(page, res.result.blockId);
      assert.ok(g, "the column group is not in brand_core");
      assert.equal(g.type, "core.column-group");
      assert.equal(g.slots.columns.length, 5, `columns: ${g.slots.columns.length}`);
      assert.ok(g.slots.columns.every(c => c.slots.content?.length === 1), "every column must hold its paragraph");
      assert.deepEqual(await page.evaluate(() => window.__SECTIONS__.events.errors), []);
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
    } },

  { id: "G8-03", gap: "G8", title: "One Backspace deletes a ZWJ family, a flag, and n + U+0303", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const cases = [
        { name: "ZWJ family", cluster: "\u{1F468}‍\u{1F469}‍\u{1F467}" },
        { name: "flag CL", cluster: "\u{1F1E8}\u{1F1F1}" },
        { name: "n + U+0303", cluster: "ñ" },
      ];
      const failures = [];
      for (const c of cases) {
        const text = "a" + c.cluster;
        const r = await mk(page, { kind: "paragraph", text });
        await h.caretAt(page, r.blockId, text.length);
        await page.keyboard.press("Backspace");
        await pause(400);
        const now = (await brandBlock(page, r.blockId))?.text;
        if (now !== "a") failures.push(`${c.name}: after ONE Backspace the text is ${JSON.stringify(now)} [${[...(now ?? "")].map(ch => ch.codePointAt(0).toString(16)).join(" ")}], expected "a"`);
      }
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G8-04", gap: "G8", title: "beforeinput insertReplacementText over a misspelled word replaces exactly that word (data and dataTransfer forms)", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const failures = [];
      for (const flavor of ["dataTransfer", "data"]) {
        await t.reset();
        const text = "I like teh cake";
        const r = await mk(page, { kind: "paragraph", text });
        await h.caretAt(page, r.blockId, text.length);
        const out = await page.evaluate(({ id, flavor }) => {
          const el = document.querySelector(`[data-harness-replica="A"] [data-arca-rich-editor="true"][data-arca-block-id="${id}"]`);
          const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
          let node = null, at = -1;
          while ((node = walker.nextNode())) { at = node.data.indexOf("teh"); if (at >= 0) break; }
          if (at < 0) return { error: "text node with 'teh' not found" };
          const range = new StaticRange({ startContainer: node, startOffset: at, endContainer: node, endOffset: at + 3 });
          const init = { inputType: "insertReplacementText", bubbles: true, cancelable: true, composed: true };
          let dt = null;
          if (flavor === "dataTransfer") { dt = new DataTransfer(); dt.setData("text/plain", "the"); init.data = null; init.dataTransfer = dt; }
          else { init.data = "the"; }
          const ev = new InputEvent("beforeinput", init);
          Object.defineProperty(ev, "getTargetRanges", { value: () => [range] });
          if (flavor === "dataTransfer" && ev.dataTransfer !== dt) Object.defineProperty(ev, "dataTransfer", { value: dt });
          el.dispatchEvent(ev);
          return { defaultPrevented: ev.defaultPrevented };
        }, { id: r.blockId, flavor });
        if (out.error) assert.fail(out.error);
        await pause(500);
        const now = (await brandBlock(page, r.blockId)).text;
        if (now !== "I like the cake") failures.push(`${flavor} form: text is ${JSON.stringify(now)}, expected "I like the cake"`);
      }
      t.note(`real spellcheck run not automatable in ${t.browserName} (no dictionary, no native context menu); events dispatched synthetically in both forms`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G8-05", gap: "G8", title: "Numbered list, a paragraph, a new numbered list: the second list starts at 1", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const S = (await h.blocks(page, "brand_core")).at(-1);
      await h.caretAt(page, S.id, 0);
      await page.keyboard.type("1. one");
      await page.keyboard.press("Enter");
      await page.keyboard.type("two");
      await page.keyboard.press("Enter");
      await page.keyboard.press("Enter");                                    // exit the list
      await page.keyboard.type("between");
      await page.keyboard.press("Enter");
      await page.keyboard.type("1. again");
      const tr = await h.waitTree(page, tr => { const b = h.sec(tr, "brand_core").blocks.at(-1); return b.text === "again" && (b.fields.list_type ?? null) === "numbered"; }, "the second numbered list did not form");
      const bs = h.sec(tr, "brand_core").blocks;
      const first = bs.find(b => b.text === "one"), second = bs.find(b => b.text === "two"), again = bs.at(-1);
      assert.equal(bs[bs.indexOf(second) + 1].text === "between", true, "list items must be followed by the plain paragraph");
      const ord = (id) => page.locator(`[data-harness-replica="A"] div[data-arca-block-id="${id}"]`).first().getAttribute("data-arca-list-ordinal");
      assert.equal(await ord(first.id), "1");
      assert.equal(await ord(second.id), "2");
      assert.equal(await ord(again.id), "1", "the second list must restart at 1");
    } },

  { id: "G8-06", gap: "G8", title: "Enter at offset 0 of a heading: the heading keeps id, level and text; an empty paragraph appears above it", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const before = await h.blocks(page, "brand_core");
      const [B1, B2] = before;
      assert.equal(B2.type, "core.heading"); assert.equal(B2.text, "Foxtrot heading"); assert.equal(B2.fields.level, 2);
      await h.caretAt(page, B2.id, 0);
      await page.keyboard.press("Enter");
      await pause(600);
      const bs = await h.blocks(page, "brand_core");
      const failures = [];
      if (bs.length !== before.length + 1) failures.push(`brand_core has ${bs.length} blocks, expected ${before.length + 1}`);
      const hd = bs.find(b => b.id === B2.id);
      if (!hd) failures.push("the heading id disappeared");
      else {
        if (hd.type !== "core.heading" || hd.fields.level !== 2) failures.push(`heading is now ${hd.type} level ${hd.fields.level}`);
        if (hd.text !== "Foxtrot heading") failures.push(`heading text is ${JSON.stringify(hd.text)}, expected "Foxtrot heading" (the text moved to ${JSON.stringify(bs[bs.indexOf(hd) + 1]?.text)})`);
        const above = bs[bs.indexOf(hd) - 1];
        if (!above || above.id === B1.id || above.type !== "core.paragraph" || above.text !== "") failures.push(`block above the heading is ${JSON.stringify(above && [above.type, above.text])}, expected a new empty paragraph`);
      }
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G8-07", gap: "G8", title: "Backspace at offset 0 of a paragraph that follows a code block leaves the code block's text unchanged", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const code = await mk(page, { kind: "code-block", language: "typescript", code: "const a = 1;" });
      const para = await mk(page, { kind: "paragraph", text: "after code" }, code.blockId);
      await h.caretAt(page, para.blockId, 0);
      await page.keyboard.press("Backspace");
      await pause(600);
      const c = await brandBlock(page, code.blockId);
      assert.ok(c, "the code block disappeared");
      assert.equal(c.text, "const a = 1;", `code block text changed to ${JSON.stringify(c.text)}`);
      assert.equal(c.type, "core.code-block");
      await h.waitConverged(page);
      assert.deepEqual(await h.tree(page, "B"), await h.tree(page, "A"));
    } },

  { id: "G8-08", gap: "G8", title: "Pasting Google Docs HTML: two paragraphs, only the word in the real bold span is bold", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const run = (w, text) => `<span style="font-size:11pt;font-family:Arial,sans-serif;color:#000000;background-color:transparent;font-weight:${w};font-style:normal;text-decoration:none;vertical-align:baseline;white-space:pre-wrap;">${text}</span>`;
      const p = (inner) => `<p dir="ltr" style="line-height:1.38;margin-top:0pt;margin-bottom:0pt;">${inner}</p>`;
      const html = `<meta charset='utf-8'><meta charset="utf-8"><b style="font-weight:normal;" id="docs-internal-guid-0a1b2c3d-7fff-1234-5678-abcdef012345">${p(run(400, "First paragraph plain words"))}${p(run(400, "Second paragraph with a ") + run(700, "bold") + run(400, " word"))}</b><br class="Apple-interchange-newline">`; // Chrome appends this BR to what Google Docs copies (review of the paste order)
      const plain = "First paragraph plain words\nSecond paragraph with a bold word";
      const S = (await h.blocks(page, "brand_core")).at(-1);
      await h.ed(page, S.id).click();
      const r = await h.pasteData(page, h.ed(page, S.id), { "text/html": html, "text/plain": plain });
      if (!r.supported) t.skip(`ClipboardEvent.clipboardData unsupported in ${t.browserName}`);
      await h.waitTree(page, tr => h.sec(tr, "brand_core").blocks.at(-1).text !== "", "the pasted content never arrived");
      const bs = await h.blocks(page, "brand_core");
      const [p1, p2] = bs.slice(-2);
      const failures = [];
      if (bs.length !== 5) failures.push(`brand_core has ${bs.length} blocks, expected 5 (S + one extra paragraph); texts ${JSON.stringify(bs.slice(3).map(b => b.text))}`);
      if (p1.text !== "First paragraph plain words") failures.push(`first paragraph text ${JSON.stringify(p1.text)}`);
      if (h.coverage(p1, "core.bold").length) failures.push(`first paragraph has bold ${JSON.stringify(h.coverage(p1, "core.bold"))}, expected none`);
      if (p2.text !== "Second paragraph with a bold word") failures.push(`second paragraph text ${JSON.stringify(p2.text)}`);
      const i = p2.text.indexOf("bold");
      if (JSON.stringify(h.coverage(p2, "core.bold")) !== JSON.stringify([[i, i + 4]])) failures.push(`second paragraph bold ${JSON.stringify(h.coverage(p2, "core.bold"))}, expected [[${i},${i + 4}]] (only "bold")`);
      assert.equal(failures.length, 0, failures.join(" | "));
    } },

  { id: "G10-01", gap: "G10", title: "A mention atom renders through the host component ([data-host-mention] inside the editor)", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const R2 = (await h.blocks(page, "context"))[4];
      assert.equal(R2.inlines.length, 1);
      assert.equal(R2.inlines[0].kind, "core.mention");
      const inEditor = await page.locator(`[data-harness-replica="A"] [data-arca-rich-editor="true"][data-arca-block-id="${R2.id}"] [data-host-mention]`).count();
      assert.ok(inEditor >= 1, `no [data-host-mention] inside the editor of the heading (found ${inEditor})`);
      const atoms = await page.locator(`[data-harness-replica="A"] [data-arca-rich-editor="true"][data-arca-block-id="${R2.id}"] [data-arca-inline-atom="true"]`).count();
      assert.equal(atoms, 1, "the atom must stay marked data-arca-inline-atom (the editor counts atoms by that attribute, RTD:55-57)");
      const inView = await page.locator(`[data-harness-replica="B"] div[data-arca-block-id="${R2.id}"] [data-host-mention]`).count();
      assert.ok(inView >= 1, `no [data-host-mention] in replica B's view (found ${inView})`);
    } },

  { id: "G10-02", gap: "G10", title: "mailto: and tel: links render as anchors; a javascript: link never does", expected: "green", modes: ["local"],
    async run(t) {
      const { page } = t;
      const P4 = (await h.blocks(page, "product"))[3];
      assert.equal(P4.text, "Write us, call us, click js, read docs.");
      const failures = [];
      for (const replica of ["A", "B"]) {
        const anchors = await page.evaluate(([id, r]) => [...document.querySelectorAll(`[data-harness-replica="${r}"] div[data-arca-block-id="${id}"] a`)].map(a => ({ href: a.getAttribute("href"), text: a.textContent })), [P4.id, replica]);
        const by = (href) => anchors.find(a => a.href === href);
        if (!by("mailto:ana@example.com")) failures.push(`${replica}: no anchor for mailto:`);
        else if (by("mailto:ana@example.com").text !== "Write us") failures.push(`${replica}: mailto anchor text ${JSON.stringify(by("mailto:ana@example.com").text)}`);
        if (!by("tel:+56912345678")) failures.push(`${replica}: no anchor for tel:`);
        if (!by("https://example.com/docs")) failures.push(`${replica}: control failed, the https link is not an anchor`);
        if (anchors.some(a => /^javascript:/i.test(a.href ?? "") || a.text === "click js")) failures.push(`${replica}: a javascript: link rendered as an anchor`);
      }
      assert.equal(failures.length, 0, failures.join(" | "));
    } },
];
