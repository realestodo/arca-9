#!/usr/bin/env node
// apps/Arca9SectionHarness/run.mjs
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { startHarnessServer } from "./server.mjs";
import * as helpers from "./lib/helpers.mjs";
import {
  DEFAULT_TICKET_TTL_SECONDS, DOCUMENT_ID_HEX, RELAY_BINARY_ENV, RELAY_BINARY_RELATIVE_PATH, SCOPE_ID_HEX,
  TICKET_AUDIENCE, TICKET_ISSUER, TICKET_SECRET, TICKET_SECRET_ENV,
} from "./lib/constants.mjs";

const HARNESS_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HARNESS_DIR, "..", "..");
const FLOWS_DIR = path.join(HARNESS_DIR, "flows");
const VIEWPORT = { width: 1280, height: 1400 }; // flows order, section 0: every seeded block visible without scrolling
const BROWSERS = ["chromium", "firefox", "webkit"];

function usage(message) {
  console.error(`run.mjs: ${message}`);
  console.error("usage: node run.mjs [--browser=chromium|firefox|webkit] [--flow=ID[,ID...]] [--expect=red|green|any] [--headed] [--list] [--smoke] [--out=DIR] [--run-id=TEXT] [--copy-to=DIR]");
  process.exit(2);
}
function parseArgs(argv) {
  const args = { browser: "chromium", flows: null, expect: "any", headed: false, list: false, smoke: false, out: path.join(HARNESS_DIR, "out"), runId: null, copyTo: null };
  for (const raw of argv) {
    const match = /^--([a-z-]+)(?:=(.*))?$/.exec(raw);
    if (!match) usage(`bad argument ${raw}`);
    const [, key, value] = match;
    switch (key) {
      case "browser": if (!BROWSERS.includes(value)) usage(`unknown browser ${value}`); args.browser = value; break;
      case "flow": if (!value) usage("--flow needs a value"); args.flows = value.split(",").map((s) => s.trim()).filter(Boolean); break;
      case "expect": if (!["red", "green", "any"].includes(value)) usage("--expect must be red, green or any"); args.expect = value; break;
      case "headed": args.headed = true; break;
      case "list": args.list = true; break;
      case "smoke": args.smoke = true; break;
      case "out": if (!value) usage("--out needs a value"); args.out = path.resolve(value); break;
      case "run-id": if (!value) usage("--run-id needs a value"); args.runId = value; break;
      case "copy-to": if (!value) usage("--copy-to needs a value"); args.copyTo = path.resolve(value); break;
      default: usage(`unknown flag --${key}`);
    }
  }
  return args;
}
const stamp = () => new Date().toISOString().replace(/[-:]/g, "").replace(/\..*$/, "").replace("T", "-");
const pickPort = () => new Promise((resolve, reject) => {
  const probe = net.createServer();
  probe.once("error", reject);
  probe.listen(0, "127.0.0.1", () => { const { port } = probe.address(); probe.close(() => resolve(port)); });
});

// The skip signal thrown by t.skip(reason) (ruling 5).
class FlowSkip extends Error {
  constructor(reason) {
    super(reason);
    this.name = "FlowSkip";
    this.reason = reason;
  }
}

