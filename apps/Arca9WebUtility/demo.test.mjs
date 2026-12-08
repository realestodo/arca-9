import assert from "node:assert/strict";
import { readFileSync, symlinkSync, unlinkSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import test, { after, describe } from "node:test";
import { fileURLToPath } from "node:url";

import {
  IRRUMPE_GALLERY_MANIFEST,
  IRRUMPE_MENTION_CARD_MANIFEST,
  SEEDED_OFFICIAL_TYPES,
  createIrrumpeCustomRegistry,
  seedBlockLibraryStudio,
} from "./seed_document.mjs";
import { createWebDemoServer } from "./server.mjs";

const reactRequire = createRequire(
  new URL("../../connectors/react/package.json", import.meta.url),
);
const { JSDOM } = reactRequire("jsdom");
const React = reactRequire("react");
const { act, createElement } = React;
const { createRoot } = reactRequire("react-dom/client");
const collab = reactRequire("@arca9/collab");
const arcaReact = reactRequire("../../connectors/react/dist/index.js");

const {
  ArcaReactStore,
  ArcaBlockLocalState,
  ArcaBlockRendererRegistry,
  ArcaDocumentView,
  OFFICIAL_BLOCK_TYPE_IDS,
  createArcaEmbeddedBlockDataSource,
} = arcaReact;

globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const dom = new JSDOM("<!doctype html><html><body></body></html>");
globalThis.window = dom.window;
globalThis.document = dom.window.document;
globalThis.HTMLElement = dom.window.HTMLElement;
globalThis.HTMLTextAreaElement = dom.window.HTMLTextAreaElement;
globalThis.HTMLInputElement = dom.window.HTMLInputElement;
globalThis.CompositionEvent = dom.window.CompositionEvent;
globalThis.KeyboardEvent = dom.window.KeyboardEvent;
globalThis.MouseEvent = dom.window.MouseEvent;
globalThis.Event = dom.window.Event;

after(() => {
  dom.window.close();
});

function idHex(seed) {
  return seed.toString(16).padStart(32, "0");
}

function mountDom() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  return {
    container,
    root,
    async unmount() {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    },
  };
}

function collectAllComponents(store) {
  const visited = new Map();
  const queue = [...store.rootChildren()];
  while (queue.length > 0) {
    const id = queue.shift();
    if (!id || visited.has(id)) {
      continue;
    }
    const comp = store.readComponent(id);
    visited.set(id, comp);
    for (const slotView of comp.slots) {
      for (const childId of slotView.childrenIdHex) {
        if (!visited.has(childId)) {
          queue.push(childId);
        }
      }
    }
  }
  return visited;
}

function wireTwoReplicaSync(storeA, storeB) {
  let syncing = false;
  const syncFrom = (source, target) => {
    if (syncing) {
      return;
    }
    syncing = true;
    try {
      const pending = source.drainOutboundChanges();
      for (const change of pending) {
        target.applyChange(change);
      }
    } finally {
      syncing = false;
    }
  };
  const unsubA = storeA.subscribeOutboundChanges(() => syncFrom(storeA, storeB));
  const unsubB = storeB.subscribeOutboundChanges(() => syncFrom(storeB, storeA));
  return {
    flush() {
      syncFrom(storeA, storeB);
      syncFrom(storeB, storeA);
    },
    dispose() {
      unsubA();
      unsubB();
    },
  };
}

async function startTestServer() {
  const server = createWebDemoServer({ host: "127.0.0.1", port: 0 });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const address = server.address();
  const baseUrl = `http://127.0.0.1:${address.port}`;
  return {
    server,
    baseUrl,
    async close() {
      await new Promise((resolve, reject) => {
        server.close((err) => (err ? reject(err) : resolve()));
      });
    },
  };
}

