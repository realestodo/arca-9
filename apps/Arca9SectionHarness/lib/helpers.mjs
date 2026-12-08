// apps/Arca9SectionHarness/lib/helpers.mjs
import assert from "node:assert/strict";
import { SEED, SECTION_TYPE_ID, SLASH_ITEMS, MENTION_PEOPLE, seedVisibleText } from "../seed.mjs";

export { SEED, SECTION_TYPE_ID, SLASH_ITEMS, MENTION_PEOPLE, seedVisibleText };

// ============================================================================= page side
// Installed with `context.addInitScript(domInit)` [PW]. Must stay self-contained (it is serialised with toString()).
export function domInit() {
  const isAtom = (n) => n.nodeType === 1 && n.hasAttribute("data-arca-inline-atom");
  const isZeroBr = (n) => n.nodeType === 1 && n.tagName === "BR" && (n.hasAttribute("data-arca-empty-sentinel") || n.hasAttribute("data-arca-trailing-break"));
  // UTF-16 length of a node as the editor counts it (rich_text_dom.ts:76-92).
  const measure = (node) => {
    if (node.nodeType === 3) return node.data.length;
    if (node.nodeType !== 1) return 0;
    if (isAtom(node)) return 1;
    if (node.tagName === "BR") return isZeroBr(node) ? 0 : 1;
    let total = 0;
    for (const child of node.childNodes) total += measure(child);
    return total;
  };
  // DOM boundary point -> UTF-16 offset inside the editor root (same rules as rich_text_dom.ts:142-211).
  function domPointToUtf16(root, targetNode, targetOffset) {
    let offset = 0;
    let found = null;
    const walk = (node) => {
      if (node === targetNode) {
        if (node.nodeType === 3) { found = offset + Math.max(0, Math.min(targetOffset, node.data.length)); return true; }
        if (node.nodeType === 1) {
          if (isAtom(node)) { found = targetOffset <= 0 ? offset : offset + 1; return true; }
          const limit = Math.max(0, Math.min(targetOffset, node.childNodes.length));
          for (let i = 0; i < limit; i += 1) offset += measure(node.childNodes[i]);
          found = offset;
          return true;
        }
        found = offset;
        return true;
      }
      if (node.nodeType === 3) { offset += node.data.length; return false; }
      if (node.nodeType === 1) {
        if (isAtom(node)) {
          if (node.contains(targetNode)) { found = targetOffset <= 0 ? offset : offset + 1; return true; }
          offset += 1;
          return false;
        }
        if (node.tagName === "BR") { offset += isZeroBr(node) ? 0 : 1; return false; }
        for (const child of node.childNodes) if (walk(child)) return true;
      }
      return false;
    };
    walk(root);
    return found;
  }
  // UTF-16 offset -> DOM boundary point (the demo's findPoint, editor.playwright.mjs:49-93).
  function utf16ToDomPoint(root, target) {
    let offset = 0;
    let lastText = null;
    const walk = (node) => {
      if (node.nodeType === 3) {
        const len = node.data.length;
        lastText = node;
        if (target <= offset + len) return { node, offset: Math.max(0, target - offset) };
        offset += len;
        return null;
      }
      if (node.nodeType === 1) {
        if (isAtom(node)) {
          const parent = node.parentNode;
          const index = Array.prototype.indexOf.call(parent.childNodes, node);
          if (target === offset) return { node: parent, offset: index };
          if (target === offset + 1) return { node: parent, offset: index + 1 };
          offset += 1;
          return null;
        }
        if (node.tagName === "BR") {
          if (isZeroBr(node)) return null;
          offset += 1;
          return null;
        }
        for (const child of node.childNodes) {
          const hit = walk(child);
          if (hit) return hit;
        }
      }
      return null;
    };
    const hit = walk(root);
    if (hit) return hit;
    if (lastText) return { node: lastText, offset: lastText.data.length };
    return { node: root, offset: 0 };
  }
  const editorFor = (blockId, replica) =>
    document.querySelector('[data-harness-replica="' + (replica || "A") + '"] [data-arca-rich-editor="true"][data-arca-block-id="' + blockId + '"]');
  // Viewport point of the caret boundary `offset` of a block's editor (flows order, section 2.2, `pointOf`):
  //   offset 0 -> Range over [0,1), x = rect.left + 0.5;  offset >= 1 -> Range over [offset-1, offset), x = rect.right + 0.5 when offset < length,
  //   x = rect.right - 0.5 when offset === length;  y = rect.top + rect.height / 2.  Empty editor: x = editorRect.left + 1, y = editor centre.
  // The half-pixel nudge keeps a click at an exact boundary from being decided by rounding. `scroll` centres the editor first.
  function pointFor(blockId, offset, replica, scroll) {
    const el = editorFor(blockId, replica);
    if (!el) return null;
    if (scroll) el.scrollIntoView({ block: "center", inline: "nearest" });
    const elRect = el.getBoundingClientRect();
    const length = measure(el);
    if (length === 0) return { x: elRect.left + 1, y: elRect.top + elRect.height / 2 };
    const at = Math.max(0, Math.min(offset, length));
    const a = utf16ToDomPoint(el, at === 0 ? 0 : at - 1);
    const b = utf16ToDomPoint(el, at === 0 ? 1 : at);
    const range = document.createRange();
    range.setStart(a.node, a.offset);
    range.setEnd(b.node, b.offset);
    const rect = range.getBoundingClientRect();
    if (!rect || (rect.width === 0 && rect.height === 0)) return { x: elRect.left + 1, y: elRect.top + elRect.height / 2 };
    const x = at === 0 ? rect.left + 0.5 : at < length ? rect.right + 0.5 : rect.right - 0.5;
    return { x, y: rect.top + rect.height / 2 };
  }
  function readSelection() {
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0 || !sel.anchorNode || !sel.focusNode) return null;
    const resolve = (node, off) => {
      const base = node.nodeType === 1 ? node : node.parentElement;
      const el = base ? base.closest('[data-arca-rich-editor="true"]') : null;
      if (!el) return null;
      return { blockId: el.getAttribute("data-arca-block-id"), textId: el.getAttribute("data-arca-text-id"), utf16: domPointToUtf16(el, node, off) };
    };
    return { anchor: resolve(sel.anchorNode, sel.anchorOffset), focus: resolve(sel.focusNode, sel.focusOffset), collapsed: sel.isCollapsed, text: sel.toString() };
  }
  // Directional selection inside ONE editor via the Selection API, with the demo's selectionchange nudge (editor.playwright.mjs:94-103).
  function setSelection(blockId, anchor, focus, replica) {
    const el = editorFor(blockId, replica);
    if (!el) return false;
    el.focus();
    const a = utf16ToDomPoint(el, anchor);
    const f = utf16ToDomPoint(el, focus);
    window.getSelection().setBaseAndExtent(a.node, a.offset, f.node, f.offset);
    document.dispatchEvent(new Event("selectionchange"));
    return true;
  }
  window.__flowDom = { domPointToUtf16, utf16ToDomPoint, measure, editorFor, pointFor, readSelection, setSelection };

  // Clipboard probe (flows order, section 2.5, verbatim). Needed because the private MIME `application/x-arca9-blocks+json` cannot be read back through the async clipboard API, and a
  // `DataTransfer` is unreadable after its event finishes dispatching: the probe records what the package writes during the copy or cut event.
  (() => {
    const log = (window.__clipboardProbe = { events: [], current: null });
    const origSet = DataTransfer.prototype.setData;
    DataTransfer.prototype.setData = function (type, value) {
      const cur = log.current;
      if (cur && cur.dt === this) cur.setData.push({ type, value });
      return origSet.call(this, type, value);
    };
    for (const kind of ["copy", "cut"]) {
      window.addEventListener(kind, (e) => {
        const rec = { kind, dt: e.clipboardData, setData: [], defaultPrevented: false };
        log.current = rec; log.events.push(rec);
        setTimeout(() => { rec.defaultPrevented = e.defaultPrevented; rec.dt = null; if (log.current === rec) log.current = null; }, 0);
      }, true);
    }
  })();
}