// ----------------------------------------------------------------------------- flow discovery (ruling 1: default export = array of flows)
function validateFlow(flow) {
  const problems = [];
  if (!flow || typeof flow !== "object") return ["a flow must be an object"];
  if (typeof flow.id !== "string" || !/^(B\d{2}|G\d{1,2}-\d{2})$/.test(flow.id)) problems.push("id must match /^(B\\d{2}|G\\d{1,2}-\\d{2})$/");
  if (typeof flow.gap !== "string") problems.push("gap must be a string");
  if (typeof flow.title !== "string") problems.push("title must be a string");
  if (flow.expected !== "green" && flow.expected !== "red") problems.push('expected must be "green" or "red"');
  if (!Array.isArray(flow.modes) || flow.modes.length === 0 || !flow.modes.every((m) => m === "local" || m === "relay")) problems.push('modes must be a non-empty subset of ["local","relay"]');
  if (typeof flow.run !== "function") problems.push("run must be a function");
  return problems;
}
// Returns entries { file, flow, problems }: one per flow object, plus one per file that cannot be loaded or has a bad default export.
async function loadFlows() {
  const files = existsSync(FLOWS_DIR) ? readdirSync(FLOWS_DIR).filter((f) => f.endsWith(".flow.mjs")).sort() : [];
  const entries = [];
  const seen = new Set();
  for (const file of files) {
    let mod;
    try {
      mod = await import(pathToFileURL(path.join(FLOWS_DIR, file)).href);
    } catch (error) {
      entries.push({ file, flow: null, problems: [`import failed: ${error?.message ?? error}`] });
      continue;
    }
    if (!Array.isArray(mod.default)) {
      entries.push({ file, flow: null, problems: ["the default export must be an array of flow objects"] });
      continue;
    }
    for (const flow of mod.default) {
      const problems = validateFlow(flow);
      if (problems.length === 0 && seen.has(flow.id)) problems.push(`duplicate flow id ${flow.id}`);
      if (problems.length === 0) seen.add(flow.id);
      entries.push({ file, flow, problems });
    }
  }
  return entries;
}
function matcherFor(spec) {
  return spec.endsWith("*") ? (id) => id.startsWith(spec.slice(0, -1)) : (id) => id === spec;
}
function selectFlows(entries, args) {
  const matchers = args.flows ? args.flows.map(matcherFor) : null;
  return entries.filter((entry) => {
    if (entry.problems.length > 0) return true; // invalid flows are always surfaced as errors
    if (matchers && !matchers.some((m) => m(entry.flow.id))) return false;
    if (args.expect !== "any" && entry.flow.expected !== args.expect) return false;
    return true;
  });
}

