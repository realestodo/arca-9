// G9 large-document canary. ONE resource-safe run: see the preflight manifest in
// briefs/04-12-2026-section-acceptance-and-editor-gaps.md. One Chromium process, pages in sequence, one measurement per size.
// Usage: NODE_PATH=<dir with playwright> node apps/Arca9SectionHarness/perf/canary.mjs [--browser=chromium] [--sizes=100,500,1000]
import { createRequire } from "node:module";
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { startHarnessServer } from "../server.mjs";
import * as h from "../lib/helpers.mjs";

const require = createRequire(import.meta.url);
const pw = require("playwright");
const HERE = path.dirname(fileURLToPath(import.meta.url));
const arg = (name, fallback) => (process.argv.find((a) => a.startsWith(`--${name}=`)) ?? `--${name}=${fallback}`).split("=")[1];
const browserName = arg("browser", "chromium");
const sizes = arg("sizes", "100,500,1000").split(",").map((n) => Number.parseInt(n, 10));
const BUDGET = Object.freeze({ editableMsAt1000: 3000, keyP95MsAt500: 16, keyP95MsAt1000: 32, selectionStepMs: 50 });
const WALL_LIMIT_MS = 5 * 60 * 1000;
const started = Date.now();
const outDir = path.join(HERE, "..", "out", `perf-${new Date().toISOString().replace(/[:.]/g, "-")}-${browserName}`);
mkdirSync(outDir, { recursive: true });
const pct = (values, p) => { const sorted = [...values].sort((a, b) => a - b); return sorted.length === 0 ? null : sorted[Math.min(sorted.length - 1, Math.ceil((p / 100) * sorted.length) - 1)]; };
const round = (n) => (n === null || n === undefined ? null : Math.round(n * 10) / 10);

const server = await startHarnessServer({});
const base = server.baseUrl ?? server.url ?? `http://127.0.0.1:${server.port}`;
const browser = await pw[browserName].launch();
const results = [];
const save = () => writeFileSync(path.join(outDir, "results.json"), JSON.stringify({ browser: browserName, budget: BUDGET, results }, null, 1));

