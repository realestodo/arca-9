import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { createWebDemoServer } from "./server.mjs";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const MOD = process.platform === "darwin" ? "Meta" : "Control";

async function startServer() {
  const server = createWebDemoServer({ host: "127.0.0.1", port: 0 });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const address = server.address();
  const baseUrl = `http://127.0.0.1:${address.port}`;
  return {
    baseUrl,
    async close() {
      await new Promise((resolve, reject) => {
        server.close((err) => (err ? reject(err) : resolve()));
      });
    },
  };
}

async function assertConverged(page, label) {
  await page.waitForFunction(
    () => window.__ARCA_DEMO__ && window.__ARCA_DEMO__.isConverged() === true,
    null,
    { timeout: 5000 },
  );
  const hashes = await page.evaluate(() => window.__ARCA_DEMO__.getStateHashes());
  assert.equal(
    hashes.replicaA,
    hashes.replicaB,
    `State hash mismatch after ${label}: A=${hashes.replicaA} vs B=${hashes.replicaB}`,
  );
  return hashes.replicaA;
}

async function selectRangeInEditor(page, selector, startUtf16, endUtf16) {
  await page.evaluate(
    ({ sel, start, end }) => {
      const el = document.querySelector(sel);
      if (!el) throw new Error(`Editor not found: ${sel}`);
      el.focus();
      const findPoint = (root, target) => {
        let offset = 0;
        let lastText = null;
        const walk = (node) => {
          if (node.nodeType === Node.TEXT_NODE) {
            const len = node.data.length;
            lastText = node;
            if (target <= offset + len) {
              return { node, offset: Math.max(0, target - offset) };
            }
            offset += len;
            return null;
          }
          if (node.nodeType === Node.ELEMENT_NODE) {
            const element = node;
            if (element.hasAttribute("data-arca-inline-atom")) {
              const parent = element.parentNode;
              const idx = Array.prototype.indexOf.call(parent.childNodes, element);
              if (target === offset) return { node: parent, offset: idx };
              if (target === offset + 1) return { node: parent, offset: idx + 1 };
              offset += 1;
              return null;
            }
            if (element.tagName === "BR") {
              if (
                element.hasAttribute("data-arca-empty-sentinel") ||
                element.hasAttribute("data-arca-trailing-break")
              ) {
                return null;
              }
              offset += 1;
              return null;
            }
            for (const child of element.childNodes) {
              const found = walk(child);
              if (found) return found;
            }
          }
          return null;
        };
        const found = walk(root);
        if (found) return found;
        if (lastText) return { node: lastText, offset: lastText.data.length };
        return { node: root, offset: 0 };
      };
      const p1 = findPoint(el, start);
      const p2 = findPoint(el, end);
      const range = document.createRange();
      range.setStart(p1.node, p1.offset);
      range.setEnd(p2.node, p2.offset);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
    },
    { sel: selector, start: startUtf16, end: endUtf16 },
  );
}