// ----------------------------------------------------------------------------- relay controller (section 2.5)
function createRelayController({ port, server }) {
  const binPath = process.env[RELAY_BINARY_ENV] ?? path.join(REPO_ROOT, RELAY_BINARY_RELATIVE_PATH);
  let child = null;
  let config = null;
  let stderr = "";
  const createdDirs = [];
  const controller = {
    requireAuth: false, url: null, port: null, dataDir: null,
    get running() { return child !== null && child.exitCode === null && child.signalCode === null; },
  };
  async function spawnOnce() {
    if (!existsSync(binPath)) throw new Error(`relay binary not found at ${binPath} (set ${RELAY_BINARY_ENV})`);
    // Single-room mode (ruling 13: the page and the ticket claims use the same ids); skew 0 (ruling 15).
    const args = ["--bind", `127.0.0.1:${config.port}`, "--document-id", DOCUMENT_ID_HEX, "--scope-id", SCOPE_ID_HEX, "--provider", "filesystem", "--data-dir", config.dataDir];
    if (config.requireAuth) args.push("--require-auth", "--auth-hs256-secret-env", TICKET_SECRET_ENV, "--auth-issuer", TICKET_ISSUER, "--auth-audience", TICKET_AUDIENCE, "--auth-clock-skew-secs", "0");
    stderr = "";
    const proc = spawn(binPath, args, { stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, [TICKET_SECRET_ENV]: TICKET_SECRET } });
    child = proc;
    proc.stderr.on("data", (d) => { stderr += d.toString("utf8"); });
    await new Promise((resolve, reject) => {
      let out = "";
      const timer = setTimeout(() => { proc.kill("SIGKILL"); reject(new Error(`relay did not print ARCANINE_RELAY_LISTENING within 15 s; stderr: ${stderr}`)); }, 15000);
      proc.stdout.on("data", (d) => {
        out += d.toString("utf8");
        const m = /ARCANINE_RELAY_LISTENING (ws:\/\/\S+)/.exec(out);
        if (m) { clearTimeout(timer); resolve(m[1]); }
      });
      proc.once("exit", (code, signal) => { clearTimeout(timer); reject(new Error(`relay exited early (code=${code}, signal=${signal}); stderr: ${stderr}`)); });
      proc.once("error", (error) => { clearTimeout(timer); reject(error); });
    });
    controller.url = `ws://127.0.0.1:${config.port}`;
    controller.port = config.port;
    controller.dataDir = config.dataDir;
    controller.requireAuth = config.requireAuth;
  }
  // A bind failure (the fixed port may still be in TIME_WAIT after a kill) is retried; any other failure is final.
  async function spawnRelay() {
    let lastError = null;
    for (let attempt = 0; attempt < 25; attempt += 1) {
      try {
        await spawnOnce();
        return;
      } catch (error) {
        lastError = error;
        if (!/failed to bind/.test(String(error?.message))) throw error;
        await new Promise((resolve) => setTimeout(resolve, 200));
      }
    }
    throw lastError;
  }
  const waitExit = (proc, timeoutMs) => new Promise((resolve) => {
    if (proc.exitCode !== null || proc.signalCode !== null) return resolve(true);
    const timer = setTimeout(() => resolve(false), timeoutMs);
    proc.once("exit", () => { clearTimeout(timer); resolve(true); });
  });
  controller.start = async ({ ticketTtlSeconds = DEFAULT_TICKET_TTL_SECONDS, clockSkewSecs, requireAuth = true } = {}) => {
    void clockSkewSecs; // accepted for the flows order's call shape and IGNORED: the relay always runs with --auth-clock-skew-secs 0 (ruling 15)
    if (controller.running) throw new Error("relay already running");
    if (!Number.isInteger(ticketTtlSeconds) || ticketTtlSeconds < 1 || ticketTtlSeconds > 3600) throw new Error("harness usage: ticketTtlSeconds must be an integer 1..3600");
    const dataDir = mkdtempSync(path.join(os.tmpdir(), "arca9-harness-relay-"));
    createdDirs.push(dataDir);
    server.resetTickets();
    server.setTicketTtl(ticketTtlSeconds);
    config = { port, dataDir, requireAuth };
    await spawnRelay();
    return controller;
  };
  controller.kill = async () => {
    if (!child) return;
    child.kill("SIGKILL"); // only the child this controller spawned
    await waitExit(child, 5000);
  };
  controller.restart = async () => {
    if (!config) throw new Error("harness usage: the relay was never started");
    if (controller.running) await controller.kill();
    await spawnRelay();
    return controller;
  };
  controller.stop = async () => {
    if (!child) return;
    if (controller.running) {
      child.kill("SIGTERM");
      if (!(await waitExit(child, 5000))) { child.kill("SIGKILL"); await waitExit(child, 5000); }
    }
    child = null;
  };
  controller.mintCount = (replica) => server.mintCount(replica);
  // Negative control of G3-01: a WebSocket from Node WITHOUT a ticket. With --require-auth the relay answers HTTP 401 to the upgrade (WS:1816-1822, :1836-1841), so `error`/`close` fire and accepted is false.
  controller.probeWithoutTicket = () => new Promise((resolve, reject) => {
    if (!controller.url) return reject(new Error("harness usage: start the relay before probeWithoutTicket()"));
    if (typeof globalThis.WebSocket !== "function") return reject(new Error("harness: this Node has no global WebSocket (Node >= 22 is needed for relay.probeWithoutTicket)"));
    let settled = false;
    const ws = new globalThis.WebSocket(controller.url, ["arcanine.v4"]);
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      try { ws.close(); } catch { /* already closed */ }
      reject(new Error("harness: the relay neither accepted nor refused the ticketless probe within 10 s"));
    }, 10000);
    const finish = (accepted) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      try { ws.close(); } catch { /* already closed */ }
      resolve({ accepted });
    };
    ws.addEventListener("open", () => finish(true));
    ws.addEventListener("error", () => finish(false));
    ws.addEventListener("close", () => finish(false));
  });
  controller.dispose = async () => {
    await controller.stop();
    for (const dir of createdDirs.splice(0)) rmSync(dir, { recursive: true, force: true });
    server.resetTickets();
  };
  return controller;
}