describe("RBL3 Arca9WebUtility HTTP Server & Security", () => {
  test("serves all required demo, vendor, collab, and react routes with exact MIME types and blocks path traversal", async () => {
    const srv = await startTestServer();
    try {
      const okRoutes = [
        { path: "/", mimePrefix: "text/html" },
        { path: "/app.mjs", mimePrefix: "text/javascript" },
        { path: "/seed_document.mjs", mimePrefix: "text/javascript" },
        { path: "/assets/app-icon.png", mimePrefix: "image/png" },
        { path: "/vendor/react.mjs", mimePrefix: "text/javascript" },
        { path: "/vendor/react-dom.mjs", mimePrefix: "text/javascript" },
        { path: "/vendor/react-dom-client.mjs", mimePrefix: "text/javascript" },
        { path: "/vendor/scheduler.mjs", mimePrefix: "text/javascript" },
        { path: "/pkg/collab/browser.bundle.mjs", mimePrefix: "text/javascript" },
        { path: "/pkg/collab/client.bundle.mjs", mimePrefix: "text/javascript" },
        { path: "/pkg/collab/collab_wasm_bg.wasm", mimePrefix: "application/wasm" },
        { path: "/pkg/react/blocks.bundle.mjs", mimePrefix: "text/javascript" },
        { path: "/pkg/react/browser.mjs", mimePrefix: "text/javascript" },
        { path: "/pkg/react/blocks/index.mjs", mimePrefix: "text/javascript" },
      ];

      for (const route of okRoutes) {
        const res = await fetch(`${srv.baseUrl}${route.path}`);
        assert.equal(
          res.status,
          200,
          `Expected 200 for ${route.path}, got ${res.status}`,
        );
        const contentType = res.headers.get("content-type") ?? "";
        assert.ok(
          contentType.toLowerCase().startsWith(route.mimePrefix),
          `Expected Content-Type starting with ${route.mimePrefix} for ${route.path}, got ${contentType}`,
        );
        const bytes = new Uint8Array(await res.arrayBuffer());
        assert.ok(bytes.byteLength > 0, `Expected non-empty body for ${route.path}`);

        if (route.path.endsWith(".wasm")) {
          // WebAssembly binary magic header: 0x00 0x61 0x73 0x6d ("\0asm")
          assert.deepEqual(Array.from(bytes.slice(0, 4)), [0x00, 0x61, 0x73, 0x6d]);
        }
        if (route.path.endsWith(".png")) {
          // PNG binary magic header: 89 50 4E 47 0D 0A 1A 0A
          assert.deepEqual(
            Array.from(bytes.slice(0, 8)),
            [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
          );
        }
        if (route.path === "/") {
          const html = new TextDecoder().decode(bytes);
          assert.match(html, /<title>Arca-9 Web Utility<\/title>/);
          assert.match(
            html,
            /<link\s+rel="icon"\s+type="image\/png"\s+href="\/assets\/app-icon\.png"\s*\/>/i,
          );
          assert.match(html, /<script\s+type="importmap">/i);
          for (const bareSpecifier of [
            '"react"',
            '"react-dom"',
            '"react-dom/client"',
            '"@arca9/collab/browser"',
            '"@arca9/collab/client"',
            '"@arca9/react"',
            '"@arca9/react/blocks"',
          ]) {
            assert.ok(
              html.includes(bareSpecifier),
              `importmap must map ${bareSpecifier}`,
            );
          }
          assert.doesNotMatch(
            html,
            /https?:\/\/|unpkg\.com|esm\.sh|jsdelivr\.net|cdnjs\./i,
            "index.html must contain zero external CDN links",
          );
        }
      }

      const blockedPaths = [
        "/../package.json",
        "/%2e%2e/package.json",
        "/pkg/collab/../../runtime/Cargo.toml",
        "/pkg/collab/%2e%2e/%2e%2e/runtime/Cargo.toml",
        "/pkg/react/../../briefs/30-11-2026-react-block-library.md",
        "/app.mjs%00.txt",
        "/does-not-exist.mjs",
      ];
      for (const badPath of blockedPaths) {
        const res = await fetch(`${srv.baseUrl}${badPath}`);
        assert.ok(
          res.status === 403 || res.status === 404,
          `Expected 403 or 404 for ${badPath}, got ${res.status}`,
        );
      }
    } finally {
      await srv.close();
    }
  });

  test("vendor ESM shims are syntax-clean, contain zero unshimmed require( leaks, and export React + createRoot cleanly", async () => {
    const srv = await startTestServer();
    try {
      const vendorSources = new Map();
      for (const path of [
        "/vendor/scheduler.mjs",
        "/vendor/react.mjs",
        "/vendor/react-dom.mjs",
        "/vendor/react-dom-client.mjs",
      ]) {
        const res = await fetch(`${srv.baseUrl}${path}`);
        assert.equal(res.status, 200);
        const code = await res.text();
        assert.doesNotMatch(
          code,
          /\brequire\s*\(/,
          `${path} must not leak any unshimmed require( call`,
        );
        vendorSources.set(path, code);
      }

      // Verify essential named exports are declared in /vendor/react.mjs and /vendor/react-dom-client.mjs
      const reactCode = vendorSources.get("/vendor/react.mjs");
      for (const symbol of [
        "createElement",
        "useState",
        "useEffect",
        "useRef",
        "useMemo",
        "useCallback",
        "useContext",
        "createContext",
        "useLayoutEffect",
        "useSyncExternalStore",
        "memo",
        "Fragment",
      ]) {
        assert.ok(
          new RegExp(`\\bexport\\s+(?:const|let|var|function)\\s+${symbol}\\b|\\bexport\\s*\\{[^}]*\\b${symbol}\\b`).test(
            reactCode,
          ),
          `/vendor/react.mjs must export ${symbol}`,
        );
      }
      assert.match(reactCode, /\bexport\s+default\b/);

      const reactDomClientCode = vendorSources.get("/vendor/react-dom-client.mjs");
      assert.ok(
        /\bexport\s+(?:const|let|var|function)\s+createRoot\b|\bexport\s*\{[^}]*\bcreateRoot\b/.test(
          reactDomClientCode,
        ),
        "/vendor/react-dom-client.mjs must export createRoot",
      );

      // Verify every vendor shim compiles cleanly as valid JS module body when import/export lines are stripped
      for (const [path, code] of vendorSources.entries()) {
        const execBody = code
          .replace(/^import\s+[^;]+;\s*$/gm, "")
          .replace(/^export\s+default\s+/gm, "const __default_export = ")
          .replace(/^export\s+const\s+/gm, "const ")
          .replace(/^export\s*\{[\s\S]*?\};?\s*$/gm, "");
        assert.doesNotThrow(
          () =>
            new Function(
              "__vendor_scheduler",
              "__vendor_react",
              "__vendor_react_dom",
              execBody,
            ),
          `${path} must be syntax-clean JavaScript`,
        );
      }

      // Execute the vendor ESM dependency graph in order to verify zero runtime exceptions
      const runModule = (code, deps) => {
        const execBody = code
          .replace(/^import\s+[^;]+;\s*$/gm, "")
          .replace(/^export\s+default\s+/gm, "const __default_export = ")
          .replace(/^export\s+const\s+/gm, "const ")
          .replace(/^export\s*\{[\s\S]*?\};?\s*$/gm, "");
        const fn = new Function(
          "__vendor_scheduler",
          "__vendor_react",
          "__vendor_react_dom",
          "process",
          "global",
          "Buffer",
          `${execBody}\nreturn __default_export;`,
        );
        return fn(deps.scheduler, deps.react, deps.reactDom, undefined, undefined, undefined);
      };

      const schedulerMod = runModule(vendorSources.get("/vendor/scheduler.mjs"), {});
      assert.equal(typeof schedulerMod.unstable_scheduleCallback, "function");

      const reactMod = runModule(vendorSources.get("/vendor/react.mjs"), {});
      assert.equal(typeof reactMod.createElement, "function");
      assert.equal(typeof reactMod.useSyncExternalStore, "function");
      assert.equal(typeof reactMod.memo, "function");

      const reactDomMod = runModule(vendorSources.get("/vendor/react-dom.mjs"), {
        react: reactMod,
      });
      assert.equal(typeof reactDomMod.createPortal, "function");

      const reactDomClientMod = runModule(
        vendorSources.get("/vendor/react-dom-client.mjs"),
        {
          scheduler: schedulerMod,
          react: reactMod,
          reactDom: reactDomMod,
        },
      );
      assert.equal(typeof reactDomClientMod.createRoot, "function");
    } finally {
      await srv.close();
    }
  });

  test("browser ESM files (seed_document.mjs and app.mjs) have zero node:* imports, zero external CDN URLs, and debounce ConvergencePill stateHashHex outside render", () => {
    for (const rel of ["./seed_document.mjs", "./app.mjs"]) {
      const src = readFileSync(new URL(rel, import.meta.url), "utf8");
      assert.doesNotMatch(src, /["']node:/, `${rel} must contain zero node:* imports`);
      assert.doesNotMatch(
        src,
        /unpkg\.com|esm\.sh|jsdelivr\.net|cdnjs\./i,
        `${rel} must contain zero external CDN links`,
      );
    }

    const appSrc = readFileSync(new URL("./app.mjs", import.meta.url), "utf8");
    const pillStart = appSrc.indexOf("function ConvergencePill(");
    const pillEnd = appSrc.indexOf("function HistoryControls(");
    assert.ok(pillStart >= 0 && pillEnd > pillStart, "ConvergencePill must exist in app.mjs");
    const pillBody = appSrc.slice(pillStart, pillEnd);
    const effectIdx = pillBody.indexOf("useEffect(");
    const returnIdx = pillBody.indexOf("return createElement(");
    assert.ok(effectIdx >= 0 && returnIdx > effectIdx, "ConvergencePill must compute hashes in useEffect");
    assert.doesNotMatch(
      pillBody.slice(0, effectIdx),
      /\.stateHashHex\s*\(/,
      "ConvergencePill must not call stateHashHex() synchronously before useEffect during render",
    );
    assert.doesNotMatch(
      pillBody.slice(returnIdx),
      /\.stateHashHex\s*\(/,
      "ConvergencePill must not call stateHashHex() synchronously inside JSX render",
    );
    assert.match(
      pillBody,
      /setTimeout\s*\(/,
      "ConvergencePill must debounce convergence hashing after typing pauses",
    );
    assert.match(
      pillBody,
      /clearTimeout\s*\(/,
      "ConvergencePill must clean up pending debounce timers",
    );
    // window.__ARCA_DEMO__ keeps synchronous on-demand getStateHashes() and isConverged()
    assert.match(appSrc, /getStateHashes\s*\(\)\s*\{[\s\S]*?storeA\.stateHashHex\(\)[\s\S]*?storeB\.stateHashHex\(\)/);
    assert.match(appSrc, /isConverged\s*\(\)\s*\{[\s\S]*?storeA\.stateHashHex\(\)\s*===\s*runtime\.storeB\.stateHashHex\(\)/);
  });

  test("M6 & M7: blocks symlink escape outside allowed dist roots and serves local /assets/architecture-diagram.svg without dead external media URLs", async () => {
    const demoDir = path.dirname(fileURLToPath(import.meta.url));
    const reactDistDir = path.resolve(demoDir, "..", "..", "connectors", "react", "dist");
    const outsideTarget = path.join(demoDir, "server.mjs");
    const escapeLink = path.join(reactDistDir, "_rbl4_symlink_escape_test.mjs");

    const srv = await startTestServer();
    try {
      // M7: local SVG asset served cleanly with 200 image/svg+xml
      const svgRes = await fetch(`${srv.baseUrl}/assets/architecture-diagram.svg`);
      assert.equal(svgRes.status, 200, "Expected 200 for /assets/architecture-diagram.svg");
      assert.ok(
        (svgRes.headers.get("content-type") ?? "").toLowerCase().startsWith("image/svg+xml"),
        "Expected image/svg+xml for /assets/architecture-diagram.svg",
      );
      const svgBody = await svgRes.text();
      assert.match(svgBody, /<svg\b/i);

      // M7 & M3: seed_document.mjs must use Arca-9 branding and must not seed dead external media URLs
      const seedSrc = readFileSync(path.join(demoDir, "seed_document.mjs"), "utf8");
      assert.doesNotMatch(
        seedSrc,
        /ArcaNine|arcanine\.dev/i,
        "seed_document.mjs must not contain residual ArcaNine branding or arcanine.dev URLs",
      );
      assert.doesNotMatch(
        seedSrc,
        /https:\/\/(?:arcanine|arca9)\.dev\/(?:assets|media|specs|embed)\//i,
        "seed_document.mjs must not seed dead external media URLs",
      );
      assert.doesNotMatch(
        svgBody,
        /ArcaNine/i,
        "architecture-diagram.svg must use Arca-9 branding",
      );

      // M6: symlink inside dist/ pointing outside dist/ must be rejected with 403/404
      symlinkSync(outsideTarget, escapeLink);
      try {
        const escapeRes = await fetch(`${srv.baseUrl}/pkg/react/_rbl4_symlink_escape_test.mjs`);
        assert.ok(
          escapeRes.status === 403 || escapeRes.status === 404,
          `Symlink escape must be rejected with 403/404, got ${escapeRes.status}`,
        );
      } finally {
        try {
          unlinkSync(escapeLink);
        } catch {
          // Ignore if already removed
        }
      }
    } finally {
      await srv.close();
    }
  });
});

describe("RBL3 Live Two-Replica WASM Convergence & <ArcaDocumentView /> E2E", () => {
  test("seeds all 24 official + 2 custom 131 Irrumpe blocks, converges Replica A & B, renders in jsdom, and verifies live edits + local-only details toggle", async () => {
    assert.equal(SEEDED_OFFICIAL_TYPES.length, 24);
    assert.deepEqual([...SEEDED_OFFICIAL_TYPES].sort(), [...OFFICIAL_BLOCK_TYPE_IDS].sort());
    assert.equal(IRRUMPE_GALLERY_MANIFEST.type_id, "irrumpe.gallery");
    assert.equal(IRRUMPE_MENTION_CARD_MANIFEST.type_id, "irrumpe.mention-card");
    assert.ok(
      IRRUMPE_MENTION_CARD_MANIFEST.slots &&
        Object.keys(IRRUMPE_MENTION_CARD_MANIFEST.slots).length > 0,
      "irrumpe.mention-card@1 must declare a recursive child slot",
    );

    const documentIdHex = idHex(0x51);
    const scopeIdHex = idHex(0x52);
    const storeA = ArcaReactStore.create({
      documentIdHex,
      scopeIdHex,
      actorIdHex: idHex(0x11),
    });
    const storeB = ArcaReactStore.create({
      documentIdHex,
      scopeIdHex,
      actorIdHex: idHex(0x22),
    });

    const sync = wireTwoReplicaSync(storeA, storeB);
    let dsA = null;
    let dsB = null;
    let mountA = null;
    let mountB = null;
    try {
      const seeded = seedBlockLibraryStudio(storeA, collab);
      sync.flush();

      // 1. Assert exact convergence and full 24 official + 2 custom 131 catalog coverage
      const expectStateHashHex = (hash, label) => {
        assert.equal(typeof hash, "string", `${label} stateHashHex must be a string`);
        assert.match(hash, /^[0-9a-f]{64}$/, `${label} stateHashHex must be a 64-char hex digest`);
        return hash;
      };
      assert.equal(
        expectStateHashHex(storeA.stateHashHex(), "Replica A (seeded)"),
        expectStateHashHex(storeB.stateHashHex(), "Replica B (seeded)"),
        "Replica A and Replica B must converge to identical stateHashHex after seeding",
      );

      const compsA = collectAllComponents(storeA);
      const compsB = collectAllComponents(storeB);
      assert.equal(compsA.size, compsB.size);

      const typesA = new Set([...compsA.values()].map((c) => c.definition.typeId));
      const typesB = new Set([...compsB.values()].map((c) => c.definition.typeId));

      for (const officialType of OFFICIAL_BLOCK_TYPE_IDS) {
        assert.ok(typesA.has(officialType), `Replica A missing official block ${officialType}`);
        assert.ok(typesB.has(officialType), `Replica B missing official block ${officialType}`);
      }
      for (const customType of ["irrumpe.gallery", "irrumpe.mention-card"]) {
        assert.ok(typesA.has(customType), `Replica A missing custom 131 block ${customType}`);
        assert.ok(typesB.has(customType), `Replica B missing custom 131 block ${customType}`);
      }

      // Verify irrumpe.mention-card@1 has nested recursive slot children
      const mentionCardComp = compsA.get(seeded.ids.mentionCardId);
      assert.ok(mentionCardComp, "Seeded mentionCardId must exist");
      const mentionCardNotes =
        mentionCardComp.slots.find((s) => s.slot === "notes")?.childrenIdHex ?? [];
      assert.ok(
        mentionCardNotes.length > 0,
        "irrumpe.mention-card@1 must have at least one nested block in its recursive slot",
      );

      // Verify all 14 marks and all 4 inline atoms are present in seeded text
      const marksTextView = storeA.readText(seeded.ids.marksTextId);
      const presentMarks = new Set(marksTextView.marks.map((m) => m.key));
      for (const markKey of [
        "core.bold",
        "core.italic",
        "core.underline",
        "core.strikethrough",
        "core.code",
        "core.kbd",
        "core.subscript",
        "core.superscript",
        "core.highlight",
        "core.color",
        "core.background-color",
        "core.font-size",
        "core.font-family",
        "core.link",
      ]) {
        assert.ok(presentMarks.has(markKey), `Seeded marks paragraph missing ${markKey}`);
      }

      const inlinesTextView = storeA.readText(seeded.ids.inlinesTextId);
      const presentInlines = new Set(inlinesTextView.inlines.map((i) => i.kind));
      for (const inlineKind of [
        "core.mention",
        "core.date",
        "core.inline-equation",
        "core.footnote-reference",
      ]) {
        assert.ok(presentInlines.has(inlineKind), `Seeded inlines paragraph missing ${inlineKind}`);
      }

      // 2. Mount both replicas in jsdom with custom Irrumpe registry + independent localState
      const registry = createIrrumpeCustomRegistry(ArcaBlockRendererRegistry.standard, React);
      const localStateA = new ArcaBlockLocalState();
      const localStateB = new ArcaBlockLocalState();
      localStateA.setDetailsOpen(seeded.ids.detailsId, true);

      dsA = createArcaEmbeddedBlockDataSource(storeA);
      dsB = createArcaEmbeddedBlockDataSource(storeB);

      const activatedActions = [];
      const actions = {
        onSelectHeading: (id) => activatedActions.push(["heading", id]),
        onActivateLink: (url) => activatedActions.push(["link", url]),
        onActivateMention: (ref, label) => activatedActions.push(["mention", ref, label]),
        onActivateFootnote: (id) => activatedActions.push(["footnote", id]),
        onOpenMedia: (id, url) => activatedActions.push(["media", id, url]),
        resolveBlobURL: (_sha256, mediaType) =>
          mediaType === "image/svg+xml"
            ? "http://127.0.0.1:4173/assets/architecture-diagram.svg"
            : null,
      };

      mountA = mountDom();
      mountB = mountDom();
      await act(async () => {
        mountA.root.render(
          createElement(ArcaDocumentView, {
            dataSource: dsA,
            registry,
            localState: localStateA,
            isEditable: true,
            actions,
          }),
        );
        mountB.root.render(
          createElement(ArcaDocumentView, {
            dataSource: dsB,
            registry,
            localState: localStateB,
            isEditable: false,
            actions,
          }),
        );
      });

      // Verify custom 131 blocks rendered cleanly (zero fallback blocks)
      assert.equal(
        mountA.container.querySelectorAll('[data-arca-block-fallback="true"]').length,
        0,
        "Replica A must render zero unknown fallback blocks",
      );
      assert.equal(
        mountB.container.querySelectorAll('[data-arca-block-fallback="true"]').length,
        0,
        "Replica B must render zero unknown fallback blocks",
      );
      assert.ok(
        mountA.container.querySelector('[data-arca-block-type="irrumpe.gallery"]'),
        "Replica A must render irrumpe.gallery@1",
      );
      const mentionCardEl = mountA.container.querySelector(
        '[data-arca-block-type="irrumpe.mention-card"]',
      );
      assert.ok(mentionCardEl, "Replica A must render irrumpe.mention-card@1");
      assert.ok(
        mentionCardEl.querySelector('[data-arca-slot="notes"] [data-arca-block-type="core.paragraph"]'),
        "irrumpe.mention-card@1 must render its nested recursive slot child",
      );

      // Verify chart-view renders positive, zero, and negative bars
      assert.ok(
        mountB.container.querySelector('[data-arca-chart-bar-zero="true"]'),
        "Chart view must include a zero-value bar",
      );
      assert.ok(
        mountB.container.querySelector('[data-arca-chart-bar-negative="true"]'),
        "Chart view must include a negative-value bar",
      );
      assert.ok(
        mountB.container.querySelector('[data-arca-chart-sign="positive"]'),
        "Chart view must include a positive-value bar",
      );

      // Verify Excalidraw SVG rendered
      assert.ok(
        mountB.container.querySelector('[data-arca-excalidraw="true"] svg'),
        "Excalidraw block must render an SVG canvas",
      );

      // Verify M7: core.image resolves to local SVG asset and video/audio use card-only metadata (0 dead external fetches)
      const imgEl = mountB.container.querySelector('[data-arca-image="true"]');
      assert.ok(imgEl, "core.image must render an <img> resolved via resolveBlobURL");
      assert.ok(
        imgEl.getAttribute("src")?.endsWith("/assets/architecture-diagram.svg"),
        `Expected local SVG src on core.image, got ${imgEl.getAttribute("src")}`,
      );
      assert.equal(
        mountB.container.querySelectorAll("video[src], audio[src]").length,
        0,
        "Demo video/audio blocks must use card-only metadata so live Chromium performs 0 dead media fetches",
      );

      // Verify M1-M3 merged table cell rendered with colSpan & rowSpan
      const mergedCell = mountB.container.querySelector(
        '[data-arca-table="true"] th[colspan="2"][rowspan="2"]',
      );
      assert.ok(mergedCell, "Document table must render merged 2x2 header cell");

      // 3. Local-only core.details toggle: 0 CRDT mutations & isolated per replica
      const hashBeforeDetails = expectStateHashHex(
        storeA.stateHashHex(),
        "Replica A (before details toggle)",
      );
      const detailsA = mountA.container.querySelector(
        `[data-arca-block-id="${seeded.ids.detailsId}"]`,
      );
      const detailsB = mountB.container.querySelector(
        `[data-arca-block-id="${seeded.ids.detailsId}"]`,
      );
      assert.equal(detailsA.getAttribute("data-arca-details-open"), "true");
      assert.equal(detailsB.getAttribute("data-arca-details-open"), "false");

      const detailsToggleA = detailsA.querySelector('[data-arca-details-toggle="true"]');
      await act(async () => {
        detailsToggleA.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      });
      assert.equal(detailsA.getAttribute("data-arca-details-open"), "false");
      assert.equal(detailsB.getAttribute("data-arca-details-open"), "false");
      assert.equal(
        expectStateHashHex(storeA.stateHashHex(), "Replica A (after details toggle)"),
        hashBeforeDetails,
        "Toggling core.details must emit 0 CRDT mutations",
      );
      assert.equal(
        expectStateHashHex(storeB.stateHashHex(), "Replica B (after details toggle)"),
        hashBeforeDetails,
        "Replica B hash must remain identical after local-only details toggle",
      );

      // 4. Live text edit on Replica A -> converges Replica B stateHashHex & DOM
      const editMarker = " [LIVE-SYNC-OK]";
      await act(async () => {
        const currentLen = [...storeA.readText(seeded.ids.editableParagraphTextId).visible].length;
        storeA.insertText(seeded.ids.editableParagraphTextId, currentLen, editMarker);
      });
      assert.equal(
        expectStateHashHex(storeA.stateHashHex(), "Replica A (after text edit)"),
        expectStateHashHex(storeB.stateHashHex(), "Replica B (after text edit)"),
        "Replica B must converge to identical stateHashHex after text edit on Replica A",
      );
      assert.ok(
        mountB.container.textContent.includes(editMarker),
        "Replica B DOM must reflect the live text edit from Replica A",
      );

      // 5. Live task checkbox toggle on Replica A -> converges Replica B stateHashHex & DOM
      const taskElA = mountA.container.querySelector(
        `[data-arca-block-id="${seeded.ids.firstTaskId}"]`,
      );
      const taskElB = mountB.container.querySelector(
        `[data-arca-block-id="${seeded.ids.firstTaskId}"]`,
      );
      assert.equal(taskElA.getAttribute("data-arca-task-checked"), "false");
      assert.equal(taskElB.getAttribute("data-arca-task-checked"), "false");

      const taskCheckboxA = taskElA.querySelector('[data-arca-task-checkbox="true"]');
      await act(async () => {
        taskCheckboxA.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      });
      assert.equal(
        expectStateHashHex(storeA.stateHashHex(), "Replica A (after task toggle)"),
        expectStateHashHex(storeB.stateHashHex(), "Replica B (after task toggle)"),
        "Replica B must converge to identical stateHashHex after task checkbox toggle",
      );
      assert.equal(taskElA.getAttribute("data-arca-task-checked"), "true");
      assert.equal(taskElB.getAttribute("data-arca-task-checked"), "true");

      // 6. Unstyled mode renders cleanly
      await act(async () => {
        mountB.root.render(
          createElement(ArcaDocumentView, {
            dataSource: dsB,
            registry,
            localState: localStateB,
            isEditable: false,
            unstyled: true,
            actions,
          }),
        );
      });
      assert.ok(
        mountB.container.querySelector('[data-arca-document-view="true"][data-arca-unstyled="true"]'),
        "Unstyled mode must set data-arca-unstyled=true",
      );
    } finally {
      if (mountA) await mountA.unmount();
      if (mountB) await mountB.unmount();
      dsA?.dispose();
      dsB?.dispose();
      sync.dispose();
      storeA.free();
      storeB.free();
    }
  });
});