async function measure(size, { record }) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 1000 }, locale: "es-CL" });
  await context.addInitScript(h.domInit);
  const page = await context.newPage();
  const row = { size, status: "ok" };
  try {
    const t0 = Date.now();
    await page.goto(`${base}/?mode=local&single=1&perfBlocks=${size}`);
    await page.waitForFunction(() => window.__SECTIONS__ && window.__SECTIONS__.ready, null, { timeout: 60000 });
    await Promise.race([
      page.evaluate(() => window.__SECTIONS__.ready),
      new Promise((_, reject) => setTimeout(() => reject(new Error("not editable within 60 s")), 60000)),
    ]);
    row.wallToReadyMs = Date.now() - t0;
    Object.assign(row, await page.evaluate(() => {
      const mark = (name) => performance.getEntriesByName(name)[0]?.startTime ?? null;
      const seeded = mark("harness:seeded"), renderStart = mark("harness:render-start"), mounted = mark("harness:mounted");
      return {
        seedMs: seeded, // engine work to create the blocks (not part of the budget: a real document arrives by sync)
        editableMs: mounted !== null && renderStart !== null ? mounted - renderStart : null, // first render until the document is mounted
        domNodes: document.querySelectorAll("*").length,
        editors: document.querySelectorAll('[data-arca-rich-editor][contenteditable="true"]').length,
        heapMB: performance.memory ? Math.round(performance.memory.usedJSHeapSize / 1048576) : null,
      };
    }));
    // keystrokes in the LAST block of the first section
    const blocks = await h.blocks(page, "context");
    const last = blocks.at(-1);
    await h.caretAt(page, last.id, last.text.length);
    await page.evaluate((blockId) => {
      const host = document.querySelector(`[data-harness-replica="A"] [data-arca-rich-editor][data-arca-block-id="${blockId}"]`);
      window.__perf = { keys: [], t0: null };
      window.addEventListener("keydown", () => { window.__perf.t0 = performance.now(); }, true);
      new MutationObserver(() => { if (window.__perf.t0 !== null) { window.__perf.keys.push(performance.now() - window.__perf.t0); window.__perf.t0 = null; } }).observe(host.parentElement ?? host, { subtree: true, childList: true, characterData: true });
    }, last.id);
    for (const ch of "abcdefghijklmnopqrst") { await page.keyboard.type(ch); await page.waitForTimeout(40); }
    const keys = await page.evaluate(() => window.__perf.keys);
    row.keystrokes = keys.length;
    row.keyMedianMs = round(pct(keys, 50)); row.keyP95Ms = round(pct(keys, 95)); row.keyMaxMs = round(Math.max(...keys));
    // document selection: Shift+ArrowDown across 10 blocks, busy time per step (keydown until the event loop is free again)
    const mid = blocks[Math.max(0, blocks.length - 14)];
    await h.caretAt(page, mid.id, 3);
    await page.evaluate(() => {
      window.__perfSel = [];
      window.addEventListener("keydown", (e) => { if (e.key !== "ArrowDown") return; const t = performance.now(); setTimeout(() => window.__perfSel.push(performance.now() - t), 0); }, true);
    });
    await page.keyboard.down("Shift");
    for (let i = 0; i < 10; i += 1) { await page.keyboard.press("ArrowDown"); await page.waitForTimeout(40); }
    await page.keyboard.up("Shift");
    const steps = await page.evaluate(() => window.__perfSel);
    row.selectionSteps = steps.length; row.selectionMedianMs = round(pct(steps, 50)); row.selectionMaxMs = round(Math.max(...steps));
    row.selectionActive = await page.evaluate(() => !!document.querySelector('[data-arca-range-selecting="true"]'));
    row.pageErrors = await page.evaluate(() => window.__SECTIONS__.events.errors.length);
    for (const k of ["seedMs", "editableMs"]) row[k] = round(row[k]);
  } catch (error) {
    row.status = "aborted"; row.error = String(error?.message ?? error).slice(0, 300);
  } finally {
    await context.close().catch(() => {});
  }
  if (record) { results.push(row); save(); }
  return row;
}

let aborted = false;
await measure(100, { record: false }); // warm-up, discarded
for (const size of sizes) {
  if (aborted || Date.now() - started > WALL_LIMIT_MS) { results.push({ size, status: "skipped", error: aborted ? "an earlier size aborted" : "wall time limit" }); save(); continue; }
  const row = await measure(size, { record: true });
  console.log(JSON.stringify(row));
  if (row.status !== "ok") aborted = true;
}
await browser.close();
await server.close?.();
const at = (n) => results.find((r) => r.size === n && r.status === "ok");
const verdict = {
  editableAt1000: at(1000) ? at(1000).editableMs <= BUDGET.editableMsAt1000 : null,
  keyP95At500: at(500) ? at(500).keyP95Ms <= BUDGET.keyP95MsAt500 : null,
  keyP95At1000: at(1000) ? at(1000).keyP95Ms <= BUDGET.keyP95MsAt1000 : null,
  selectionStep: results.filter((r) => r.status === "ok").every((r) => r.selectionMaxMs <= BUDGET.selectionStepMs),
};
writeFileSync(path.join(outDir, "results.json"), JSON.stringify({ browser: browserName, budget: BUDGET, verdict, wallMs: Date.now() - started, results }, null, 1));
writeFileSync(path.join(outDir, "summary.md"), [`# G9 canary (${browserName})`, "", "| blocks | editable ms | key median | key p95 | key max | selection median | selection max | DOM nodes | heap MB |", "|---|---|---|---|---|---|---|---|---|", ...results.map((r) => `| ${r.size} | ${r.editableMs ?? r.status} | ${r.keyMedianMs ?? ""} | ${r.keyP95Ms ?? ""} | ${r.keyMaxMs ?? ""} | ${r.selectionMedianMs ?? ""} | ${r.selectionMaxMs ?? ""} | ${r.domNodes ?? ""} | ${r.heapMB ?? ""} |`), "", `Verdict against the budget: ${JSON.stringify(verdict)}`, ""].join("\n"));
console.log("VERDICT", JSON.stringify(verdict), "out:", outDir);
process.exit(0);