// ----------------------------------------------------------------------------- browser, context, flow execution
async function newContext(browser) {
  // No permissions are granted (no flow needs the clipboard permission; the clipboard is observed by the probe of domInit).
  const context = await browser.newContext({ viewport: VIEWPORT, locale: "es-CL" });
  await context.addInitScript(helpers.domInit); // [PW] page-side DOM helpers and the clipboard probe, installed before any page script of every page of the context
  return context;
}
function isAssertion(error) {
  return error instanceof assert.AssertionError || error?.code === "ERR_ASSERTION" || error?.name === "AssertionError";
}
const asExpected = (expected, status) => (expected === "green" && status === "pass") || (expected === "red" && status === "fail");

async function runOne({ flow, mode, browser, browserName, server, relayPort, outDir }) {
  const started = Date.now();
  const pageErrors = [];
  const consoleErrors = [];
  const notes = [];
  const relay = createRelayController({ port: relayPort, server });
  const context = await newContext(browser);
  context.on("page", (p) => { // [PW] collects errors from every page of this flow, including pages the flow opens
    p.on("pageerror", (e) => pageErrors.push(String(e)));
    p.on("console", (m) => { if (m.type() === "error") consoleErrors.push(m.text()); });
  });
  const firstPage = await context.newPage();
  const replicaPages = {};
  // The test context of section 2.2.
  const t = {
    browserName, mode, context, server,
    get page() { return mode === "relay" ? replicaPages.A ?? firstPage : firstPage; },
    note: (text) => { notes.push(String(text)); },
    skip: (reason) => { throw new FlowSkip(String(reason)); },
    reset: async () => {
      if (mode !== "local") throw new Error("harness usage: t.reset() is available in local mode only");
      await firstPage.reload({ waitUntil: "load" });
      await helpers.ready(firstPage);
      await helpers.clearEvents(firstPage);
    },
  };
  if (mode === "relay") {
    t.relay = relay;
    t.openReplica = async (name) => {
      if (name !== "A" && name !== "B") throw new Error(`harness usage: openReplica expects "A" or "B", got ${JSON.stringify(name)}`);
      if (name === "B" && !replicaPages.A) throw new Error("harness usage: open replica A first (it seeds the document)");
      if (replicaPages[name]) throw new Error(`harness usage: replica ${name} is already open`);
      const page = await helpers.openRelayPage(context, server, relay, { replica: name });
      replicaPages[name] = page;
      return page;
    };
  }
  let status = "pass";
  let message = "ok";
  let reason = null;
  const timeoutMs = flow.timeoutMs ?? (mode === "relay" ? 120000 : 60000);
  try {
    if (mode === "local") {
      await firstPage.goto(server.url({ mode: "local" }), { waitUntil: "load" });
      await helpers.ready(firstPage); // may throw: harness defect -> "error"
      await helpers.clearEvents(firstPage);
    }
    let timer;
    const timeout = new Promise((_, reject) => { timer = setTimeout(() => reject(new Error(`flow exceeded ${timeoutMs} ms`)), timeoutMs); });
    try {
      await Promise.race([flow.run(t), timeout]);
    } finally {
      clearTimeout(timer);
    }
  } catch (error) {
    if (error instanceof FlowSkip) {
      status = "skip";
      reason = error.reason;
      message = error.reason;
    } else {
      status = isAssertion(error) ? "fail" : "error";
      message = String(error?.message ?? error);
      if (status === "error" && error?.stack) message += `\n${error.stack.split("\n").slice(0, 4).join("\n")}`;
      for (const [index, p] of context.pages().entries()) {
        try { await p.screenshot({ path: path.join(outDir, `${flow.id}-${mode}-${status}-${index}.png`), fullPage: true }); } catch { /* page may be closed */ }
      }
    }
  }
  let capabilities = null;
  try { capabilities = await t.page.evaluate(() => window.__SECTIONS__?.capabilities ?? null); } catch { capabilities = null; }
  await context.close().catch(() => {});
  await relay.dispose().catch(() => {});
  if (notes.length > 0) message += `\nnotes: ${notes.join(" | ")}`;
  return {
    browser: browserName, flow: flow.id, mode, gap: flow.gap, title: flow.title, expected: flow.expected, status, as_expected: asExpected(flow.expected, status),
    message, reason, notes, ms: Date.now() - started, capabilities, pageErrors, consoleErrors,
  };
}