// ============================================================================= Node side: platform
export const BASE_MOD = process.platform === "darwin" ? "Meta" : "Control"; // the demo's choice, editor.playwright.mjs:8
export const MOD_BY_BROWSER = Object.freeze({ chromium: BASE_MOD, firefox: BASE_MOD, webkit: BASE_MOD }); // tune per browser here if a smoke run proves a difference
export const modKey = (browserName) => MOD_BY_BROWSER[browserName] ?? BASE_MOD;
function browserNameOf(page) {
  try { return page.context().browser()?.browserType().name() ?? null; } catch { return null; } // [PW]
}
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// ============================================================================= waiting (timeouts become product verdicts)
export async function ready(page) {
  await page.waitForFunction(() => window.__SECTIONS__ !== undefined, null, { timeout: 15000 }); // harness infrastructure: may throw (-> "error")
  await page.evaluate(() => window.__SECTIONS__.ready);
}
const describe = (value) => { try { return JSON.stringify(value); } catch { return String(value); } };
export async function pollUntil(fn, { timeout = 3000, interval = 50, message = "condition not met" } = {}) {
  const deadline = Date.now() + timeout;
  let last;
  for (;;) {
    last = await fn();
    if (last) return last;
    if (Date.now() >= deadline) break;
    await sleep(interval);
  }
  throw new assert.AssertionError({ message: `${message} (last value: ${describe(last)})`, operator: "pollUntil" });
}
// until(page, fn, arg, timeoutMs, message): polls page.evaluate(fn, arg) every 50 ms, returns the truthy value, on timeout fails with an AssertionError.
export const until = (page, fn, arg, timeoutMs = 3000, message = "condition not met") =>
  pollUntil(() => page.evaluate(fn, arg), { timeout: timeoutMs, interval: 50, message });