async function run() {
  const srv = await startServer();
  const browser = await chromium.launch({ headless: true });
  const pageErrors = [];
  const consoleErrors = [];

  try {
    const context = await browser.newContext({
      viewport: { width: 1440, height: 960 },
    });
    const page = await context.newPage();
    page.on("pageerror", (err) => pageErrors.push(err.message));
    page.on("console", (msg) => {
      if (msg.type() === "error") consoleErrors.push(msg.text());
    });

    await page.goto(srv.baseUrl, { waitUntil: "networkidle" });
    await page.waitForSelector('[data-studio-ready="true"]', { timeout: 15000 });
    await page.waitForFunction(() => Boolean(window.__ARCA_DEMO__), null, {
      timeout: 15000,
    });

    // Flow 1: Zero <textarea> inside [data-arca-document-view]; live typing in Replica A converges to Replica B
    console.log("Flow 1: Zero <textarea> + live typing convergence...");
    const textareaCount = await page.locator("[data-arca-document-view] textarea").count();
    assert.equal(textareaCount, 0, "Zero <textarea> allowed inside [data-arca-document-view]");

    const seededIds = await page.evaluate(() => window.__ARCA_DEMO__.getSeededIds());
    const introSelectorA = `[data-studio-pane="replica-a"] [data-arca-text-id="${seededIds.editableParagraphTextId}"]`;
    const introSelectorB = `[data-studio-pane="replica-b"] [data-arca-text-id="${seededIds.editableParagraphTextId}"]`;

    await page.locator(introSelectorA).waitFor({ state: "visible" });
    const introLen = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid).length,
      seededIds.editableParagraphTextId,
    );
    await selectRangeInEditor(page, introSelectorA, introLen, introLen);
    await page.keyboard.type(" [E2E-TYPED]");
    await page.waitForFunction(
      ({ sel }) => document.querySelector(sel)?.textContent?.includes("[E2E-TYPED]"),
      { sel: introSelectorB },
    );
    await assertConverged(page, "Flow 1 live typing");

    // Flow 2: Mark shortcuts (Mod+B/I/U/E/Shift+S) + collapsed pending marks + floating toolbar + convergence
    console.log("Flow 2: Mark shortcuts + pending marks + floating toolbar...");
    const afterTypingText = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid),
      seededIds.editableParagraphTextId,
    );
    const wordStart = afterTypingText.indexOf("convergence");
    assert.ok(wordStart >= 0);
    await selectRangeInEditor(page, introSelectorA, wordStart, wordStart + 11);

    // Floating toolbar appears and reflects activeMarks
    await page.locator('[data-arca-floating-toolbar="true"]').waitFor({ state: "visible" });
    await page.keyboard.press(`${MOD}+b`);
    await page.keyboard.press(`${MOD}+i`);
    await page.keyboard.press(`${MOD}+u`);
    await page.keyboard.press(`${MOD}+e`);
    await page.keyboard.press(`${MOD}+Shift+s`);

    // Verify toolbar buttons reflect active marks & Replica B renders them
    const boldPressed = await page
      .locator('[data-arca-toolbar-mark="core.bold"]')
      .getAttribute("aria-pressed");
    assert.equal(boldPressed, "true", "Toolbar Bold button must reflect active bold mark");
    assert.ok(
      (await page.locator(`${introSelectorB} strong`).count()) > 0,
      "Replica B must render <strong>",
    );
    assert.ok(
      (await page.locator(`${introSelectorB} em`).count()) > 0,
      "Replica B must render <em>",
    );
    assert.ok(
      (await page.locator(`${introSelectorB} u`).count()) > 0,
      "Replica B must render <u>",
    );
    assert.ok(
      (await page.locator(`${introSelectorB} code`).count()) > 0,
      "Replica B must render <code>",
    );
    assert.ok(
      (await page.locator(`${introSelectorB} s`).count()) > 0,
      "Replica B must render <s>",
    );

    // Toggle bold off via floating toolbar click
    await page.locator('[data-arca-toolbar-mark="core.bold"]').click();
    assert.equal(
      await page.locator('[data-arca-toolbar-mark="core.bold"]').getAttribute("aria-pressed"),
      "false",
    );

    // Collapsed pending marks: collapse at end, press Mod+B, type " PENDING"
    const curLen2 = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid).length,
      seededIds.editableParagraphTextId,
    );
    await selectRangeInEditor(page, introSelectorA, curLen2, curLen2);
    await page.keyboard.press(`${MOD}+b`);
    await page.keyboard.type(" PENDING");
    await page.waitForFunction(
      ({ sel }) => {
        const strongs = Array.from(document.querySelectorAll(`${sel} strong`));
        return strongs.some((el) => el.textContent?.includes("PENDING"));
      },
      { sel: introSelectorB },
    );
    await assertConverged(page, "Flow 2 marks");

    // Flow 3: IME composition (Spanish accents + CJK) preserving marks & convergence
    console.log("Flow 3: IME composition (Spanish + CJK)...");
    const curLen3 = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid).length,
      seededIds.editableParagraphTextId,
    );
    await selectRangeInEditor(page, introSelectorA, curLen3, curLen3);
    await page.evaluate((sel) => {
      const el = document.querySelector(sel);
      el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
      el.dispatchEvent(new CompositionEvent("compositionupdate", { bubbles: true, data: "áñ" }));
      el.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: " acción 日本語" }));
    }, introSelectorA);
    await page.waitForFunction(
      ({ sel }) => document.querySelector(sel)?.textContent?.includes("acción 日本語"),
      { sel: introSelectorB },
    );
    await assertConverged(page, "Flow 3 IME");

    // Flow 4: Inline @ mention insertion + atomic Backspace deletion without corrupting adjacent text
    console.log("Flow 4: @ mention insertion + atomic Backspace...");
    const lenBeforeMention = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid).length,
      seededIds.editableParagraphTextId,
    );
    await selectRangeInEditor(page, introSelectorA, lenBeforeMention, lenBeforeMention);
    await page.keyboard.type(" @ad");
    await page.locator('[data-arca-mention-menu="true"]').waitFor({ state: "visible" });
    await page.locator('[data-arca-mention-item="user:ada"]').click();
    await page.waitForFunction(
      ({ sel }) => document.querySelectorAll(`${sel} [data-arca-inline="core.mention"]`).length >= 1,
      { sel: introSelectorB },
    );
    await page.keyboard.type(" tail");
    await assertConverged(page, "Flow 4 mention insert");

    // Place caret right after the mention atom (before " tail") and press Backspace once
    const mentionIdx = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid).lastIndexOf("\uFFFC"),
      seededIds.editableParagraphTextId,
    );
    assert.ok(mentionIdx >= 0);
    await selectRangeInEditor(page, introSelectorA, mentionIdx + 1, mentionIdx + 1);
    await page.keyboard.press("Backspace");
    const afterBackspaceText = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid),
      seededIds.editableParagraphTextId,
    );
    assert.equal(afterBackspaceText.includes("\uFFFC"), false, "Single Backspace must delete inline atom");
    assert.ok(afterBackspaceText.endsWith(" tail"), "Adjacent text after atom must remain intact");
    await assertConverged(page, "Flow 4 mention atomic backspace");

    // Flow 5: Enter mid-block split preserving tail marks & inline atoms + single Undo; Backspace merge + single Undo
    console.log("Flow 5: Mid-block split + single Undo; Backspace merge + single Undo...");
    const splitTest = await page.evaluate(async () => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      const created = await ds.createBlock({ kind: "paragraph", text: "Head Tail" });
      await ds.insertTextInline(created.textId, 9, "core.mention", {
        kind: "map",
        value: [
          [{ kind: "text", value: "ref" }, { kind: "text", value: "user:alan" }],
          [{ kind: "text", value: "label" }, { kind: "text", value: "Alan" }],
        ],
      });
      await ds.setTextMark(created.textId, 5, 9, "core.bold", { kind: "bool", value: true });
      await ds.closeUndoGroup();
      return created;
    });
    const splitSelA = `[data-studio-pane="replica-a"] [data-arca-text-id="${splitTest.textId}"]`;
    await page.locator(splitSelA).waitFor({ state: "visible" });
    const countBeforeSplit = await page.evaluate(() => window.__ARCA_DEMO__.getBlockCount());
    await selectRangeInEditor(page, splitSelA, 5, 5);
    await page.keyboard.press("Enter");
    await page.waitForFunction(
      (expected) => window.__ARCA_DEMO__.getBlockCount() === expected,
      countBeforeSplit + 1,
    );
    const splitState = await page.evaluate((firstBlockId) => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      const roots = ds.getRootChildren();
      const idx = roots.indexOf(firstBlockId);
      const secondId = roots[idx + 1];
      const firstBlock = ds.getBlock(firstBlockId);
      const secondBlock = ds.getBlock(secondId);
      const firstText = ds.getText(firstBlock.fields.get("text").textIdHex);
      const secondText = ds.getText(secondBlock.fields.get("text").textIdHex);
      return {
        secondId,
        secondTextId: secondBlock.fields.get("text").textIdHex,
        firstVisible: firstText.visibleText,
        secondVisible: secondText.visibleText,
        secondHasBold: secondText.marks.some((m) => m.key === "core.bold" && m.start === 0 && m.end === 4),
        secondHasMention: secondText.inlines.some((i) => i.kind === "core.mention" && i.index === 4),
      };
    }, splitTest.blockId);
    assert.equal(splitState.firstVisible, "Head ");
    assert.equal(splitState.secondVisible, "Tail\uFFFC");
    assert.equal(splitState.secondHasBold, true, "Tail bold mark must be preserved after Enter split");
    assert.equal(splitState.secondHasMention, true, "Tail mention atom must be preserved after Enter split");
    await assertConverged(page, "Flow 5 split");

    // Single Undo reverts split completely!
    await page.keyboard.press(`${MOD}+z`);
    await page.waitForFunction(
      (expected) => window.__ARCA_DEMO__.getBlockCount() === expected,
      countBeforeSplit,
    );
    const afterSplitUndo = await page.evaluate(
      (tid) => window.__ARCA_DEMO__.getBlockText(tid),
      splitTest.textId,
    );
    assert.equal(afterSplitUndo, "Head Tail\uFFFC", "Single Undo must revert Enter split completely");

    // Redo split, then Backspace at offset 0 of second block merges back; single Undo reverts merge!
    await page.keyboard.press(`${MOD}+Shift+z`);
    await page.waitForFunction(
      (expected) => window.__ARCA_DEMO__.getBlockCount() === expected,
      countBeforeSplit + 1,
    );
    const secondAfterRedo = await page.evaluate((firstBlockId) => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      const roots = ds.getRootChildren();
      const secondId = roots[roots.indexOf(firstBlockId) + 1];
      return ds.getBlock(secondId).fields.get("text").textIdHex;
    }, splitTest.blockId);
    const secondSelA = `[data-studio-pane="replica-a"] [data-arca-text-id="${secondAfterRedo}"]`;
    await selectRangeInEditor(page, secondSelA, 0, 0);
    await page.keyboard.press("Backspace");
    await page.waitForFunction(
      (expected) => window.__ARCA_DEMO__.getBlockCount() === expected,
      countBeforeSplit,
    );
    assert.equal(
      await page.evaluate((tid) => window.__ARCA_DEMO__.getBlockText(tid), splitTest.textId),
      "Head Tail\uFFFC",
      "Backspace at offset 0 must merge tail + marks + mention back",
    );
    await page.keyboard.press(`${MOD}+z`);
    await page.waitForFunction(
      (expected) => window.__ARCA_DEMO__.getBlockCount() === expected,
      countBeforeSplit + 1,
    );
    await assertConverged(page, "Flow 5 merge undo");

    // Flow 6: Markdown shortcuts (- , 1. , [] , # ) + Enter continuation + Tab/Shift+Tab + empty Enter exit + task toggle
    console.log("Flow 6: Markdown shortcuts + list continuation + Tab/Shift+Tab + task toggle...");
    const mdBlock = await page.evaluate(async () => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      return ds.createBlock({ kind: "paragraph", text: "" });
    });
    const mdSelA = `[data-studio-pane="replica-a"] [data-arca-text-id="${mdBlock.textId}"]`;
    await selectRangeInEditor(page, mdSelA, 0, 0);
    await page.keyboard.type("- Bullet one");
    const listKind1 = await page.evaluate(
      (bid) => window.__ARCA_DEMO__.getDataSourceA().getListOrdinal(bid)?.kind,
      mdBlock.blockId,
    );
    assert.equal(listKind1, "bulleted", "'- ' must autoformat to bulleted list");

    // Enter continues bulleted list; Tab indents; Shift+Tab outdents; Enter on empty exits list
    await page.keyboard.press("Enter");
    await page.keyboard.type("Bullet two");
    await page.keyboard.press("Tab");
    const secondBulletInfo = await page.evaluate((firstId) => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      const roots = ds.getRootChildren();
      const id = roots[roots.indexOf(firstId) + 1];
      return { id, ord: ds.getListOrdinal(id) };
    }, mdBlock.blockId);
    assert.equal(secondBulletInfo.ord?.kind, "bulleted");
    assert.equal(secondBulletInfo.ord?.indent, 1, "Tab must indent list item to 1");
    await page.keyboard.press("Shift+Tab");
    const outdentedIndent = await page.evaluate(
      (id) => window.__ARCA_DEMO__.getDataSourceA().getListOrdinal(id)?.indent,
      secondBulletInfo.id,
    );
    assert.equal(outdentedIndent, 0, "Shift+Tab must outdent list item back to 0");

    // Press Enter twice -> creates empty list item, second Enter exits list
    await page.keyboard.press("Enter");
    await page.keyboard.press("Enter");
    const exitedBlockKind = await page.evaluate((prevId) => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      const roots = ds.getRootChildren();
      const id = roots[roots.indexOf(prevId) + 1];
      return ds.getListOrdinal(id);
    }, secondBulletInfo.id);
    assert.equal(exitedBlockKind, null, "Enter on empty list item must exit list");

    // Task shortcut "[] " + checkbox toggle, "# " heading, "1. " numbered
    await page.keyboard.type("[] Check me");
    const taskBlockId = await page.evaluate((prevId) => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      const roots = ds.getRootChildren();
      return roots[roots.indexOf(prevId) + 1];
    }, secondBulletInfo.id);
    assert.equal(
      await page.evaluate(
        (id) => window.__ARCA_DEMO__.getDataSourceA().getListOrdinal(id)?.kind,
        taskBlockId,
      ),
      "task",
    );
    await page
      .locator(`[data-studio-pane="replica-a"] [data-arca-block-id="${taskBlockId}"] [data-arca-task-checkbox="true"]`)
      .click();
    assert.equal(
      await page.evaluate(
        (id) => window.__ARCA_DEMO__.getDataSourceA().getListOrdinal(id)?.checked,
        taskBlockId,
      ),
      true,
    );

    const hMdBlock = await page.evaluate(async () =>
      window.__ARCA_DEMO__.getDataSourceA().createBlock({ kind: "paragraph", text: "" }),
    );
    await selectRangeInEditor(
      page,
      `[data-studio-pane="replica-a"] [data-arca-text-id="${hMdBlock.textId}"]`,
      0,
      0,
    );
    await page.keyboard.type("# Heading via MD");
    await page.waitForFunction(
      () =>
        Array.from(
          document.querySelectorAll('[data-studio-pane="replica-b"] h1'),
        ).some((h) => h.textContent?.includes("Heading via MD")),
    );
    await assertConverged(page, "Flow 6 markdown & lists");

    // Flow 7: / slash menu creating Callout, Toggle, Code Block, Columns, Table, Divider + editing & table/column/move/delete
    console.log("Flow 7: / slash menu + container/table/column editing...");
    const runSlash = async (itemKind) => {
      const blank = await page.evaluate(async (kind) => {
        try {
          return await window.__ARCA_DEMO__.getDataSourceA().createBlock({ kind: "paragraph", text: "" });
        } catch (err) {
          throw new Error(
            `createBlock before slash(${kind}) failed: ${JSON.stringify(err, (_, v) => (typeof v === "bigint" ? String(v) : v))}`,
          );
        }
      }, itemKind);
      const sel = `[data-studio-pane="replica-a"] [data-arca-text-id="${blank.textId}"]`;
      await page.locator(sel).waitFor({ state: "visible" });
      await selectRangeInEditor(page, sel, 0, 0);
      await page.keyboard.type("/");
      await page.locator('[data-arca-slash-menu="true"]').waitFor({ state: "visible" });
      await page.locator(`[data-arca-slash-item="${itemKind}"]`).click();
    };

    await runSlash("callout");
    await page.keyboard.type("Inside slash callout");

    await runSlash("details");
    await page.keyboard.type("Slash toggle summary");

    await runSlash("code-block");
    await page.keyboard.type("const x = 1;");

    await runSlash("column-group");
    await page.keyboard.type("Column A text");

    await runSlash("table");
    await page.keyboard.type("Cell R0C0");
    // Use table action controls to add & remove row/column
    await page.locator('[data-arca-action="table-add-row"]').click();
    await page.locator('[data-arca-action="table-add-col"]').click();
    await page.locator('[data-arca-action="table-delete-col"]').click();
    await page.locator('[data-arca-action="table-delete-row"]').click();

    await runSlash("horizontal-rule");

    // Move & delete via block action bar
    const movBlock = await page.evaluate(async () =>
      window.__ARCA_DEMO__.getDataSourceA().createBlock({ kind: "paragraph", text: "Movable block" }),
    );
    await selectRangeInEditor(
      page,
      `[data-studio-pane="replica-a"] [data-arca-text-id="${movBlock.textId}"]`,
      0,
      0,
    );
    await page.locator('[data-arca-action="move-up"]').click();
    await page.locator('[data-arca-action="delete-block"]').click();
    await assertConverged(page, "Flow 7 slash & block ops");

    // Flow 8: Rich HTML paste (<strong> + <em> + <a href>), URL-over-selection auto-link, and file paste invoking onPasteFiles
    console.log("Flow 8: Rich HTML paste, URL auto-link paste, file paste...");
    const pasteBlock = await page.evaluate(async () =>
      window.__ARCA_DEMO__.getDataSourceA().createBlock({ kind: "paragraph", text: "LinkMe " }),
    );
    const pasteSelA = `[data-studio-pane="replica-a"] [data-arca-text-id="${pasteBlock.textId}"]`;
    const pasteSelB = `[data-studio-pane="replica-b"] [data-arca-text-id="${pasteBlock.textId}"]`;

    // URL over "LinkMe"
    await selectRangeInEditor(page, pasteSelA, 0, 6);
    await page.evaluate((sel) => {
      const el = document.querySelector(sel);
      const dt = new DataTransfer();
      dt.setData("text/plain", "https://arca9.dev/spec");
      el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    }, pasteSelA);
    await page.waitForFunction(
      (sel) =>
        document
          .querySelector(`${sel} a`)
          ?.getAttribute("href") === "https://arca9.dev/spec",
      pasteSelB,
    );

    // Rich HTML paste at end
    await selectRangeInEditor(page, pasteSelA, 7, 7);
    await page.evaluate((sel) => {
      const el = document.querySelector(sel);
      const dt = new DataTransfer();
      dt.setData(
        "text/html",
        '<strong>BoldPaste</strong> <em>ItalicPaste</em> <a href="https://example.com">ExLink</a>',
      );
      dt.setData("text/plain", "BoldPaste ItalicPaste ExLink");
      el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    }, pasteSelA);
    await page.waitForFunction(
      (sel) => {
        const node = document.querySelector(sel);
        return (
          node?.querySelector("strong")?.textContent?.includes("BoldPaste") &&
          node?.querySelector("em")?.textContent?.includes("ItalicPaste") &&
          Array.from(node?.querySelectorAll("a") ?? []).some(
            (a) =>
              a.getAttribute("href") === "https://example.com/" ||
              a.getAttribute("href") === "https://example.com",
          )
        );
      },
      pasteSelB,
    );

    // File paste invokes onPasteFiles
    await page.evaluate((sel) => {
      const el = document.querySelector(sel);
      const dt = new DataTransfer();
      dt.items.add(new File(["hello-bytes"], "diagram.png", { type: "image/png" }));
      el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    }, pasteSelA);
    const lastFiles = await page.evaluate(() => window.__arcaLastPastedFiles);
    assert.ok(Array.isArray(lastFiles) && lastFiles.length === 1);
    assert.equal(lastFiles[0].name, "diagram.png");
    await assertConverged(page, "Flow 8 paste");

    // Flow 9: onBeforeBlockDelete preventing deletion of a locked block
    console.log("Flow 9: onBeforeBlockDelete locked block protection...");
    const lockedBlock = await page.evaluate(async () => {
      const ds = window.__ARCA_DEMO__.getDataSourceA();
      const created = await ds.createBlock({ kind: "paragraph", text: "Locked text" });
      window.__ARCA_DEMO__.toggleLockBlock(created.blockId);
      return created;
    });
    const lockedSelA = `[data-studio-pane="replica-a"] [data-arca-text-id="${lockedBlock.textId}"]`;
    await selectRangeInEditor(page, lockedSelA, 0, 0);
    await page.keyboard.press("Backspace");
    await page.locator('[data-arca-action="delete-block"]').click();
    const stillExists = await page.evaluate(
      (bid) => window.__ARCA_DEMO__.getDataSourceA().getBlock(bid) !== null,
      lockedBlock.blockId,
    );
    assert.equal(stillExists, true, "Locked block MUST NOT be deleted by Backspace or Delete action");

    // Flow 10: Final bit-for-bit stateHash equality between Replica A and Replica B + zero console/page errors
    console.log("Flow 10: Final bit-for-bit convergence & error-free check...");
    const finalHash = await assertConverged(page, "Flow 10 final");
    assert.equal(pageErrors.length, 0, `Page errors: ${pageErrors.join("; ")}`);
    assert.equal(consoleErrors.length, 0, `Console errors: ${consoleErrors.join("; ")}`);
    console.log(`ALL 10 PLAYWRIGHT E2E FLOWS PASSED! Final converged stateHash: ${finalHash}`);
  } catch (err) {
    if (pageErrors.length > 0) console.error("Captured pageErrors:", pageErrors);
    if (consoleErrors.length > 0) console.error("Captured consoleErrors:", consoleErrors);
    throw err;
  } finally {
    await browser.close();
    await srv.close();
  }
}

run().catch((error) => {
  console.error("Playwright E2E failed:", error);
  process.exit(1);
});