function writeSummary(dir, results, args) {
  const count = (s) => results.filter((r) => r.status === s).length;
  const lines = [
    `# Section harness run ${path.basename(dir)}`, "",
    `Browser: ${args.browser}. Expect filter: ${args.expect}. Flows run: ${results.length}. pass ${count("pass")}, fail ${count("fail")}, error ${count("error")}, skip ${count("skip")}. Not as expected: ${results.filter((r) => !r.as_expected).length}.`, "",
    "| Flow | Mode | Gap | Declared | Status | As expected | ms | Message |", "|---|---|---|---|---|---|---|---|",
    ...results.map((r) => `| ${r.flow} | ${r.mode} | ${r.gap} | ${r.expected} | ${r.status} | ${r.as_expected} | ${r.ms} | ${String(r.message).split("\n")[0].replace(/\|/g, "\\|").slice(0, 160)} |`),
    "",
  ];
  const skipped = results.filter((r) => r.status === "skip");
  if (skipped.length > 0) lines.push("## Skipped (an engine could not automate a step)", "", ...skipped.map((r) => `- ${r.flow} (${r.mode}): ${r.reason}`), "");
  const noted = results.filter((r) => r.notes.length > 0);
  if (noted.length > 0) lines.push("## Notes", "", ...noted.flatMap((r) => r.notes.map((n) => `- ${r.flow} (${r.mode}): ${n}`)), "");
  writeFileSync(path.join(dir, "summary.md"), lines.join("\n"));
}