// waitTree(page, pred, message, {replica, timeoutMs}): polls tree(page, replica) and runs `pred(tree)` in Node; returns the tree. A predicate that THROWS (for example a TypeError on a block that
// the product removed, or sec() on a missing section) counts as "not yet", so a RED flow ends in the AssertionError below and never in a harness error.
export async function waitTree(page, pred, message, { replica = "A", timeoutMs = 3000 } = {}) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  for (;;) {
    const snapshot = await tree(page, replica);
    try {
      if (pred(snapshot)) return snapshot;
      lastError = null;
    } catch (error) {
      lastError = error;
    }
    if (Date.now() >= deadline) break;
    await sleep(50);
  }
  assert.fail(lastError ? `${message} (the predicate threw: ${lastError.message})` : message);
}
export const settle = (page) => page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
// waitConverged(pageOrPages, {timeoutMs}): one page = local mode (isConverged()) or a single relay page; an array = relay pages, which must also show the same state hash.
export async function waitConverged(pageOrPages, { timeoutMs = 8000 } = {}) {
  const pages = Array.isArray(pageOrPages) ? pageOrPages : [pageOrPages];
  await pollUntil(async () => {
    const states = await Promise.all(pages.map((p) => p.evaluate(() => ({ hash: window.__SECTIONS__.stateHash("A"), converged: window.__SECTIONS__.isConverged(), pending: window.__SECTIONS__.connection.pendingChanges() }))));
    return states.every((s) => s.converged && s.pending === 0 && s.hash === states[0].hash) ? states : false;
  }, { timeout: timeoutMs, interval: 50, message: "replicas did not converge" });
  let previous = null;
  let stableSince = Date.now();
  const quietDeadline = Date.now() + timeoutMs;
  for (;;) {
    const key = (await Promise.all(pages.map((p) => p.evaluate(() => window.__SECTIONS__.stateHash("A"))))).join("|");
    if (key !== previous) { previous = key; stableSince = Date.now(); }
    if (Date.now() - stableSince >= 150 || Date.now() >= quietDeadline) break;   // convergence was proven above; a busy document never turns into a failure here
    await sleep(30);
  }
}

// ============================================================================= bridge wrappers (window.__SECTIONS__)
export const tree = (page, replica = "A") => page.evaluate((r) => window.__SECTIONS__.tree(r), replica);
export const rootTypes = (page, replica = "A") => page.evaluate((r) => window.__SECTIONS__.rootTypes(r), replica);
export const stateHash = (page, replica = "A") => page.evaluate((r) => window.__SECTIONS__.stateHash(r), replica);
export const findBlock = (page, text, replica = "A") => page.evaluate(([t, r]) => window.__SECTIONS__.findBlock(t, r), [text, replica]);
export const events = (page, name) => page.evaluate((n) => window.__SECTIONS__.events[n], name);
export const clearEvents = (page) => page.evaluate(() => window.__SECTIONS__.clearEvents());
export const cmd = (page, name, args) => page.evaluate(([n, a]) => window.__SECTIONS__.host.command(n, a), [name, args]);

