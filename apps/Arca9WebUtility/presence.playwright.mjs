// Requires built connectors, runtime/target/debug/arca9-relay and Playwright on NODE_PATH.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { createWebDemoServer } from "./server.mjs";

const engine = process.argv.find(arg => arg.startsWith("--browser="))?.slice(10) ?? "chromium";
assert.ok(["chromium", "firefox", "webkit"].includes(engine));
const playwright = createRequire(import.meta.url)("playwright");
const server = createWebDemoServer({ host: "127.0.0.1", port: 0 });
const relay = spawn(fileURLToPath(new URL("../../runtime/target/debug/arca9-relay", import.meta.url)), [
  "--bind", "127.0.0.1:0", "--document-id", "51".repeat(16), "--scope-id", "52".repeat(16),
]);
let browser;
try {
  const url = await new Promise((resolve, reject) => {
    relay.once("error", reject);
    relay.once("exit", code => reject(new Error(`Relay exited during startup (${code})`)));
    let log = "";
    relay.stdout.on("data", bytes => {
      log += bytes;
      const match = log.match(/ARCANINE_RELAY_LISTENING (\S+)\s/);
      if (match) resolve(match[1]);
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  browser = await playwright[engine].launch({ headless: true });
  const page = await browser.newPage({ viewport: { width: 1540, height: 840 } });
  page.setDefaultTimeout(8000);
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.goto(`http://127.0.0.1:${server.address().port}/?relay=${encodeURIComponent(url)}`);
  const a = '[data-studio-pane="replica-a"]';
  const b = '[data-studio-pane="replica-b"]';
  await page.waitForSelector(b + " [data-arca-participant]");
  await page.waitForFunction(() => window.__ARCA_DEMO__?.isConverged());
  const { editableParagraphTextId: textIdHex } = await page.evaluate(() => window.__ARCA_DEMO__.getSeededIds());
  const target = ` [data-arca-text-id="${textIdHex}"]`;
  const before = await page.evaluate(() => window.__ARCA_DEMO__.getStateHashes());

  // Two actual thin sessions, one with an agent profile, join the studio's two embedded sessions.
  await page.evaluate(async ({ url, textIdHex }) => {
    const { ArcaThinClient, ArcaPresenceController } = await import("@arca9/collab/client");
    const profiles = [
      { kind: "human", name: "Mia", color: "#045FC7" },
      { kind: "agent", name: "Iris", color: "#BF3548" },
    ];
    window.peers = await Promise.all(profiles.map(async profile => {
      const client = new ArcaThinClient({ documentIdHex: "51".repeat(16), scopeIdHex: "52".repeat(16) });
      await client.connect(url);
      const controller = new ArcaPresenceController(client, profile);
      controller.setSelection({ textIdHex, startScalar: 5, endScalar: 16 });
      return { client, controller };
    }));
  }, { url, textIdHex });
  await page.locator(a + target).evaluate(editor => {
    editor.focus();
    const node = editor.querySelector("[data-arca-rich-content]").firstChild;
    window.getSelection().setBaseAndExtent(node, 16, node, 16);
  });
  const labels = b + " [data-arca-presence-label]";
  await page.waitForFunction(selector => {
    const rects = [...document.querySelectorAll(selector)].map(el => el.getBoundingClientRect());
    return rects.length === 3 && rects.every((r, i) => r.height > 0 && rects.slice(i + 1).every(other =>
      r.right <= other.left || other.right <= r.left || r.bottom <= other.top || other.bottom <= r.top));
  }, labels);
  assert.equal(await page.locator(b + " [data-arca-presence-selection] > div").count(), 2);
  assert.deepEqual(await page.evaluate(() => window.__ARCA_DEMO__.getStateHashes()), before);
  assert.equal(await page.locator(a + target).evaluate(el => el === document.activeElement), true);

  // Concurrent writes ahead of all three cursors include astral text. Verify the remote
  // range against a fresh native DOM Range, including after line wrapping changes.
  await page.evaluate(async textIdHex => {
    await Promise.all(window.peers.map(({ client }, i) => client.executeStep({
      kind: "insertText", textIdHex, scalarIndex: 0, text: i ? "🚀 " : "🧭 ",
    })));
  }, textIdHex);
  await page.waitForFunction(sel => window.__ARCA_DEMO__.isConverged() &&
    ["🚀", "🧭"].every(emoji => document.querySelector(sel).textContent.includes(emoji)), b + target);
  const iris = b + ' [data-arca-presence-peer][data-arca-kind="agent"]';
  const matchesCaret = async (end, selector = iris) => {
    await page.waitForFunction(({ target, selector, end }) => {
      const node = document.querySelector(target + " [data-arca-rich-content]").firstChild;
      const expected = document.createRange();
      expected.setStart(node, end);
      expected.collapse(true);
      const rect = expected.getBoundingClientRect();
      const actual = document.querySelector(selector + " [data-arca-presence-caret]")?.getBoundingClientRect();
      return actual && Math.abs(rect.top - actual.top) < 1 && Math.abs(rect.left - actual.left) < 1;
    }, { target: b + target, selector, end });
  };
  await matchesCaret(22);
  await page.evaluate(textIdHex => {
    window.peers[1].controller.setSelection({ textIdHex, startScalar: 5, endScalar: 72 });
  }, textIdHex);
  await matchesCaret(74);
  await page.setViewportSize({ width: 1080, height: 740 });
  await matchesCaret(74);
  assert.ok(await page.locator(iris + " [data-arca-presence-selection] > div").count() > 1);
  assert.equal(await page.locator(a + target).evaluate(el => el === document.activeElement), true);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.waitForFunction(selector =>
    getComputedStyle(document.querySelector(selector)).transitionDuration === "0s",
    iris + " [data-arca-presence-label]");
  await page.waitForFunction(selector =>
    getComputedStyle(document.querySelector(selector)).opacity === "0",
    iris + " [data-arca-presence-label]");
  assert.equal(await page.locator(iris + " [data-arca-presence-caret]").isVisible(), true);

  const scroller = b + " [data-arca-document-view]";
  await page.locator(scroller).evaluate(el => {
    el.style.height = "144px";
    el.style.overflow = "auto";
  });
  const follow = page.locator(b + ' [data-arca-participant][data-arca-kind="agent"] button');
  // Explicit focus works even on platforms where clicking a button doesn't focus it.
  await follow.focus();
  await follow.press("Enter");
  assert.equal(await follow.getAttribute("aria-pressed"), "true");
  const lastText = await page.locator(b + " [data-arca-rich-editor]").last().getAttribute("data-arca-text-id");
  await page.evaluate(textIdHex => {
    window.peers[1].controller.setSelection({ textIdHex, startScalar: 4, endScalar: 4 });
  }, lastText);
  await page.waitForFunction(selector => document.querySelector(selector).scrollTop > 144, scroller);
  // A bounding box alone does not detect clipping by an intermediate layer.
  for (const attribute of ["caret", "label"]) {
    const selector = iris + ` [data-arca-presence-${attribute}]`;
    await page.waitForSelector(selector, { state: "visible" });
    await page.waitForFunction(selector => new Promise(resolve => {
      const observer = new IntersectionObserver(([entry]) => {
        observer.disconnect();
        resolve(entry.intersectionRatio > 0.95);
      });
      observer.observe(document.querySelector(selector));
    }), selector);
  }
  assert.equal(await follow.evaluate(el => el === document.activeElement), true);
  await follow.click();
  assert.equal(await follow.getAttribute("aria-pressed"), "false");
  await page.evaluate(() => window.peers.forEach(({ controller }) => controller.dispose()));
  await page.waitForSelector(iris, { state: "detached" });
  await page.evaluate(() => window.peers.forEach(({ client }) => client.disconnect()));
  assert.deepEqual(errors, []);
  console.log(`Live collaborative presence passed in ${engine} with two embedded and two thin sessions.`);
} finally {
  await browser?.close();
  server.close();
  relay.kill();
}