// ----------------------------------------------------------------------------- smoke (section 5 of the work order)
async function runSmoke({ browser, browserName, server }) {
  let failed = false;
  const line = (success, name, detail) => {
    if (!success) failed = true;
    console.log(`${success ? "SMOKE ok  " : "SMOKE FAIL"} ${name}${detail ? ` :: ${detail}` : ""}`);
  };
  const context = await newContext(browser);
  const consoleErrors = [];
  const pageErrors = [];
  const page = await context.newPage();
  page.on("console", (m) => { if (m.type() === "error") consoleErrors.push(m.text()); });
  page.on("pageerror", (e) => pageErrors.push(String(e)));
  try {
    line(true, "server listening", server.baseUrl);
    const response = await page.goto(server.url({ mode: "local" }), { waitUntil: "load" });
    line(response !== null && response.status() === 200, "page loads with HTTP 200");
    await helpers.ready(page);
    line(true, "window.__SECTIONS__.ready resolves");

    const rootTypes = await helpers.rootTypes(page);
    line(JSON.stringify(rootTypes) === JSON.stringify(Array(3).fill("com.irrumpe.section")), "rootTypes() is three com.irrumpe.section", JSON.stringify(rootTypes));

    const treeA = await helpers.tree(page, "A");
    const problems = helpers.diffTreeAgainstSeed(treeA);
    line(problems.length === 0, 'tree("A") matches the seed', problems.slice(0, 5).join("; "));

    const dom = await page.evaluate(() => {
      const sections = (replica) => [...document.querySelectorAll(`[data-harness-replica="${replica}"] section[data-section-key]`)].map((s) => ({
        key: s.getAttribute("data-section-key"),
        blockId: s.hasAttribute("data-arca-block-id"),
        titleEditable: s.querySelector("[data-section-title]")?.getAttribute("contenteditable"),
        descriptionEditable: s.querySelector("[data-section-description]")?.getAttribute("contenteditable"),
        content: s.querySelector("[data-section-content]") !== null,
      }));
      const count = (selector) => document.querySelectorAll(selector).length;
      return { a: sections("A"), b: sections("B"), editorsA: count('[data-harness-replica="A"] [data-arca-rich-editor="true"]'), editorsB: count('[data-harness-replica="B"] [data-arca-rich-editor="true"]') };
    });
    const domOk = (list) => list.length === 3 && list.map((s) => s.key).join(",") === "context,brand_core,product" && list.every((s) => s.blockId && s.titleEditable === "false" && s.descriptionEditable === "false" && s.content);
    line(domOk(dom.a) && domOk(dom.b), "DOM contract: three section[data-section-key] per replica with non-editable title and description", JSON.stringify(dom.a));
    line(dom.editorsA > 0 && dom.editorsB === 0, "replica A has editors, replica B has none", `A=${dom.editorsA} B=${dom.editorsB}`);

    const hashA = await helpers.stateHash(page, "A");
    const hashB = await helpers.stateHash(page, "B");
    const treeB = await helpers.tree(page, "B");
    line(await page.evaluate(() => window.__SECTIONS__.isConverged()) && hashA === hashB && JSON.stringify(treeA) === JSON.stringify(treeB), "replicas converge (equal stateHash, equal trees)", `A=${hashA.slice(0, 12)} B=${hashB.slice(0, 12)}`);

    // C1 = first block of `context` (flows order, section 3).
    const c1 = helpers.SEED[0].blocks[0];
    const block = await helpers.findBlock(page, c1.text, "A");

    // Geometry helpers: the points of pointOf at offset 0, in the middle and at the end must hit the editor of that block (half-pixel rule); outsidePoint must be outside every pane.
    const hits = [];
    for (const offset of [0, Math.floor(c1.text.length / 2), c1.text.length]) {
      const p = await helpers.pointOf(page, block.id, offset);
      hits.push(await page.evaluate(([x, y]) => document.elementFromPoint(x, y)?.closest('[data-arca-rich-editor="true"]')?.getAttribute("data-arca-block-id") ?? null, [p.x, p.y]));
    }
    const outside = await helpers.outsidePoint(page);
    const outsideHit = await page.evaluate(([x, y]) => !!document.elementFromPoint(x, y)?.closest("[data-harness-replica],[data-harness-menu],section[data-section-key]"), [outside.x, outside.y]);
    line(hits.every((id) => id === block.id) && !outsideHit, "pointOf hits the editor of C1 at offsets 0, middle and end; outsidePoint is outside every pane, menu and section", JSON.stringify({ hits, outside }));

    // Real typing path: click-free caret placement through the Selection API, then real keyboard input.
    await helpers.caretAt(page, block.id, c1.text.length);
    await page.keyboard.type("Z");
    await helpers.pollUntil(async () => (await helpers.findBlock(page, `${c1.text}Z`, "B")) !== null, { message: "typed character did not reach replica B" });
    await helpers.waitConverged(page);
    line(true, "real typing in A reaches B and both stay converged");

    const mod = helpers.modKey(browserName);
    await page.keyboard.press(`${mod}+z`);
    await helpers.pollUntil(async () => (await helpers.findBlock(page, c1.text, "A")) !== null, { message: "first undo did not remove the typed character" });
    const stillFocused = await page.evaluate(() => document.activeElement?.closest?.('[data-arca-rich-editor="true"]') != null);
    await page.keyboard.press(`${mod}+z`); // a second undo must find nothing to undo: the seed left no undo entry
    await helpers.settle(page);
    const afterSecondUndo = helpers.diffTreeAgainstSeed(await helpers.tree(page, "A"));
    line(stillFocused && afterSecondUndo.length === 0, "no undo entry from the seed (two undos leave the seeded document intact)", afterSecondUndo.slice(0, 3).join("; "));

    // Clipboard probe: a real Mod+C over a range is recorded as a copy event. alpha.3's package writes nothing to the clipboard, so only the event itself is asserted.
    await helpers.selectRange(page, block.id, 0, 5);
    const copyRecord = await helpers.copyOrCut(page, "copy");
    line(copyRecord !== null && copyRecord.kind === "copy" && copyRecord.synthetic !== true, "clipboard probe: a real Mod+C is recorded as a copy event", JSON.stringify(copyRecord ? { synthetic: copyRecord.synthetic === true, types: copyRecord.setData.map((s) => s.type) } : null));

    // host.command while the package has no guard (alpha.3): five commands answer not_implemented WITHOUT touching the document; createBlock executes; remote.insertParagraph places a paragraph above its anchor.
    // With the guard (after gap G2 landed) the same five commands are refused by the host policy once the section is locked
    // and the block is read-only: CommandRefused, document untouched. Without it they answer not_implemented.
    const guardAbsent = (await page.evaluate(() => window.__SECTIONS__.capabilities)).guard === false;
    const sectionId = treeA[0].id;
    if (!guardAbsent) {
      await page.evaluate(([key, id]) => { window.__SECTIONS__.host.lockSection(key, true); window.__SECTIONS__.host.setReadOnly(id, true); }, [treeA[0].key, block.id]);
    }
    const expectedCode = guardAbsent ? "not_implemented" : "CommandRefused";
    const beforeCommands = JSON.stringify(await helpers.tree(page, "A"));
    const refusals = [
      await helpers.cmd(page, "deleteBlock", { blockId: sectionId }),
      await helpers.cmd(page, "moveBlock", { blockId: sectionId, target: { kind: "scopeRoot" }, before: { kind: "start" }, after: { kind: "end" } }),
      await helpers.cmd(page, "convertBlock", { blockId: sectionId, spec: { kind: "paragraph" } }),
      await helpers.cmd(page, "duplicate", { blockId: sectionId }),
      await helpers.cmd(page, "editText", { blockId: block.id, startUtf16: 0, deleteLenUtf16: 0, text: "x" }),
    ];
    const untouched = JSON.stringify(await helpers.tree(page, "A")) === beforeCommands;
    line(untouched && refusals.every((r) => r.ok === false && r.code === expectedCode), `host.command: delete, move, convert, duplicate and editText answer ${expectedCode} and leave the document untouched`, JSON.stringify(refusals.map((r) => r.code)));
    if (!guardAbsent) {
      await page.evaluate(([key, id]) => { window.__SECTIONS__.host.lockSection(key, false); window.__SECTIONS__.host.setReadOnly(id, false); }, [treeA[0].key, block.id]);
    }
    const productBlocks = (await helpers.tree(page, "A"))[2].blocks;
    const created = await helpers.cmd(page, "createBlock", { spec: { kind: "paragraph", text: "smoke-control" }, placement: { afterBlockId: productBlocks.at(-1).id } });
    const insertedId = await page.evaluate((id) => window.__SECTIONS__.remote.insertParagraph("product", { beforeBlockId: id }, "smoke-remote"), productBlocks[0].id);
    await helpers.waitConverged(page);
    const productTexts = (await helpers.tree(page, "A"))[2].blocks.map((b) => b.text);
    line(created.ok === true && typeof created.result?.blockId === "string" && typeof insertedId === "string" && productTexts[0] === "smoke-remote" && productTexts.at(-1) === "smoke-control",
      "host.command createBlock executes (positive control) and remote.insertParagraph inserts above its anchor", JSON.stringify(productTexts.slice(0, 2)));

    const hostErrors = await helpers.events(page, "errors");
    const noErrors = consoleErrors.length === 0 && pageErrors.length === 0 && hostErrors.length === 0;
    line(noErrors, "zero console errors, zero page errors, events.errors empty", noErrors ? "" : JSON.stringify({ consoleErrors, pageErrors, hostErrors }));
  } catch (error) {
    line(false, "smoke aborted", String(error?.stack ?? error));
  } finally {
    await context.close().catch(() => {});
  }
  line(!failed, failed ? "smoke finished with failures" : `SMOKE PASSED ${browserName}`);
  return failed ? 1 : 0;
}