// ============================================================================= pure helpers over tree nodes
// The SectionNode with that key; a missing section is a product verdict (AssertionError).
export function sec(treeNodes, key) {
  const section = treeNodes.find((node) => node.key === key);
  assert.ok(section, `section ${key} is not in the document (sections: ${describe(treeNodes.map((node) => node.key))})`);
  return section;
}
export async function blocks(page, key, replica = "A") {
  return sec(await tree(page, replica), key).blocks;
}
// Merged, sorted [[start, end], ...] of the marks of `key` that are not cleared; adjacent and overlapping ranges are merged.
export function coverage(block, key) {
  const ranges = block.marks
    .filter((m) => m.key === key && m.value !== false && m.end > m.start)
    .map((m) => [m.start, m.end])
    .sort((x, y) => x[0] - y[0] || x[1] - y[1]);
  const merged = [];
  for (const [start, end] of ranges) {
    const last = merged.at(-1);
    if (last && start <= last[1]) last[1] = Math.max(last[1], end);
    else merged.push([start, end]);
  }
  return merged;
}
// The text grid of a table block: rows x columns of the first paragraph of each cell.
export const cellGrid = (table) => table.slots.rows.map((row) => table.slots.columns.map((col) => row.slots["cell:" + col.id]?.[0]?.text ?? ""));

const TYPE_BY_KIND = { paragraph: "core.paragraph", heading: "core.heading" };
// Compares a tree() result with SEED; returns an array of human-readable differences (empty = identical).
export function diffTreeAgainstSeed(treeNodes) {
  const problems = [];
  if (treeNodes.length !== SEED.length) problems.push(`expected ${SEED.length} sections, got ${treeNodes.length}`);
  SEED.forEach((section, i) => {
    const node = treeNodes[i];
    if (!node) return;
    for (const [field, want] of [["key", section.key], ["type", SECTION_TYPE_ID], ["title", section.title], ["description", section.description]]) {
      if (node[field] !== want) problems.push(`${section.key}.${field}: expected ${JSON.stringify(want)}, got ${JSON.stringify(node[field])}`);
    }
    if (node.blocks.length !== section.blocks.length) { problems.push(`${section.key}: expected ${section.blocks.length} blocks, got ${node.blocks.length}`); return; }
    section.blocks.forEach((spec, j) => {
      const b = node.blocks[j];
      const where = `${section.key}[${j}] ${spec.label}`;
      const want = (what, got, expectedValue) => { if (got !== expectedValue) problems.push(`${where}: ${what} expected ${JSON.stringify(expectedValue)}, got ${JSON.stringify(got)}`); };
      if (b.type !== TYPE_BY_KIND[spec.kind]) { problems.push(`${where}: expected type ${TYPE_BY_KIND[spec.kind]}, got ${b.type}`); return; }
      want("text", b.text, seedVisibleText(spec));
      if (spec.kind === "heading") want("level", b.fields.level, spec.level);
      want("list_type", b.fields.list_type ?? null, spec.listType ?? null);
      const atoms = spec.atoms ?? [];
      if (b.inlines.length !== atoms.length) problems.push(`${where}: expected ${atoms.length} inline atom(s), got ${JSON.stringify(b.inlines)}`);
      atoms.forEach((atom, k) => {
        const inline = b.inlines[k];
        if (!inline || inline.kind !== atom.kind || inline.offset !== atom.offset || inline.value?.ref !== atom.ref || inline.value?.label !== atom.label) problems.push(`${where}: atom ${k} mismatch ${JSON.stringify(inline)}`);
      });
      const marks = spec.marks ?? [];
      for (const key of new Set([...marks.map((m) => m.key), ...b.marks.map((m) => m.key)])) {
        const wantCoverage = coverage({ marks: marks.filter((m) => m.key === key).map((m) => ({ key: m.key, start: m.start, end: m.end, value: true })) }, key);
        const gotCoverage = coverage(b, key);
        if (JSON.stringify(wantCoverage) !== JSON.stringify(gotCoverage)) problems.push(`${where}: ${key} coverage expected ${JSON.stringify(wantCoverage)}, got ${JSON.stringify(gotCoverage)}`);
      }
      for (const mark of marks) {
        if (mark.url === undefined) continue;
        const found = b.marks.find((m) => m.key === mark.key && m.start === mark.start && m.end === mark.end);
        if (!found || found.value?.url !== mark.url) problems.push(`${where}: link [${mark.start},${mark.end}) expected url ${mark.url}, got ${JSON.stringify(found?.value)}`);
      }
    });
  });
  return problems;
}