// ----------------------------------------------------------------------------- main
async function main() {
  const args = parseArgs(process.argv.slice(2));
  const entries = await loadFlows();
  if (args.list) {
    for (const e of entries) console.log(e.flow && e.problems.length === 0 ? `${e.flow.id}\t${e.flow.gap}\t${e.flow.expected}\t${e.flow.modes.join(",")}\t${e.flow.title}` : `${e.file}\tINVALID\t${e.problems.join("; ")}`);
    return 0;
  }
  const require = createRequire(import.meta.url);
  let playwright;
  try { playwright = require("playwright"); } catch (error) { console.error(`run.mjs: cannot resolve "playwright" (${error.message}). Set NODE_PATH to the node_modules that contains it.`); return 2; }
  const server = await startHarnessServer();
  const relayPort = await pickPort(); // ONE fixed free port for the whole run (ruling 15)
  const browser = await playwright[args.browser].launch({ headless: !args.headed }); // [PW] playwright.chromium|firefox|webkit
  const cleanup = async () => { await browser.close().catch(() => {}); await server.close().catch(() => {}); };
  process.once("SIGINT", () => { cleanup().finally(() => process.exit(130)); });
  try {
    if (args.smoke) return await runSmoke({ browser, browserName: args.browser, server });

    const selected = selectFlows(entries, args);
    if (selected.length === 0) { console.error("run.mjs: no flows selected"); return 2; }
    const runId = args.runId ?? `${stamp()}-${args.browser}`;
    const outDir = path.join(args.out, runId);
    mkdirSync(outDir, { recursive: true });
    const results = [];
    for (const entry of selected) {
      if (entry.problems.length > 0) {
        results.push({ browser: args.browser, flow: entry.flow?.id ?? entry.file, mode: "-", gap: "-", title: entry.file, expected: "-", status: "error", as_expected: false, message: `invalid flow in ${entry.file}: ${entry.problems.join("; ")}`, reason: null, notes: [], ms: 0, capabilities: null, pageErrors: [], consoleErrors: [] });
        continue;
      }
      for (const mode of entry.flow.modes) {
        const result = await runOne({ flow: entry.flow, mode, browser, browserName: args.browser, server, relayPort, outDir });
        console.log(`${result.status.toUpperCase().padEnd(5)} ${result.flow.padEnd(7)} ${mode.padEnd(5)} (declared ${result.expected}, as_expected ${result.as_expected}) ${String(result.ms).padStart(6)} ms  ${String(result.message).split("\n")[0]}`);
        results.push(result);
      }
    }
    writeFileSync(path.join(outDir, "results.json"), JSON.stringify(results, null, 2));
    writeSummary(outDir, results, args);
    if (args.copyTo) cpSync(outDir, path.join(args.copyTo, runId), { recursive: true });
    console.log(`results: ${outDir}`);
    const anyError = results.some((r) => r.status === "error");
    const anyMismatch = args.expect !== "any" && results.some((r) => !r.as_expected);
    return anyError || anyMismatch ? 1 : 0;
  } finally {
    await cleanup();
  }
}
main().then((code) => process.exit(code), (error) => { console.error(error); process.exit(1); });