// ============================================================================= locators, caret, selection and geometry
export const ed = (page, blockId, replica = "A") =>
  page.locator(`[data-harness-replica="${replica}"] [data-arca-rich-editor="true"][data-arca-block-id="${blockId}"]`);
export const readSelection = (page) => page.evaluate(() => window.__flowDom.readSelection());
// Viewport point of the caret boundary `offset` of a block (flows order, section 2.2); scrolls the editor to the centre first.
export const pointOf = (page, blockId, offset, replica = "A") => page.evaluate(([b, o, r]) => window.__flowDom.pointFor(b, o, r, true), [blockId, offset, replica]);
const pointNoScroll = (page, blockId, offset, replica = "A") => page.evaluate(([b, o, r]) => window.__flowDom.pointFor(b, o, r, false), [blockId, offset, replica]);
// Focuses the editor and places a collapsed DOM selection at a UTF-16 offset (Selection API + selectionchange): the only synthetic input of the setup steps. via "click": a real mouse click at pointOf.
export async function caretAt(page, blockId, offset, { via = "api", replica = "A" } = {}) {
  if (via === "api") {
    const done = await page.evaluate(([b, o, r]) => window.__flowDom.setSelection(b, o, o, r), [blockId, offset, replica]);
    assert.ok(done, `editor element for block ${blockId} not found on replica ${replica}`);
  } else {
    const point = await pointOf(page, blockId, offset, replica);
    assert.ok(point, `editor element for block ${blockId} not found on replica ${replica}`);
    await page.mouse.click(point.x, point.y); // [PW]
  }
  return readSelection(page);
}
// A non-collapsed selection inside ONE editor. via "api": Selection API; via "mouse": a real press, move and release between the two offsets.
export async function selectRange(page, blockId, start, end, { via = "api", replica = "A" } = {}) {
  if (via === "api") {
    const done = await page.evaluate(([b, s, e, r]) => window.__flowDom.setSelection(b, s, e, r), [blockId, start, end, replica]);
    assert.ok(done, `editor element for block ${blockId} not found on replica ${replica}`);
  } else {
    await dragBetween(page, { blockId, offset: start }, { blockId, offset: end }, replica);
  }
  return readSelection(page);
}
// A real mouse drag from one boundary to another: press at `from`, 15 move steps to `to`, release. The target is measured (and scrolled into view) last and the start point is re-measured at that final scroll position.
async function dragBetween(page, from, to, replica) {
  assert.ok(await pointOf(page, from.blockId, from.offset, replica), `editor element for block ${from.blockId} not found on replica ${replica}`);
  const p1 = await pointOf(page, to.blockId, to.offset, replica);
  assert.ok(p1, `editor element for block ${to.blockId} not found on replica ${replica}`);
  const p0 = await pointNoScroll(page, from.blockId, from.offset, replica);
  assert.ok(p0, `editor element for block ${from.blockId} not found on replica ${replica}`);
  let pressed = false;
  try {
    await page.mouse.move(p0.x, p0.y);
    await page.mouse.down();
    pressed = true;
    await page.mouse.move(p1.x, p1.y, { steps: 15 });
    await page.mouse.up();
    pressed = false;
  } finally {
    if (pressed) await page.mouse.up().catch(() => {}); // never leave the button down for the next flow
  }
}
// First viewport corner point (3,3), (vw-3,3), (3,vh-3), (vw-3,vh-3) that lies outside the replicas, the menus and the sections; a plain Error (harness defect) when none does.
export async function outsidePoint(page) {
  const point = await page.evaluate(() => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    for (const [x, y] of [[3, 3], [vw - 3, 3], [3, vh - 3], [vw - 3, vh - 3]]) {
      const hit = document.elementFromPoint(x, y);
      if (!hit || !hit.closest("[data-harness-replica],[data-harness-menu],section[data-section-key]")) return { x, y };
    }
    return null;
  });
  if (!point) throw new Error("harness: no corner of the viewport lies outside the replicas, the menus and the sections");
  return point;
}
// Caret at (fromId, fromOff), then Shift+ArrowDown `hops` times. Deliberately no Home/End (they scroll in some engines on macOS). The landing offset in the last block is "same x as the start":
// flows assert it as a proper non-empty suffix or prefix, never as a fixed number.
export async function selectAcrossKeys(page, fromId, fromOff, hops) {
  await caretAt(page, fromId, fromOff);
  for (let i = 0; i < hops; i += 1) await page.keyboard.press("Shift+ArrowDown");
  return readSelection(page);
}
// A real mouse drag with exact offsets at both ends.
export async function selectAcrossDrag(page, fromId, fromOff, toId, toOff) {
  await dragBetween(page, { blockId: fromId, offset: fromOff }, { blockId: toId, offset: toOff }, "A");
  return readSelection(page);
}
// Caret at (fromId, fromOff), then a real Shift+click at (toId, toOff). Shift is always released.
export async function selectAcrossShiftClick(page, fromId, fromOff, toId, toOff) {
  await caretAt(page, fromId, fromOff);
  await page.keyboard.down("Shift"); // [PW]
  try {
    const point = await pointOf(page, toId, toOff);
    assert.ok(point, `editor element for block ${toId} not found on replica A`);
    await page.mouse.click(point.x, point.y);
  } finally {
    await page.keyboard.up("Shift");
  }
  return readSelection(page);
}

// ============================================================================= clipboard (probe of domInit)
// The newest copy or cut recorded by the probe: { kind, defaultPrevented, setData: [{type, value}], byType: {[type]: lastValue} }, or null.
export const clipboardRead = (page) =>
  page.evaluate(() => {
    const list = window.__clipboardProbe ? window.__clipboardProbe.events : [];
    const last = list[list.length - 1];
    if (!last) return null;
    const byType = {};
    for (const entry of last.setData) byType[entry.type] = entry.value;
    return { kind: last.kind, defaultPrevented: last.defaultPrevented, setData: last.setData.map((entry) => ({ type: entry.type, value: entry.value })), byType };
  });
async function awaitClipboardRecord(page, kind, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const record = await clipboardRead(page);
    if (record && record.kind === kind) return record;
    if (Date.now() >= deadline) return null;
    await sleep(50);
  }
}
// Real Mod+C / Mod+X, polled for up to 1500 ms, then 100 ms more (the probe stamps defaultPrevented in a setTimeout(0)). If no event arrived, ONE synthetic ClipboardEvent is dispatched on
// document.activeElement ?? document.body and polled again. Returns the record (with synthetic:true when the fallback was used) or null.
export async function copyOrCut(page, kind) {
  if (kind !== "copy" && kind !== "cut") throw new Error(`harness usage: copyOrCut expects "copy" or "cut", got ${JSON.stringify(kind)}`);
  await page.evaluate(() => { window.__clipboardProbe.events.length = 0; window.__clipboardProbe.current = null; });
  await page.keyboard.press(`${modKey(browserNameOf(page))}+${kind === "copy" ? "c" : "x"}`);
  let record = await awaitClipboardRecord(page, kind, 1500);
  let synthetic = false;
  if (record === null) {
    await page.evaluate((k) => {
      const target = document.activeElement ?? document.body;
      target.dispatchEvent(new ClipboardEvent(k, { clipboardData: new DataTransfer(), bubbles: true, cancelable: true }));
    }, kind);
    record = await awaitClipboardRecord(page, kind, 1500);
    synthetic = record !== null;
  }
  if (record === null) return null;
  await sleep(100);
  record = await clipboardRead(page);
  return synthetic ? { ...record, synthetic: true } : record;
}

// ============================================================================= synthetic paste and drop
// Dispatches a synthetic paste on `target` (a Locator): new ClipboardEvent("paste", {clipboardData: dt, bubbles: true, cancelable: true}), the way the demo does (editor.playwright.mjs:516-566), with
// dt filled by setData(type, value) for each entry of `data` and dt.items.add(new File([content], name, {type})) for each file ({name, type, content?}). Returns {supported, defaultPrevented};
// supported:false when ev.clipboardData is null after construction (the engine dropped it; the editor would return early, rich_text.tsx:2627-2630). The caller prepares focus and selection.
export function pasteData(page, target, data = {}, { files = [] } = {}) {
  return target.evaluate((el, spec) => {
    const dt = new DataTransfer();
    for (const [type, value] of spec.entries) dt.setData(type, value);
    for (const file of spec.files) dt.items.add(new File([file.content ?? "x"], file.name, { type: file.type }));
    const ev = new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true });
    // Firefox copies the init DataTransfer and drops its files and data (measured 04-12-2026: files 0, types []).
    // The listener receives this same event object, so the payload is pinned on the instance when the engine lost it.
    const carried = (cd) => !!cd && cd.files.length === spec.files.length && spec.entries.every(([type]) => cd.getData(type) !== "");
    if (!carried(ev.clipboardData)) Object.defineProperty(ev, "clipboardData", { value: dt, configurable: true });
    if (!carried(ev.clipboardData)) return { supported: false, defaultPrevented: false };
    el.dispatchEvent(ev);
    return { supported: true, defaultPrevented: ev.defaultPrevented };
  }, { entries: Object.entries(data), files }, { timeout: 3000 }); // [PW]
}
// Dispatches dragenter, dragover and drop (new DragEvent(type, {dataTransfer: dt, clientX, clientY, bubbles: true, cancelable: true})) with a real DataTransfer holding `files` on the element under the point
// (box.x + min(40, box.width / 2), box.y + box.height * (vertical === "upper" ? 0.25 : 0.75)) of `target` (a Locator). Returns {supported, dragenter, dragover, drop}: each value is the event's
// defaultPrevented ("drop" true = a real browser would not navigate to the file); supported:false when ev.dataTransfer is null.
export async function dropFiles(page, target, files, { vertical = "lower" } = {}) {
  await target.scrollIntoViewIfNeeded({ timeout: 3000 }); // [PW]
  const box = await target.boundingBox({ timeout: 3000 }); // [PW]
  if (!box) throw new Error("harness: the drop target has no bounding box");
  const x = box.x + Math.min(40, box.width / 2);
  const y = box.y + box.height * (vertical === "upper" ? 0.25 : 0.75);
  return page.evaluate(({ px, py, specs }) => {
    const el = document.elementFromPoint(px, py) ?? document.body;
    const dt = new DataTransfer();
    for (const file of specs) dt.items.add(new File([file.content ?? "x"], file.name, { type: file.type }));
    const out = { supported: true, dragenter: false, dragover: false, drop: false };
    for (const type of ["dragenter", "dragover", "drop"]) {
      const ev = new DragEvent(type, { dataTransfer: dt, clientX: px, clientY: py, bubbles: true, cancelable: true });
      // Same engine behaviour as in pasteData: pin the payload on the instance when the engine copied it empty.
      if (!ev.dataTransfer || ev.dataTransfer.files.length !== specs.length) Object.defineProperty(ev, "dataTransfer", { value: dt, configurable: true });
      if (!ev.dataTransfer || ev.dataTransfer.files.length !== specs.length) return { supported: false, dragenter: false, dragover: false, drop: false };
      el.dispatchEvent(ev);
      out[type] = ev.defaultPrevented;
    }
    return out;
  }, { px: x, py: y, specs: files });
}

// ============================================================================= relay pages
// Opens one page of a relay session (t.openReplica uses it). `relay` is the controller of section 2.5 (already started). Resolves when the page's `ready` resolves; a boot failure rejects with a plain Error.
export async function openRelayPage(context, server, relay, { replica, editable } = {}) {
  if (!relay.url) throw new Error("harness usage: the relay must be started (t.relay.start) before a replica page is opened");
  if (replica !== "A" && replica !== "B") throw new Error(`harness usage: replica must be "A" or "B", got ${JSON.stringify(replica)}`);
  const page = await context.newPage();
  const query = { mode: "relay", relay: relay.url, replica };
  if (relay.requireAuth) query.auth = "1";
  if (editable !== undefined) query.editable = editable ? "1" : "0";
  await page.goto(server.url(query), { waitUntil: "load" });
  try { await ready(page); } catch (error) {
    const boot = await page.evaluate(() => window.__SECTIONS__?.bootError ?? null).catch(() => null);
    if (boot && /relay_connect_failed|waiting for: the seed to be flushed|waiting for: replica B to receive/.test(boot)) {
      throw new assert.AssertionError({ message: `replica ${replica} did not come up through the relay: ${boot.split("\n")[0]}`, operator: "openRelayPage" });
    }
    throw error;
  }
  return page;
}
