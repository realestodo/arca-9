import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test, { after, describe } from "node:test";
import { pathToFileURL } from "node:url";

import { JSDOM } from "jsdom";
import React, { Profiler, StrictMode, act, createElement } from "react";
import type { Root } from "react-dom/client";

import {
  Cbor,
  bytesToLowerHex,
  encodeCborValue,
  hexToFixedBytes,
  type CborValue,
  type CommentView,
  type ComponentView,
  type FieldView,
  type HostStepCommand,
  type InlineView,
  type MarkRangeView,
  type Patch,
  type PlacementTarget,
  type TextView,
} from "@arca9/collab/client";

import { ArcaReactStore } from "./index";
import {
  ArcaBlockLocalState,
  ArcaBlockNode,
  ArcaBlockRendererRegistry,
  ArcaBlockTextEditor,
  ArcaDocumentView,
  ArcaInMemoryBlockDataSource,
  ArcaRichTextView,
  DEFAULT_ARCA_BLOCK_THEME,
  applyUtf16SelectionToDom,
  arcaThemeStyleVariables,
  computeChartBarMetrics,
  computeExcalidrawElementBounds,
  computeExcalidrawViewport,
  createArcaEmbeddedBlockDataSource,
  createArcaThinBlockDataSource,
  createStandardArcaBlockRegistry,
  extractCanonicalTextFromDom,
  normalizeColumnGroupWeights,
  readDomSelectionUtf16,
  sanitizeCssColor,
  sortExcalidrawElements,
  splitArcaRichTextSegments,
  type ArcaBlockDataSource,
  type ArcaBlockNodeSnapshot,
  type ArcaExcalidrawElement,
  type ArcaTextNodeSnapshot,
  type ArcaThinPatchEventLike,
  type ArcaThinSnapshotLike,
  type ArcaThinStoreLike,
} from "./blocks";

(
  globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const dom = new JSDOM("<!doctype html><html><body></body></html>");
const globals = globalThis as typeof globalThis & {
  document: Document;
  HTMLElement: typeof HTMLElement;
  HTMLTextAreaElement: typeof HTMLTextAreaElement;
  CompositionEvent: typeof CompositionEvent;
  KeyboardEvent: typeof KeyboardEvent;
  Event: typeof Event;
  window: Window & typeof globalThis;
};
globals.window = dom.window as unknown as Window & typeof globalThis;
globals.document = dom.window.document;
globals.HTMLElement = dom.window.HTMLElement;
globals.HTMLTextAreaElement = dom.window.HTMLTextAreaElement;
globals.CompositionEvent = dom.window.CompositionEvent;
globals.KeyboardEvent = dom.window.KeyboardEvent;
globals.Event = dom.window.Event;

// Load react-dom/client AFTER window/document globals exist so React 19 detects DOM events cleanly.
const { createRoot } = require("react-dom/client") as typeof import("react-dom/client");

after(() => {
  dom.window.close();
});

function idHex(seed: number): string {
  return seed.toString(16).padStart(32, "0");
}

function runtimeIds(docSeed: number, scopeSeed: number, actorSeed: number) {
  return {
    documentIdHex: idHex(docSeed),
    scopeIdHex: idHex(scopeSeed),
    actorIdHex: idHex(actorSeed),
  };
}

function mount(): {
  container: HTMLDivElement;
  root: Root;
  unmount: () => Promise<void>;
} {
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

function valField(value: CborValue): FieldView {
  return { kind: "value", isSet: true, value };
}

function ownedTextField(textIdHex: string): FieldView {
  return { kind: "ownedText", textIdHex };
}

function refField(
  targetComponentIdHex: string,
  targetScopeIdHex = idHex(1),
): FieldView {
  return {
    kind: "reference",
    reference: { targetScopeIdHex, targetComponentIdHex },
  };
}

function mapField(
  entries: ReadonlyArray<readonly [string, CborValue]>,
): FieldView {
  return { kind: "map", entries: new Map(entries) };
}

function makeBlock(
  id: string,
  typeId: string,
  options?: {
    schemaVersion?: number;
    lifecycle?: ArcaBlockNodeSnapshot["lifecycle"];
    fields?: ReadonlyArray<readonly [string, FieldView]>;
    slots?: ReadonlyArray<readonly [string, readonly string[]]>;
  },
): ArcaBlockNodeSnapshot {
  return {
    id,
    typeId,
    schemaVersion: options?.schemaVersion ?? 1,
    lifecycle: options?.lifecycle ?? {
      state: "attached",
      target: { kind: "scopeRoot" },
      index: 0,
    },
    fields: new Map(options?.fields ?? []),
    slots: new Map(options?.slots ?? []),
  };
}

function makeText(
  id: string,
  visibleText: string,
  marks: readonly MarkRangeView[] = [],
  inlines: readonly InlineView[] = [],
): ArcaTextNodeSnapshot {
  return { id, visibleText, marks, inlines };
}

function encodeDatasetCellKeyHex(rowId: string, fieldId: string): string {
  return bytesToLowerHex(
    encodeCborValue(Cbor.array([Cbor.text(rowId), Cbor.text(fieldId)])),
  );
}

describe("RBL2 24/24 official catalog parity", () => {
  test("ArcaBlockRendererRegistry.standard registers every (type_id, schema_version) from component-registry-official.json", () => {
    const schemaPath = join(
      __dirname,
      "..",
      "..",
      "..",
      "schemas",
      "component-registry-official.json",
    );
    const schema = JSON.parse(readFileSync(schemaPath, "utf8")) as {
      definitions: Array<{ type_id: string; schema_version: number }>;
    };
    assert.equal(schema.definitions.length, 24);

    const standard = ArcaBlockRendererRegistry.standard;
    const fresh = createStandardArcaBlockRegistry();
    assert.equal(standard.registeredKeys().length, 24);
    assert.equal(fresh.registeredKeys().length, 24);

    for (const def of schema.definitions) {
      assert.equal(
        standard.hasExplicitRenderer(def.type_id, def.schema_version),
        true,
        `ArcaBlockRendererRegistry.standard must register ${def.type_id}@${def.schema_version}`,
      );
      assert.notEqual(
        standard.resolve(def.type_id, def.schema_version),
        standard.fallbackRenderer,
        `${def.type_id}@${def.schema_version} must not fall back to ArcaUnknownBlockFallback`,
      );
    }
  });
});

describe("RBL2 49-family golden rendering E2E", () => {
  test("renders all 49 families from catalog-parity-v1-goldens.json inside <ArcaDocumentView /> without errors", async () => {
    const goldensPath = join(
      __dirname,
      "..",
      "..",
      "..",
      "tests",
      "conformance",
      "vectors",
      "catalog-parity-v1-goldens.json",
    );
    const goldens = JSON.parse(readFileSync(goldensPath, "utf8")) as {
      families: Array<{
        id: string;
        category: string;
        subject: string;
        snapshot_blob_hex: string;
      }>;
    };
    assert.equal(goldens.families.length, 49);

    const mounted = mount();
    try {
      for (let i = 0; i < goldens.families.length; i += 1) {
        const family = goldens.families[i]!;
        const store = ArcaReactStore.fromSnapshot(
          hexToFixedBytes(family.snapshot_blob_hex),
          idHex(1000 + i),
        );
        const ds = createArcaEmbeddedBlockDataSource(store);
        try {
          await act(async () => {
            mounted.root.render(
              createElement(ArcaDocumentView, {
                dataSource: ds,
                isEditable: false,
              }),
            );
          });
          const docEl = mounted.container.querySelector(
            "[data-arca-document-view='true']",
          );
          assert.ok(docEl, `Family ${family.id} must mount ArcaDocumentView`);
          const rootChildren = ds.getRootChildren();
          if (rootChildren.length > 0) {
            const renderedBlocks = docEl.querySelectorAll("[data-arca-block-id]");
            assert.ok(
              renderedBlocks.length >= rootChildren.length,
              `Family ${family.id} should render at least ${rootChildren.length} blocks`,
            );
          }
          const badGeometryPattern = /\b(?:NaN|Infinity)\b/;
          for (const el of Array.from(docEl.querySelectorAll("*"))) {
            const styleAttr = el.getAttribute("style");
            if (styleAttr) {
              assert.equal(
                badGeometryPattern.test(styleAttr),
                false,
                `Family ${family.id} rendered invalid style value: ${styleAttr}`,
              );
            }
            for (const attrName of [
              "viewBox",
              "width",
              "height",
              "x",
              "y",
              "x1",
              "y1",
              "x2",
              "y2",
              "cx",
              "cy",
              "rx",
              "ry",
              "d",
              "points",
              "transform",
              "font-size",
              "stroke-width",
              "data-arca-column-weights",
            ]) {
              const val = el.getAttribute(attrName);
              if (val) {
                assert.equal(
                  badGeometryPattern.test(val),
                  false,
                  `Family ${family.id} rendered invalid ${attrName} attribute: ${val}`,
                );
              }
            }
          }
        } finally {
          ds.dispose();
          store.free();
        }
      }
    } finally {
      await mounted.unmount();
    }
  });
});

describe("RBL2 0-sibling-rerender isolation proof", () => {
  test("mutating block A field and text produces 0 re-renders on sibling block B and 0 root <ArcaDocumentView /> re-renders", async () => {
    const store = ArcaReactStore.create(runtimeIds(2001, 2002, 2003));
    const p1 = store.createParagraph(0);
    const p2 = store.createParagraph(1);
    const blockAId = p1.created.find((c) => c.kind === "component")!.idHex;
    const textAId = p1.created.find((c) => c.kind === "text")!.idHex;
    const blockBId = p2.created.find((c) => c.kind === "component")!.idHex;
    const textBId = p2.created.find((c) => c.kind === "text")!.idHex;
    store.insertText(textAId, 0, "Alpha");
    store.insertText(textBId, 0, "Beta");

    const ds = createArcaEmbeddedBlockDataSource(store);
    let blockARenders = 0;
    let blockBRenders = 0;
    let rootGetChildrenCalls = 0;
    let rootSubNotifs = 0;

    const origGetRootChildren = ds.getRootChildren.bind(ds);
    ds.getRootChildren = () => {
      rootGetChildrenCalls += 1;
      return origGetRootChildren();
    };
    const unsubRootSpy = ds.subscribeRootChildren(() => {
      rootSubNotifs += 1;
    });

    const baseParagraphRenderer = ArcaBlockRendererRegistry.standard.resolve(
      "core.paragraph",
      1,
    );
    const spyRegistry = ArcaBlockRendererRegistry.standard.clone();
    spyRegistry.register(
      "core.paragraph",
      (ctx) => {
        if (ctx.blockId === blockAId) {
          blockARenders += 1;
        } else if (ctx.blockId === blockBId) {
          blockBRenders += 1;
        }
        return baseParagraphRenderer(ctx);
      },
      1,
    );

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            registry: spyRegistry,
            isEditable: true,
          }),
        );
      });

      assert.equal(blockARenders, 1);
      assert.equal(blockBRenders, 1);
      const initialRootReads = rootGetChildrenCalls;

      // 1. Mutate block A's field
      await act(async () => {
        await ds.setBlockField(blockAId, "text_align", null, Cbor.text("center"));
      });
      assert.equal(blockARenders, 2, "Block A should re-render on its own field edit");
      assert.equal(blockBRenders, 1, "Sibling block B must have 0 re-renders");
      assert.equal(rootSubNotifs, 0, "Root subscription must fire 0 times");
      assert.equal(
        rootGetChildrenCalls,
        initialRootReads,
        "Root <ArcaDocumentView /> must have 0 re-renders on block A field edit",
      );

      // 2. Mutate block A's text
      await act(async () => {
        await ds.replaceTextUtf16Range(textAId, 5, 0, " updated");
      });
      assert.equal(blockBRenders, 1, "Sibling block B must have 0 re-renders on block A text edit");
      assert.equal(rootSubNotifs, 0, "Root subscription must fire 0 times on text edit");
      assert.equal(
        rootGetChildrenCalls,
        initialRootReads,
        "Root <ArcaDocumentView /> must have 0 re-renders on block A text edit",
      );
      assert.equal(mounted.container.querySelectorAll("textarea").length, 0);
      const editors = mounted.container.querySelectorAll<HTMLElement>(
        '[data-arca-rich-editor="true"]',
      );
      assert.equal(editors.length, 2);
      assert.equal(extractCanonicalTextFromDom(editors[0]!), "Alpha updated");
      assert.equal(extractCanonicalTextFromDom(editors[1]!), "Beta");
    } finally {
      unsubRootSpy();
      await mounted.unmount();
      ds.dispose();
      store.free();
    }
  });
});

describe("RBL2 Unicode-scalar rich text, 14 marks, 4 U+FFFC inlines, and URL allowlist", () => {
  test("slices surrogate-pair emoji safely, renders all 14 marks & 4 inlines, and blocks javascript:/file:/data: links", async () => {
    // Visible text scalar layout:
    // 0:'H' 1:'i' 2:' ' 3:'🚀' 4:' ' 5:'w' 6:'o' 7:'r' 8:'l' 9:'d' 10:U+FFFC 11:U+FFFC 12:U+FFFC 13:U+FFFC
    const textId = idHex(3001);
    const fnBlockId = idHex(3002);
    const visible = "Hi 🚀 world\uFFFC\uFFFC\uFFFC\uFFFC";

    const marks: MarkRangeView[] = [
      { key: "core.bold", start: 0, end: 4, value: Cbor.bool(true) },
      { key: "italic", start: 3, end: 6, value: Cbor.bool(true) },
      { key: "core.underline", start: 0, end: 2, value: Cbor.bool(true) },
      { key: "strikethrough", start: 5, end: 10, value: Cbor.bool(true) },
      { key: "core.code", start: 5, end: 7, value: Cbor.bool(true) },
      { key: "superscript", start: 7, end: 8, value: Cbor.bool(true) },
      { key: "subscript", start: 8, end: 9, value: Cbor.bool(true) },
      { key: "kbd", start: 9, end: 10, value: Cbor.bool(true) },
      { key: "core.highlight", start: 0, end: 4, value: Cbor.bool(true) },
      { key: "core.color", start: 0, end: 4, value: Cbor.text("#cc3300") },
      { key: "background", start: 5, end: 10, value: Cbor.text("#eef2ff") },
      { key: "font_size", start: 0, end: 4, value: Cbor.text("18px") },
      {
        key: "core.link",
        start: 0,
        end: 2,
        value: Cbor.text("https://arcanine.dev/docs"),
      },
      // Dangerous link MUST be rejected by allowlist!
      {
        key: "link",
        start: 5,
        end: 10,
        value: Cbor.text("javascript:alert(1)"),
      },
      { key: "comment", start: 3, end: 4, value: Cbor.text("c-1") },
    ];

    const inlines: InlineView[] = [
      {
        index: 10,
        kind: "core.mention",
        value: Cbor.map([
          [Cbor.text("ref"), Cbor.text("user:ada")],
          [Cbor.text("label"), Cbor.text("Ada Lovelace")],
        ]),
      },
      {
        index: 11,
        kind: "core.date",
        value: Cbor.map([[Cbor.text("value"), Cbor.text("2026-11-30")]]),
      },
      {
        index: 12,
        kind: "core.inline-equation",
        value: Cbor.map([[Cbor.text("tex"), Cbor.text("E=mc^2")]]),
      },
      {
        index: 13,
        kind: "core.footnote-reference",
        value: Cbor.map([[Cbor.text("identifier"), Cbor.text("note-alpha")]]),
      },
    ];

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [fnBlockId],
      blocks: [
        makeBlock(fnBlockId, "core.footnote-definition", {
          fields: [["identifier", valField(Cbor.text("note-alpha"))]],
        }),
      ],
      texts: [makeText(textId, visible, marks, inlines)],
    });

    const segments = splitArcaRichTextSegments(
      ds.getText(textId)!,
      ds.getFootnoteIndex(),
    );
    // Verify surrogate pair "🚀" is intact in text segments (no lone surrogates!)
    const joinedText = segments
      .filter((s) => s.kind === "text")
      .map((s) => s.text)
      .join("");
    assert.equal(joinedText, "Hi 🚀 world");
    for (const seg of segments) {
      if (seg.kind === "text") {
        assert.equal(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/.test(seg.text), false);
      }
    }

    const activatedMentions: Array<readonly [string, string | null]> = [];
    const activatedFootnotes: string[] = [];

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaRichTextView, {
            textId,
            dataSource: ds,
            actions: {
              onActivateMention: (ref, label) => {
                activatedMentions.push([ref, label]);
              },
              onActivateFootnote: (identifier) => {
                activatedFootnotes.push(identifier);
              },
            },
          }),
        );
      });

      const el = mounted.container;
      assert.ok(el.querySelector("strong"), "Must render <strong>");
      assert.ok(el.querySelector("em"), "Must render <em>");
      assert.ok(el.querySelector("u"), "Must render <u>");
      assert.ok(el.querySelector("s"), "Must render <s>");
      assert.ok(el.querySelector("code"), "Must render <code>");
      assert.ok(el.querySelector("sup"), "Must render <sup>");
      assert.ok(el.querySelector("sub"), "Must render <sub>");
      assert.ok(el.querySelector("kbd"), "Must render <kbd>");
      assert.ok(el.querySelector("mark"), "Must render <mark>");
      assert.ok(el.querySelector("[data-arca-mark-comment]"), "Must render comment mark");

      const anchors = Array.from(el.querySelectorAll("a"));
      assert.equal(anchors.length, 1, "Only safe https link should render as <a>");
      assert.equal(anchors[0]!.getAttribute("href"), "https://arcanine.dev/docs");
      assert.equal(anchors[0]!.getAttribute("rel"), "noopener noreferrer");
      assert.equal(el.innerHTML.includes("javascript:"), false);

      const mentionBtn = el.querySelector(
        "button[data-arca-inline='core.mention']",
      ) as HTMLButtonElement | null;
      assert.ok(mentionBtn);
      assert.ok(mentionBtn.textContent?.includes("Ada Lovelace"));

      const dateEl = el.querySelector("[data-arca-inline='core.date']");
      assert.ok(dateEl);
      assert.ok(dateEl.textContent?.includes("2026-11-30"));

      const eqEl = el.querySelector("[data-arca-inline='core.inline-equation']");
      assert.ok(eqEl);
      assert.ok(eqEl.textContent?.includes("E=mc^2"));

      const fnBtn = el.querySelector(
        "button[data-arca-inline='core.footnote-reference']",
      ) as HTMLButtonElement | null;
      assert.ok(fnBtn);
      assert.equal(fnBtn.textContent, "[1]");

      await act(async () => {
        mentionBtn.click();
        fnBtn.click();
      });
      assert.deepEqual(activatedMentions, [["user:ada", "Ada Lovelace"]]);
      assert.deepEqual(activatedFootnotes, ["note-alpha"]);
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });
});

describe("RBL2 multi-textId IME-safe inline editing, Undo/Redo, and read-only gating", () => {
  test("buffers IME preedit with 0 CRDT ops mid-composition, commits once on compositionend, and supports Undo/Redo", async () => {
    const store = ArcaReactStore.create(runtimeIds(4001, 4002, 4003));
    const p = store.createParagraph(0);
    const textId = p.created.find((c) => c.kind === "text")!.idHex;
    store.insertText(textId, 0, "Hello ");
    store.closeUndoGroup();

    const ds = createArcaEmbeddedBlockDataSource(store);
    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaBlockTextEditor, {
            textId,
            dataSource: ds,
            isEditable: true,
            placeholder: "Write something...",
          }),
        );
      });

      assert.equal(mounted.container.querySelector("textarea"), null);
      const editor = mounted.container.querySelector<HTMLElement>(
        '[data-arca-rich-editor="true"]',
      );
      assert.ok(editor, "Editable mode must render contenteditable rich editor");
      assert.equal(editor.getAttribute("contenteditable"), "true");
      assert.equal(extractCanonicalTextFromDom(editor), "Hello ");

      // 1. IME composition: 0 CRDT ops during compositionstart / compositionupdate
      const hashBeforeIme = store.stateHashHex();
      const pendingBeforeIme = store.pendingOutboundChangeCount();

      await act(async () => {
        editor.focus();
        applyUtf16SelectionToDom(editor, 6, 6);
        editor.dispatchEvent(
          new globals.CompositionEvent("compositionstart", { data: "" }),
        );
        editor.dispatchEvent(
          new globals.CompositionEvent("compositionupdate", { data: "に" }),
        );
        editor.textContent = "Hello に";
        editor.dispatchEvent(new globals.Event("input", { bubbles: true }));
      });

      assert.equal(
        store.stateHashHex(),
        hashBeforeIme,
        "CRDT state hash must not change mid-IME composition",
      );
      assert.equal(
        store.pendingOutboundChangeCount(),
        pendingBeforeIme,
        "0 CRDT ops may be emitted mid-IME composition",
      );

      // Commit on compositionend -> exactly 1 commit
      await act(async () => {
        editor.textContent = "Hello 日本";
        editor.dispatchEvent(
          new globals.CompositionEvent("compositionend", { data: "日本" }),
        );
      });

      assert.equal(store.visibleText(textId), "Hello 日本");
      assert.equal(
        store.pendingOutboundChangeCount(),
        pendingBeforeIme + 1,
        "Exactly 1 CRDT change should be committed on compositionend",
      );

      // 2. Undo via Cmd/Ctrl+Z
      await act(async () => {
        editor.dispatchEvent(
          new globals.KeyboardEvent("keydown", {
            key: "z",
            ctrlKey: true,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.equal(store.visibleText(textId), "Hello ");

      // 3. Redo via Ctrl+Shift+Z
      await act(async () => {
        editor.dispatchEvent(
          new globals.KeyboardEvent("keydown", {
            key: "z",
            ctrlKey: true,
            shiftKey: true,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.equal(store.visibleText(textId), "Hello 日本");

      // 4. Read-only mode renders ArcaRichTextView with NO <textarea>, NO contenteditable, and NO editable placeholder
      const emptyP = store.createParagraph(1);
      const emptyTextId = emptyP.created.find((c) => c.kind === "text")!.idHex;
      await act(async () => {
        mounted.root.render(
          createElement(ArcaBlockTextEditor, {
            textId: emptyTextId,
            dataSource: ds,
            isEditable: false,
            placeholder: "Type text…",
          }),
        );
      });
      assert.equal(mounted.container.querySelector("textarea"), null);
      assert.equal(mounted.container.querySelector('[data-arca-rich-editor="true"]'), null);
      assert.equal(mounted.container.textContent?.includes("Type text"), false);
    } finally {
      await mounted.unmount();
      ds.dispose();
      store.free();
    }
  });
});

describe("RBL2 read-only task gating & local-only core.details@1 toggle", () => {
  test("task checkbox is disabled and emits 0 CRDT mutations when isEditable=false; toggles when isEditable=true", async () => {
    const store = ArcaReactStore.create(runtimeIds(5001, 5002, 5003));
    const p = store.createParagraph(0);
    const blockId = p.created.find((c) => c.kind === "component")!.idHex;
    const textId = p.created.find((c) => c.kind === "text")!.idHex;
    store.insertText(textId, 0, "Ship RBL2");

    const ds = createArcaEmbeddedBlockDataSource(store);
    await ds.setBlockField(blockId, "list_type", null, Cbor.text("task"));
    await ds.setBlockField(blockId, "checked", null, Cbor.bool(false));

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            isEditable: false,
          }),
        );
      });

      const checkboxRO = mounted.container.querySelector(
        "input[type='checkbox']",
      ) as HTMLInputElement | null;
      assert.ok(checkboxRO);
      assert.equal(checkboxRO.disabled, true);
      assert.equal(checkboxRO.checked, false);

      const hashBefore = store.stateHashHex();
      const pendingBefore = store.pendingOutboundChangeCount();
      await act(async () => {
        checkboxRO.click();
      });
      assert.equal(store.stateHashHex(), hashBefore);
      assert.equal(store.pendingOutboundChangeCount(), pendingBefore);

      // Now mount editable and click checkbox -> mutates CRDT
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            isEditable: true,
          }),
        );
      });
      const checkboxEdit = mounted.container.querySelector(
        "input[type='checkbox']",
      ) as HTMLInputElement | null;
      assert.ok(checkboxEdit);
      assert.equal(checkboxEdit.disabled, false);

      await act(async () => {
        checkboxEdit.click();
      });
      assert.equal(ds.getListOrdinal(blockId)?.checked, true);
      assert.notEqual(store.stateHashHex(), hashBefore);
    } finally {
      await mounted.unmount();
      ds.dispose();
      store.free();
    }
  });

  test("toggling core.details@1 opens/closes locally with 0 CRDT mutations", async () => {
    const store = ArcaReactStore.create(runtimeIds(5101, 5102, 5103));
    const goldensPath = join(
      __dirname,
      "..",
      "..",
      "..",
      "tests",
      "conformance",
      "vectors",
      "catalog-parity-v1-goldens.json",
    );
    const goldens = JSON.parse(readFileSync(goldensPath, "utf8")) as {
      families: Array<{ id: string; snapshot_blob_hex: string }>;
    };
    const detailsFamily = goldens.families.find((f) => f.id === "def-core-details-v1");
    assert.ok(detailsFamily);
    store.free();

    const detailsStore = ArcaReactStore.fromSnapshot(
      hexToFixedBytes(detailsFamily.snapshot_blob_hex),
      idHex(5199),
    );
    const ds = createArcaEmbeddedBlockDataSource(detailsStore);
    const localState = new ArcaBlockLocalState();
    const mounted = mount();
    try {
      const hashBefore = detailsStore.stateHashHex();
      const pendingBefore = detailsStore.pendingOutboundChangeCount();

      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            localState,
            isEditable: false,
          }),
        );
      });

      const detailsEl = mounted.container.querySelector("[data-arca-details='true']");
      assert.ok(detailsEl, "core.details must render");
      assert.equal(detailsEl.getAttribute("data-arca-details-open"), "false");
      assert.equal(
        detailsEl.querySelector("[data-arca-slot='content']"),
        null,
        "Collapsed details must hide content slot",
      );

      const toggleBtn = detailsEl.querySelector(
        "[data-arca-details-toggle='true']",
      ) as HTMLButtonElement | null;
      assert.ok(toggleBtn);

      await act(async () => {
        toggleBtn.click();
      });
      assert.equal(detailsEl.getAttribute("data-arca-details-open"), "true");
      assert.ok(
        detailsEl.querySelector("[data-arca-slot='content']"),
        "Expanded details must render content slot",
      );

      await act(async () => {
        toggleBtn.click();
      });
      assert.equal(detailsEl.getAttribute("data-arca-details-open"), "false");

      assert.equal(detailsStore.stateHashHex(), hashBefore);
      assert.equal(detailsStore.pendingOutboundChangeCount(), pendingBefore);
    } finally {
      await mounted.unmount();
      ds.dispose();
      detailsStore.free();
    }
  });
});

describe("RBL2 adversarial geometry, numeric precision, and media allowlist", () => {
  test("core.chart-view handles Int64.min, 0 baseline, and negative bars without overflow", async () => {
    const int64Min = -9223372036854775808n;
    const points = [
      { rowId: "r1", label: "Min64", value: int64Min },
      { rowId: "r2", label: "Zero", value: 0n },
      { rowId: "r3", label: "Pos", value: 4611686018427387904n },
    ];
    const metrics = computeChartBarMetrics(points);
    assert.equal(metrics.length, 3);
    assert.equal(metrics[0]!.isNegative, true);
    assert.equal(metrics[0]!.isZero, false);
    assert.equal(metrics[0]!.fraction, 1);
    assert.equal(metrics[1]!.isZero, true);
    assert.equal(metrics[1]!.fraction, 0);
    assert.equal(metrics[2]!.isNegative, false);
    assert.ok(metrics[2]!.fraction > 0.49 && metrics[2]!.fraction < 0.51);

    const dsId = idHex(6001);
    const cvId = idHex(6002);
    const dataset = makeBlock(dsId, "core.dataset", {
      fields: [
        [
          "columns",
          valField(
            Cbor.array([
              Cbor.map([
                [Cbor.text("field_id"), Cbor.text("k")],
                [Cbor.text("type"), Cbor.text("text")],
              ]),
              Cbor.map([
                [Cbor.text("field_id"), Cbor.text("v")],
                [Cbor.text("type"), Cbor.text("int")],
              ]),
            ]),
          ),
        ],
        [
          "cells",
          mapField([
            [encodeDatasetCellKeyHex("r1", "k"), Cbor.text("Min64")],
            [encodeDatasetCellKeyHex("r1", "v"), Cbor.int(int64Min)],
            [encodeDatasetCellKeyHex("r2", "k"), Cbor.text("Zero")],
            [encodeDatasetCellKeyHex("r2", "v"), Cbor.int(0)],
            [encodeDatasetCellKeyHex("r3", "k"), Cbor.text("Pos")],
            [encodeDatasetCellKeyHex("r3", "v"), Cbor.int(50)],
          ]),
        ],
      ],
    });
    const chartView = makeBlock(cvId, "core.chart-view", {
      fields: [
        ["source", refField(dsId)],
        ["label_field", valField(Cbor.text("k"))],
        ["value_field", valField(Cbor.text("v"))],
      ],
    });

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [cvId],
      blocks: [dataset, chartView],
    });

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });
      const zeroBar = mounted.container.querySelector("[data-arca-chart-bar-zero='true']");
      assert.ok(zeroBar, "Zero point must render dedicated baseline mark");
      const negBar = mounted.container.querySelector("[data-arca-chart-bar-negative='true']");
      assert.ok(negBar, "Negative point must have distinct negative styling marker");
      assert.ok(
        mounted.container.textContent?.includes("-9223372036854775808"),
        "Int64.min must render exact decimal string",
      );
      assert.ok(
        mounted.container.textContent?.includes("−"),
        "Negative bar must include distinct minus indicator",
      );
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("core.excalidraw enforces strict total weak z-order and finite bounds for +-1e308 and negative line/arrow", async () => {
    const mkEl = (
      key: string,
      zOrderString: string | null,
      zOrderInt: bigint | null,
    ): ArcaExcalidrawElement => ({
      key,
      id: key,
      type: "rectangle",
      zOrderString,
      zOrderInt,
      x: 0,
      y: 0,
      width: 50,
      height: 30,
      strokeColor: "#111111",
      backgroundColor: null,
      strokeWidth: 2,
      text: null,
      fontSize: 14,
      points: [],
    });

    // Potentially non-transitive triple under naive comparators:
    // A has zOrderString only, B has zOrderInt only, C has neither!
    const a = mkEl("z-key", "a0", null);
    const b = mkEl("m-key", null, 5n);
    const c = mkEl("a-key", null, null);
    const perms = [
      [a, b, c],
      [a, c, b],
      [b, a, c],
      [b, c, a],
      [c, a, b],
      [c, b, a],
    ];
    for (const perm of perms) {
      const sorted = sortExcalidrawElements(perm).map((e) => e.key);
      assert.deepEqual(sorted, ["z-key", "m-key", "a-key"]);
    }

    // Negative line/arrow without points + +-1e308 coordinates
    const negArrow: ArcaExcalidrawElement = {
      key: "arrow1",
      id: "arrow1",
      type: "arrow",
      zOrderString: "a0",
      zOrderInt: null,
      x: 100,
      y: 80,
      width: -60,
      height: -30,
      strokeColor: "#2563eb",
      backgroundColor: null,
      strokeWidth: 2,
      text: null,
      fontSize: 14,
      points: [],
    };
    const arrowBounds = computeExcalidrawElementBounds(negArrow);
    assert.deepEqual(arrowBounds, { x: 40, y: 50, width: 60, height: 30 });

    const hugeEl: ArcaExcalidrawElement = {
      ...negArrow,
      key: "huge",
      id: "huge",
      type: "rectangle",
      x: -1e308,
      y: 1e308,
      width: 1e308,
      height: -1e308,
    };
    const vp = computeExcalidrawViewport([negArrow, hugeEl], 600, 240);
    assert.equal(Number.isFinite(vp.scale) && vp.scale > 0, true);
    assert.equal(Number.isFinite(vp.offsetX), true);
    assert.equal(Number.isFinite(vp.offsetY), true);

    const exId = idHex(6101);
    const exBlock = makeBlock(exId, "core.excalidraw", {
      fields: [
        [
          "elements",
          mapField([
            [
              "e1",
              Cbor.map([
                [Cbor.text("id"), Cbor.text("e1")],
                [Cbor.text("type"), Cbor.text("arrow")],
                [Cbor.text("x"), Cbor.text("100")],
                [Cbor.text("y"), Cbor.text("80")],
                [Cbor.text("width"), Cbor.text("-60")],
                [Cbor.text("height"), Cbor.text("-30")],
              ]),
            ],
            [
              "e2",
              Cbor.map([
                [Cbor.text("id"), Cbor.text("e2")],
                [Cbor.text("type"), Cbor.text("rectangle")],
                [Cbor.text("x"), Cbor.text("1e308")],
                [Cbor.text("y"), Cbor.text("-1e308")],
                [Cbor.text("width"), Cbor.text("1e308")],
                [Cbor.text("height"), Cbor.text("1e308")],
              ]),
            ],
          ]),
        ],
      ],
    });
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [exId],
      blocks: [exBlock],
    });
    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });
      const svg = mounted.container.querySelector("svg");
      assert.ok(svg, "Excalidraw must render an <svg>");
      assert.equal(svg.outerHTML.includes("NaN"), false);
      assert.equal(svg.outerHTML.includes("Infinity"), false);
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("core.column-group handles 1e308 weights safely and falls back to equal columns", () => {
    const huge = normalizeColumnGroupWeights([1e308, 1e308]);
    assert.equal(huge.length, 2);
    assert.ok(Math.abs(huge[0]! - 0.5) < 1e-6);
    assert.ok(Math.abs(huge[1]! - 0.5) < 1e-6);

    const invalid = normalizeColumnGroupWeights([Number.NaN, -10, Number.POSITIVE_INFINITY]);
    assert.equal(invalid.length, 3);
    for (const w of invalid) {
      assert.ok(Math.abs(w - 1 / 3) < 1e-6);
    }
  });

  test("media blocks reject javascript:/file:/data: URLs completely and support resolveBlobURL fallback", async () => {
    const imgId = idHex(6201);
    const vidId = idHex(6202);
    const embId = idHex(6203);
    const blobImgId = idHex(6204);
    const capId = idHex(6205);

    const blocks = [
      makeBlock(imgId, "core.image", {
        fields: [
          ["url", valField(Cbor.text("javascript:alert(1)"))],
          ["caption", ownedTextField(capId)],
        ],
      }),
      makeBlock(vidId, "core.video", {
        fields: [["url", valField(Cbor.text("file:///etc/passwd"))]],
      }),
      makeBlock(embId, "core.media-embed", {
        fields: [["url", valField(Cbor.text("data:text/html,<script>alert(1)</script>"))]],
      }),
      makeBlock(blobImgId, "core.image", {
        fields: [
          ["url", valField(Cbor.text("javascript:evil()"))],
          [
            "blob",
            valField(
              Cbor.map([
                [Cbor.text("sha256"), Cbor.bytes(new Uint8Array(32).fill(0xab))],
                [Cbor.text("byte_length"), Cbor.int(4096)],
                [Cbor.text("media_type"), Cbor.text("image/png")],
              ]),
            ),
          ],
        ],
      }),
    ];

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [imgId, vidId, embId, blobImgId],
      blocks,
      texts: [makeText(capId, "Caption text")],
    });

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            isEditable: false,
            actions: {
              resolveBlobURL: (_sha, mediaType) =>
                mediaType === "image/png" ? "https://blob.arcanine.dev/resolved.png" : null,
            },
          }),
        );
      });

      const html = mounted.container.innerHTML;
      assert.equal(html.includes("javascript:"), false);
      assert.equal(html.includes("file:///"), false);
      assert.equal(html.includes("data:text/html"), false);

      const imgs = mounted.container.querySelectorAll("img");
      assert.equal(imgs.length, 1, "Only blob-resolved safe image should render <img>");
      assert.equal(
        imgs[0]!.getAttribute("src"),
        "https://blob.arcanine.dev/resolved.png",
      );
      assert.ok(mounted.container.textContent?.includes("Caption text"));
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });
});

describe("RBL2 populated reactive ArcaThinBlockDataSource E2E", () => {
  test("renders multiple blocks over thin store and reacts live to Patch updates", async () => {
    const hId = idHex(7001);
    const hTextId = idHex(7002);
    const pId = idHex(7003);
    const pTextId = idHex(7004);
    const calloutId = idHex(7005);
    const calloutChildId = idHex(7006);
    const calloutTextId = idHex(7007);
    const detailsId = idHex(7008);
    const tableId = idHex(7009);
    const col0 = idHex(7010);
    const col1 = idHex(7011);
    const row0 = idHex(7012);
    const cellP = idHex(7013);
    const cellTextId = idHex(7014);

    let paragraphVisible = "Initial thin paragraph";
    const patchListeners = new Set<(event: ArcaThinPatchEventLike) => void>();
    const stateListeners = new Set<() => void>();

    const components = new Map<string, ComponentView>([
      [
        hId,
        {
          componentIdHex: hId,
          definition: { typeId: "core.heading", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
          fields: new Map<string, FieldView>([
            ["level", valField(Cbor.int(2))],
            ["text", ownedTextField(hTextId)],
          ]),
          slots: [],
        },
      ],
      [
        pId,
        {
          componentIdHex: pId,
          definition: { typeId: "core.paragraph", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 1 },
          fields: new Map<string, FieldView>([
            ["text", ownedTextField(pTextId)],
            ["list_type", valField(Cbor.text("numbered"))],
          ]),
          slots: [],
        },
      ],
      [
        calloutId,
        {
          componentIdHex: calloutId,
          definition: { typeId: "core.callout", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 2 },
          fields: new Map<string, FieldView>([
            ["variant", valField(Cbor.text("info"))],
            ["icon", valField(Cbor.text("💡"))],
          ]),
          slots: [{ slot: "content", childrenIdHex: [calloutChildId] }],
        },
      ],
      [
        calloutChildId,
        {
          componentIdHex: calloutChildId,
          definition: { typeId: "core.paragraph", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "slot", parentIdHex: calloutId, slot: "content" }, index: 0 },
          fields: new Map<string, FieldView>([["text", ownedTextField(calloutTextId)]]),
          slots: [],
        },
      ],
      [
        detailsId,
        {
          componentIdHex: detailsId,
          definition: { typeId: "core.details", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 3 },
          fields: new Map(),
          slots: [],
        },
      ],
      [
        tableId,
        {
          componentIdHex: tableId,
          definition: { typeId: "core.table", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 4 },
          fields: new Map(),
          slots: [
            { slot: "columns", childrenIdHex: [col0, col1] },
            { slot: "rows", childrenIdHex: [row0] },
          ],
        },
      ],
      [
        col0,
        {
          componentIdHex: col0,
          definition: { typeId: "core.table-column", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "slot", parentIdHex: tableId, slot: "columns" }, index: 0 },
          fields: new Map<string, FieldView>([["width", valField(Cbor.int(120))]]),
          slots: [],
        },
      ],
      [
        col1,
        {
          componentIdHex: col1,
          definition: { typeId: "core.table-column", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "slot", parentIdHex: tableId, slot: "columns" }, index: 1 },
          fields: new Map<string, FieldView>([["width", valField(Cbor.int(160))]]),
          slots: [],
        },
      ],
      [
        row0,
        {
          componentIdHex: row0,
          definition: { typeId: "core.table-row", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "slot", parentIdHex: tableId, slot: "rows" }, index: 0 },
          fields: new Map<string, FieldView>([
            [
              "cell_attributes",
              mapField([
                [
                  col0,
                  Cbor.map([
                    [Cbor.text("header"), Cbor.bool(true)],
                    [Cbor.text("col_span"), Cbor.int(2)],
                  ]),
                ],
              ]),
            ],
          ]),
          slots: [{ slot: `cell:${col0}`, childrenIdHex: [cellP] }],
        },
      ],
      [
        cellP,
        {
          componentIdHex: cellP,
          definition: { typeId: "core.paragraph", schemaVersion: 1, definitionHashHex: "00".repeat(32) },
          lifecycle: { state: "attached", target: { kind: "slot", parentIdHex: row0, slot: `cell:${col0}` }, index: 0 },
          fields: new Map<string, FieldView>([["text", ownedTextField(cellTextId)]]),
          slots: [],
        },
      ],
    ]);

    const thinStore: ArcaThinStoreLike = {
      subscribe(listener) {
        stateListeners.add(listener);
        return () => stateListeners.delete(listener);
      },
      subscribePatches(listener) {
        patchListeners.add(listener);
        return () => patchListeners.delete(listener);
      },
      getSnapshot(): ArcaThinSnapshotLike {
        return { status: "connected", canUndo: false, canRedo: false };
      },
      async rootChildren() {
        return [hId, pId, calloutId, detailsId, tableId];
      },
      async readComponent(id) {
        const found = components.get(id);
        if (!found) throw new Error(`missing ${id}`);
        return found;
      },
      async readChildren(_target: PlacementTarget) {
        return [];
      },
      async readText(id): Promise<TextView> {
        if (id === hTextId) return { textIdHex: id, visible: "Thin Heading", marks: [], inlines: [] };
        if (id === pTextId) return { textIdHex: id, visible: paragraphVisible, marks: [], inlines: [] };
        if (id === calloutTextId) return { textIdHex: id, visible: "Inside callout", marks: [], inlines: [] };
        if (id === cellTextId) return { textIdHex: id, visible: "Merged Header", marks: [], inlines: [] };
        return { textIdHex: id, visible: "", marks: [], inlines: [] };
      },
      async readCommentIds() {
        return [];
      },
      async readComment(): Promise<CommentView> {
        throw new Error("none");
      },
      async executeStep(_step: HostStepCommand) {},
      async undo() {},
      async redo() {},
      async closeUndoGroup() {},
    };

    const ds = createArcaThinBlockDataSource(thinStore);
    await ds.hydrate();

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });

      assert.ok(mounted.container.querySelector("h2"), "Heading h2 must render");
      assert.ok(mounted.container.textContent?.includes("Thin Heading"));
      assert.ok(mounted.container.textContent?.includes("Initial thin paragraph"));
      assert.ok(mounted.container.textContent?.includes("Inside callout"));
      const mergedTh = mounted.container.querySelector("th[colspan='2']");
      assert.ok(mergedTh, "Table merged header cell must render <th colspan='2'>");
      assert.ok(mergedTh.textContent?.includes("Merged Header"));

      // Emit live text patch and verify reactive DOM update
      paragraphVisible = "Live patched thin text!";
      const patch: Patch = {
        kind: "TextInserted",
        kindTag: 1,
        textIdHex: pTextId,
        range: { start: 0, len: 0 },
        text: paragraphVisible,
      };
      await act(async () => {
        for (const listener of patchListeners) {
          listener({ patches: [patch] });
        }
        await new Promise((r) => setTimeout(r, 15));
      });
      assert.ok(
        mounted.container.textContent?.includes("Live patched thin text!"),
        "DOM must reactively reflect thin-store patch updates",
      );
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });
});

describe("RBL2 custom 131 Irrumpe blocks, theme variables, and unstyled mode", () => {
  test("renders custom irrumpe.gallery@1 & irrumpe.mention-card@1 and emits zero inline aesthetic styles when unstyled=true", async () => {
    const vars = arcaThemeStyleVariables(DEFAULT_ARCA_BLOCK_THEME) as Record<
      string,
      string
    >;
    assert.ok(vars["--arca-font-sans"]);
    assert.ok(vars["--arca-font-mono"]);
    assert.ok(vars["--arca-border"]);
    assert.ok(vars["--arca-surface"]);
    assert.ok(vars["--arca-accent"]);

    const galleryId = idHex(8001);
    const mentionCardId = idHex(8002);
    const headingId = idHex(8003);
    const headingTextId = idHex(8004);
    const paraId = idHex(8005);
    const paraTextId = idHex(8006);
    const hrId = idHex(8007);

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [galleryId, mentionCardId, hrId],
      blocks: [
        makeBlock(galleryId, "irrumpe.gallery", {
          fields: [["layout", valField(Cbor.text("grid"))]],
          slots: [["items", [headingId]]],
        }),
        makeBlock(mentionCardId, "irrumpe.mention-card", {
          fields: [["handle", valField(Cbor.text("@irrumpe"))]],
          slots: [["body", [paraId]]],
        }),
        makeBlock(headingId, "core.heading", {
          fields: [
            ["level", valField(Cbor.int(3))],
            ["text", ownedTextField(headingTextId)],
          ],
        }),
        makeBlock(paraId, "core.paragraph", {
          fields: [["text", ownedTextField(paraTextId)]],
        }),
        makeBlock(hrId, "core.horizontal-rule"),
      ],
      texts: [
        makeText(headingTextId, "Gallery Title"),
        makeText(paraTextId, "Card body copy"),
      ],
    });

    const registry = ArcaBlockRendererRegistry.standard.clone();
    registry.register(
      "irrumpe.gallery",
      (ctx) =>
        createElement(
          "section",
          {
            "data-arca-block-id": ctx.blockId,
            "data-arca-block-type": ctx.block.typeId,
            "data-irrumpe-gallery": "true",
          },
          ctx.renderSlot("items"),
        ),
      1,
    );
    registry.register(
      "irrumpe.mention-card",
      (ctx) =>
        createElement(
          "article",
          {
            "data-arca-block-id": ctx.blockId,
            "data-arca-block-type": ctx.block.typeId,
            "data-irrumpe-mention-card": "true",
          },
          ctx.renderSlot("body"),
        ),
      1,
    );

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            registry,
            unstyled: true,
            isEditable: false,
          }),
        );
      });

      assert.ok(mounted.container.querySelector("[data-irrumpe-gallery='true']"));
      assert.ok(mounted.container.querySelector("[data-irrumpe-mention-card='true']"));
      assert.ok(mounted.container.querySelector("h3"));
      assert.ok(mounted.container.querySelector("hr"));
      assert.ok(mounted.container.textContent?.includes("Gallery Title"));
      assert.ok(mounted.container.textContent?.includes("Card body copy"));

      // In unstyled mode, ZERO elements should carry inline aesthetic style attributes!
      const styledEls = mounted.container.querySelectorAll("[style]");
      assert.equal(
        styledEls.length,
        0,
        `Expected 0 inline style attributes when unstyled=true, found ${styledEls.length}`,
      );
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("code-block copy button flips label & cleans up timer on unmount, TOC fires onSelectHeading, and store convenience prop works", async () => {
    const codeBlockId = idHex(8201);
    const codeTextId = idHex(8202);
    const headingId = idHex(8203);
    const headingTextId = idHex(8204);
    const tocId = idHex(8205);
    const plainTextId = idHex(8206);
    const fnId = idHex(8207);

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [tocId, headingId, codeBlockId],
      blocks: [
        makeBlock(tocId, "core.toc"),
        makeBlock(headingId, "core.heading", {
          fields: [
            ["level", valField(Cbor.int(2))],
            ["text", ownedTextField(headingTextId)],
          ],
        }),
        makeBlock(codeBlockId, "core.code-block", {
          fields: [
            ["language", valField(Cbor.text("rust"))],
            ["code", ownedTextField(codeTextId)],
          ],
        }),
      ],
      texts: [
        makeText(headingTextId, "Architecture"),
        makeText(codeTextId, "fn main() {}"),
        makeText(plainTextId, "Plain text without footnotes"),
      ],
    });

    const selectedHeadings: string[] = [];
    let plainRichRenders = 0;

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(
            React.Fragment,
            null,
            createElement(ArcaDocumentView, {
              dataSource: ds,
              isEditable: false,
              actions: {
                onSelectHeading: (id) => {
                  selectedHeadings.push(id);
                },
              },
            }),
            createElement(
              Profiler,
              {
                id: "plain-rich-text",
                onRender: () => {
                  plainRichRenders += 1;
                },
              },
              createElement(ArcaRichTextView, {
                textId: plainTextId,
                dataSource: ds,
              }),
            ),
          ),
        );
      });

      const tocBtn = mounted.container.querySelector(
        `button[data-arca-toc-target='${headingId}']`,
      ) as HTMLButtonElement | null;
      assert.ok(tocBtn);
      await act(async () => {
        tocBtn.click();
      });
      assert.deepEqual(selectedHeadings, [headingId]);

      const headingEl = mounted.container.querySelector(`#arca-heading-${headingId}`);
      assert.ok(headingEl);

      // Adding a footnote definition must NOT re-render unrelated ArcaRichTextView!
      const rendersBeforeFn = plainRichRenders;
      await act(async () => {
        ds.upsertBlock(
          makeBlock(fnId, "core.footnote-definition", {
            fields: [["identifier", valField(Cbor.text("fn-unrelated"))]],
          }),
        );
        ds.setRootChildren([tocId, headingId, codeBlockId, fnId]);
      });
      assert.equal(
        plainRichRenders,
        rendersBeforeFn,
        "Footnote updates must not re-render unrelated ArcaRichTextView without footnote_ref",
      );

      const copyBtn = mounted.container.querySelector(
        "button[data-arca-code-copy='true']",
      ) as HTMLButtonElement | null;
      assert.ok(copyBtn);
      assert.equal(copyBtn.textContent, "Copy");
      await act(async () => {
        copyBtn.click();
      });
      assert.equal(copyBtn.textContent, "Copied");
      // Unmount while timer is pending to verify clean timeout cancellation
      await mounted.unmount();
    } finally {
      ds.dispose();
    }

    // Convenience `store` prop on ArcaDocumentView
    const store = ArcaReactStore.create(runtimeIds(8301, 8302, 8303));
    const p = store.createParagraph(0);
    const tid = p.created.find((c) => c.kind === "text")!.idHex;
    store.insertText(tid, 0, "Direct store prop works");
    const mounted2 = mount();
    try {
      await act(async () => {
        mounted2.root.render(
          createElement(ArcaDocumentView, { store, isEditable: false }),
        );
      });
      assert.ok(mounted2.container.textContent?.includes("Direct store prop works"));
    } finally {
      await mounted2.unmount();
      store.free();
    }
  });
});

describe("RBL2 WASM-free and Node-free browser ESM bundle check", () => {
  test("dist/blocks.bundle.mjs exports ArcaDocumentView & 24-def ArcaBlockRendererRegistry.standard with 0 WASM/Node refs", async () => {
    const distDir = join(__dirname, "../dist");
    const blocksBundlePath = join(distDir, "blocks.bundle.mjs");
    const blocksDir = join(distDir, "blocks");
    assert.equal(existsSync(blocksBundlePath), true);

    const mjsFiles = [
      blocksBundlePath,
      ...readdirSync(blocksDir)
        .filter((f) => f.endsWith(".mjs"))
        .map((f) => join(blocksDir, f)),
    ];
    for (const filePath of mjsFiles) {
      const code = readFileSync(filePath, "utf8");
      assert.equal(/\brequire\s*\(/.test(code), false, `${filePath} must not contain require()`);
      assert.equal(/['"]node:[^'"]+['"]/.test(code), false, `${filePath} must not import node:*`);
      assert.equal(
        /WebAssembly|collab_wasm|WasmRuntime|@arca9\/collab\/browser|@arcanine\/collab\/browser/.test(code),
        false,
        `${filePath} must remain 100% WASM-free`,
      );
    }

    const mod = await import(pathToFileURL(blocksBundlePath).href);
    assert.equal(typeof mod.ArcaDocumentView, "function");
    assert.equal(typeof mod.ArcaBlockNode, "object"); // React.memo exotic component
    assert.equal(typeof mod.ArcaRichTextView, "function");
    assert.equal(typeof mod.ArcaBlockTextEditor, "function");
    assert.equal(typeof mod.arcaThemeStyleVariables, "function");
    assert.equal(typeof mod.sortExcalidrawElements, "function");
    assert.equal(typeof mod.computeChartBarMetrics, "function");
    assert.equal(typeof mod.normalizeColumnGroupWeights, "function");
    assert.equal(mod.ArcaBlockRendererRegistry.standard.registeredKeys().length, 24);
  });
});

describe("RBL4 adversarial review red-first regressions (B1-B2, M1-M5, M8, m1)", () => {
  test("B1: <ArcaDocumentView store={...} /> and thinStore={...} survive React 19 <StrictMode> double-effect and receive live edits", async () => {
    const store = ArcaReactStore.create(runtimeIds(9101, 9102, 9103));
    const p = store.createParagraph(0);
    const tid = p.created.find((c) => c.kind === "text")!.idHex;
    store.insertText(tid, 0, "StrictInitial");

    const mountedEmbedded = mount();
    try {
      await act(async () => {
        mountedEmbedded.root.render(
          createElement(
            StrictMode,
            null,
            createElement(ArcaDocumentView, { store, isEditable: false }),
          ),
        );
      });
      assert.ok(mountedEmbedded.container.textContent?.includes("StrictInitial"));

      await act(async () => {
        store.insertText(tid, "StrictInitial".length, " + LiveAfterStrictMode");
      });
      assert.ok(
        mountedEmbedded.container.textContent?.includes("StrictInitial + LiveAfterStrictMode"),
        "Embedded <ArcaDocumentView store={...} /> must receive live edits after React <StrictMode> mount/cleanup/remount",
      );
    } finally {
      await mountedEmbedded.unmount();
      store.free();
    }

    // Also verify <StrictMode> with thinStore convenience prop
    const blockId = idHex(9120);
    const thinTextId = idHex(9121);
    let thinVisible = "ThinStrictV1";
    const stateListeners = new Set<() => void>();
    const patchListeners = new Set<(event: ArcaThinPatchEventLike) => void>();
    const thinStore: ArcaThinStoreLike = {
      subscribe(listener) {
        stateListeners.add(listener);
        return () => stateListeners.delete(listener);
      },
      subscribePatches(listener) {
        patchListeners.add(listener);
        return () => patchListeners.delete(listener);
      },
      getSnapshot(): ArcaThinSnapshotLike {
        return { status: "connected", canUndo: false, canRedo: false };
      },
      async rootChildren() {
        return [blockId];
      },
      async readComponent(cid: string): Promise<ComponentView> {
        return {
          componentIdHex: cid,
          definition: {
            typeId: "core.paragraph",
            schemaVersion: 1,
            definitionHashHex: "00".repeat(32),
          },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
          fields: new Map([["text", ownedTextField(thinTextId)]]),
          slots: [],
        };
      },
      async readChildren(_target: PlacementTarget) {
        return [];
      },
      async readText(textIdHex: string): Promise<TextView> {
        return { textIdHex, visible: thinVisible, marks: [], inlines: [] };
      },
      async readCommentIds() {
        return [];
      },
      async readComment(): Promise<CommentView> {
        throw new Error("no comments");
      },
      async executeStep() {},
      async undo() {},
      async redo() {},
      async closeUndoGroup() {},
    };

    const mountedThin = mount();
    try {
      await act(async () => {
        mountedThin.root.render(
          createElement(
            StrictMode,
            null,
            createElement(ArcaDocumentView, { thinStore, isEditable: false }),
          ),
        );
      });
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
      assert.ok(
        mountedThin.container.textContent?.includes("ThinStrictV1"),
        "Thin <ArcaDocumentView thinStore={...} /> must hydrate under <StrictMode>",
      );

      thinVisible = "ThinStrictV2";
      await act(async () => {
        for (const l of patchListeners) {
          l({
            patches: [
              {
                kind: "TextInserted",
                kindTag: 1,
                textIdHex: thinTextId,
              },
            ],
          });
        }
        await new Promise((r) => setTimeout(r, 20));
      });
      assert.ok(
        mountedThin.container.textContent?.includes("ThinStrictV2"),
        "Thin <ArcaDocumentView thinStore={...} /> must apply live patches after <StrictMode> mount/cleanup/remount",
      );
    } finally {
      await mountedThin.unmount();
    }
  });

  test("B2: disconnected thinStore mount produces 0 unhandled rejections, out-of-order patches cannot overwrite newer state, and Disconnected readComponent preserves cached blocks", async () => {
    const unhandled: unknown[] = [];
    const onUnhandled = (reason: unknown) => {
      unhandled.push(reason);
    };
    process.on("unhandledRejection", onUnhandled);

    const blockId = idHex(9201);
    const textId = idHex(9202);
    let rootChildrenCalls = 0;

    const disconnectedStore: ArcaThinStoreLike = {
      subscribe() {
        return () => {};
      },
      subscribePatches() {
        return () => {};
      },
      getSnapshot(): ArcaThinSnapshotLike {
        return { status: "disconnected", canUndo: false, canRedo: false };
      },
      async rootChildren() {
        rootChildrenCalls += 1;
        throw new Error("Disconnected");
      },
      async readComponent(): Promise<ComponentView> {
        throw new Error("Disconnected");
      },
      async readChildren() {
        return [];
      },
      async readText(): Promise<TextView> {
        throw new Error("Disconnected");
      },
      async readCommentIds() {
        return [];
      },
      async readComment(): Promise<CommentView> {
        throw new Error("Disconnected");
      },
      async executeStep() {},
      async undo() {},
      async redo() {},
      async closeUndoGroup() {},
    };

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { thinStore: disconnectedStore, isEditable: false }),
        );
      });
      await act(async () => {
        await new Promise((r) => setTimeout(r, 30));
      });
      assert.equal(rootChildrenCalls, 0, "hydrate() must not call rootChildren() when disconnected");
      assert.equal(
        unhandled.length,
        0,
        `Disconnected mount must produce 0 unhandled rejections, got: ${String(unhandled[0])}`,
      );
    } finally {
      await mounted.unmount();
    }

    // Out-of-order patch response race + transient Disconnected error preservation
    const patchListeners = new Set<(event: ArcaThinPatchEventLike) => void>();
    let readTextCallCount = 0;
    let componentError: Error | null = null;
    let currentAlign = "left";

    const raceThinStore: ArcaThinStoreLike = {
      subscribe() {
        return () => {};
      },
      subscribePatches(listener) {
        patchListeners.add(listener);
        return () => patchListeners.delete(listener);
      },
      getSnapshot(): ArcaThinSnapshotLike {
        return { status: "connected", canUndo: false, canRedo: false };
      },
      async rootChildren() {
        return [blockId];
      },
      async readComponent(cid: string): Promise<ComponentView> {
        if (componentError) {
          throw componentError;
        }
        return {
          componentIdHex: cid,
          definition: {
            typeId: "core.paragraph",
            schemaVersion: 1,
            definitionHashHex: "00".repeat(32),
          },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
          fields: new Map([
            ["text", ownedTextField(textId)],
            ["text_align", valField(Cbor.text(currentAlign))],
          ]),
          slots: [],
        };
      },
      async readChildren() {
        return [];
      },
      async readText(tid: string): Promise<TextView> {
        readTextCallCount += 1;
        if (readTextCallCount === 1) {
          return { textIdHex: tid, visible: "v0", marks: [], inlines: [] };
        }
        if (readTextCallCount === 2) {
          // Slow earlier patch read returning stale v1
          await new Promise((r) => setTimeout(r, 45));
          return { textIdHex: tid, visible: "v1-stale", marks: [], inlines: [] };
        }
        // Fast newer patch read returning v2
        await new Promise((r) => setTimeout(r, 5));
        return { textIdHex: tid, visible: "v2-newest", marks: [], inlines: [] };
      },
      async readCommentIds() {
        return [];
      },
      async readComment(): Promise<CommentView> {
        throw new Error("no comments");
      },
      async executeStep() {},
      async undo() {},
      async redo() {},
      async closeUndoGroup() {},
    };

    const ds = createArcaThinBlockDataSource(raceThinStore);
    try {
      await ds.hydrate();
      assert.equal(ds.getText(textId)?.visibleText, "v0");

      // Dispatch two rapid text patches where the first read resolves slower than the second
      for (const l of patchListeners) {
        l({ patches: [{ kind: "TextInserted", kindTag: 1, textIdHex: textId }] });
        l({ patches: [{ kind: "TextInserted", kindTag: 1, textIdHex: textId }] });
      }
      await new Promise((r) => setTimeout(r, 90));
      assert.equal(
        ds.getText(textId)?.visibleText,
        "v2-newest",
        "Delayed earlier patch response must never overwrite newer patch state",
      );

      // Transient Disconnected error during readComponent must preserve existing block
      componentError = new Error("Disconnected from relay");
      for (const l of patchListeners) {
        l({
          patches: [
            {
              kind: "ComponentChanged",
              kindTag: 8,
              componentIdHex: blockId,
              fieldPaths: [{ field: "text_align" }],
            },
          ],
        });
      }
      await new Promise((r) => setTimeout(r, 30));
      assert.ok(
        ds.getBlock(blockId),
        "Transient Disconnected error must NOT remove existing cached block",
      );

      // Explicit NotFound / ComponentNotFound error MUST remove the block
      componentError = new Error("ComponentNotFound: tombstoned");
      for (const l of patchListeners) {
        l({
          patches: [
            {
              kind: "ComponentRemoved",
              kindTag: 7,
              componentIdHex: blockId,
            },
          ],
        });
      }
      await new Promise((r) => setTimeout(r, 30));
      assert.equal(
        ds.getBlock(blockId),
        null,
        "Explicit ComponentNotFound error should remove the block from cache",
      );
      assert.equal(unhandled.length, 0);
    } finally {
      ds.dispose();
      process.off("unhandledRejection", onUnhandled);
    }
  });

  test("M1: ArcaColumnGroupBlock subscribes to child core.column@1 blocks so live width mutations update gridTemplateColumns", async () => {
    const groupId = idHex(9301);
    const col1Id = idHex(9302);
    const col2Id = idHex(9303);
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [groupId],
      blocks: [
        makeBlock(groupId, "core.column-group", {
          slots: [["columns", [col1Id, col2Id]]],
        }),
        makeBlock(col1Id, "core.column", {
          fields: [["width", valField(Cbor.text("40"))]],
        }),
        makeBlock(col2Id, "core.column", {
          fields: [["width", valField(Cbor.text("60"))]],
        }),
      ],
    });

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });
      const groupEl = mounted.container.querySelector(
        `[data-arca-block-id='${groupId}']`,
      ) as HTMLElement | null;
      assert.ok(groupEl);
      assert.equal(groupEl.getAttribute("data-arca-column-weights"), "0.4000,0.6000");

      // Mutate child column widths WITHOUT mutating the parent column-group
      await act(async () => {
        ds.upsertBlock(
          makeBlock(col1Id, "core.column", {
            fields: [["width", valField(Cbor.text("75"))]],
          }),
        );
        ds.upsertBlock(
          makeBlock(col2Id, "core.column", {
            fields: [["width", valField(Cbor.text("25"))]],
          }),
        );
      });
      assert.equal(
        groupEl.getAttribute("data-arca-column-weights"),
        "0.7500,0.2500",
        "ArcaColumnGroupBlock must re-render when child core.column@1 width changes",
      );
      assert.ok(groupEl.style.gridTemplateColumns.includes("0.75fr"));
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("M2: prototype-method ArcaBlockDataSource class works cleanly with core.toc, core.footnote-definition, and ArcaRichTextView", async () => {
    const tocId = idHex(9401);
    const headingId = idHex(9402);
    const headingTextId = idHex(9403);
    const paraId = idHex(9404);
    const paraTextId = idHex(9405);
    const fnId = idHex(9406);
    const fnTextId = idHex(9407);

    const inner = new ArcaInMemoryBlockDataSource({
      rootChildren: [tocId, headingId, paraId, fnId],
      blocks: [
        makeBlock(tocId, "core.toc"),
        makeBlock(headingId, "core.heading", {
          fields: [
            ["level", valField(Cbor.int(2))],
            ["text", ownedTextField(headingTextId)],
          ],
        }),
        makeBlock(paraId, "core.paragraph", {
          fields: [["text", ownedTextField(paraTextId)]],
        }),
        makeBlock(fnId, "core.footnote-definition", {
          fields: [["identifier", valField(Cbor.text("fn-proto"))]],
          slots: [["content", []]],
        }),
      ],
      texts: [
        makeText(headingTextId, "Prototype Heading"),
        makeText(paraTextId, "See note \uFFFC", [], [
          {
            index: 9,
            kind: "core.footnote-reference",
            value: Cbor.map([[Cbor.text("identifier"), Cbor.text("fn-proto")]]),
          },
        ]),
        makeText(fnTextId, "Footnote body"),
      ],
    });

    class CustomProtoDataSource implements ArcaBlockDataSource {
      public readonly canEditInline = false;
      private readonly inner: ArcaInMemoryBlockDataSource;
      constructor(backing: ArcaInMemoryBlockDataSource) {
        this.inner = backing;
      }
      canUndo() { return this.inner.canUndo(); }
      canRedo() { return this.inner.canRedo(); }
      getRootChildren() { return this.inner.getRootChildren(); }
      subscribeRootChildren(l: () => void) { return this.inner.subscribeRootChildren(l); }
      getBlock(id: string) { return this.inner.getBlock(id); }
      subscribeBlock(id: string, l: () => void) { return this.inner.subscribeBlock(id, l); }
      getSlotChildren(p: string, s: string) { return this.inner.getSlotChildren(p, s); }
      getText(id: string) { return this.inner.getText(id); }
      subscribeText(id: string, l: () => void) { return this.inner.subscribeText(id, l); }
      getListOrdinal(id: string) { return this.inner.getListOrdinal(id); }
      subscribeListOrdinal(id: string, l: () => void) { return this.inner.subscribeListOrdinal(id, l); }
      getTocEntries() { return this.inner.getTocEntries(); }
      subscribeToc(l: () => void) { return this.inner.subscribeToc(l); }
      getFootnoteIndex() { return this.inner.getFootnoteIndex(); }
      subscribeFootnotes(l: () => void) { return this.inner.subscribeFootnotes(l); }
      getTableProjection(id: string) { return this.inner.getTableProjection(id); }
      subscribeTableProjection(id: string, l: () => void) { return this.inner.subscribeTableProjection(id, l); }
      getChartProjection(id: string) { return this.inner.getChartProjection(id); }
      subscribeChartProjection(id: string, l: () => void) { return this.inner.subscribeChartProjection(id, l); }
      getComments(id: string) { return this.inner.getComments(id); }
      subscribeComments(id: string, l: () => void) { return this.inner.subscribeComments(id, l); }
      setBlockField(c: string, f: string, k: string | null, v: CborValue | null) {
        return this.inner.setBlockField(c, f, k, v);
      }
      replaceTextUtf16Range(t: string, s: number, d: number, i: string) {
        return this.inner.replaceTextUtf16Range(t, s, d, i);
      }
      replaceTextUtf16RangeWithMarks(
        t: string,
        s: number,
        d: number,
        i: string,
        m: Parameters<ArcaBlockDataSource["replaceTextUtf16RangeWithMarks"]>[4],
      ) {
        return this.inner.replaceTextUtf16RangeWithMarks(t, s, d, i, m);
      }
      setTextMark(
        ...args: Parameters<ArcaBlockDataSource["setTextMark"]>
      ) {
        return this.inner.setTextMark(...args);
      }
      clearTextMark(
        ...args: Parameters<ArcaBlockDataSource["clearTextMark"]>
      ) {
        return this.inner.clearTextMark(...args);
      }
      toggleTextMark(
        ...args: Parameters<ArcaBlockDataSource["toggleTextMark"]>
      ) {
        return this.inner.toggleTextMark(...args);
      }
      insertTextInline(
        ...args: Parameters<ArcaBlockDataSource["insertTextInline"]>
      ) {
        return this.inner.insertTextInline(...args);
      }
      createBlock(...args: Parameters<ArcaBlockDataSource["createBlock"]>) {
        return this.inner.createBlock(...args);
      }
      splitBlock(...args: Parameters<ArcaBlockDataSource["splitBlock"]>) {
        return this.inner.splitBlock(...args);
      }
      mergeWithPreviousBlock(
        ...args: Parameters<ArcaBlockDataSource["mergeWithPreviousBlock"]>
      ) {
        return this.inner.mergeWithPreviousBlock(...args);
      }
      convertBlock(...args: Parameters<ArcaBlockDataSource["convertBlock"]>) {
        return this.inner.convertBlock(...args);
      }
      moveBlock(...args: Parameters<ArcaBlockDataSource["moveBlock"]>) {
        return this.inner.moveBlock(...args);
      }
      moveBlockByDelta(
        ...args: Parameters<ArcaBlockDataSource["moveBlockByDelta"]>
      ) {
        return this.inner.moveBlockByDelta(...args);
      }
      deleteBlock(...args: Parameters<ArcaBlockDataSource["deleteBlock"]>) {
        return this.inner.deleteBlock(...args);
      }
      indentBlock(...args: Parameters<ArcaBlockDataSource["indentBlock"]>) {
        return this.inner.indentBlock(...args);
      }
      addTableRow(...args: Parameters<ArcaBlockDataSource["addTableRow"]>) {
        return this.inner.addTableRow(...args);
      }
      deleteTableRow(...args: Parameters<ArcaBlockDataSource["deleteTableRow"]>) {
        return this.inner.deleteTableRow(...args);
      }
      addTableColumn(...args: Parameters<ArcaBlockDataSource["addTableColumn"]>) {
        return this.inner.addTableColumn(...args);
      }
      deleteTableColumn(
        ...args: Parameters<ArcaBlockDataSource["deleteTableColumn"]>
      ) {
        return this.inner.deleteTableColumn(...args);
      }
      toggleTableHeaderRow(
        ...args: Parameters<ArcaBlockDataSource["toggleTableHeaderRow"]>
      ) {
        return this.inner.toggleTableHeaderRow(...args);
      }
      addColumn(...args: Parameters<ArcaBlockDataSource["addColumn"]>) {
        return this.inner.addColumn(...args);
      }
      deleteColumn(...args: Parameters<ArcaBlockDataSource["deleteColumn"]>) {
        return this.inner.deleteColumn(...args);
      }
      undo() { return this.inner.undo(); }
      redo() { return this.inner.redo(); }
      closeUndoGroup() { return this.inner.closeUndoGroup(); }
      dispose() { this.inner.dispose(); }
    }

    const protoDs = new CustomProtoDataSource(inner);
    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: protoDs, isEditable: false }),
        );
      });
      assert.ok(mounted.container.textContent?.includes("Prototype Heading"));
      assert.ok(mounted.container.querySelector("[data-arca-footnote-ordinal='1']"));
      assert.ok(mounted.container.querySelector("[data-arca-inline='core.footnote-reference']"));
    } finally {
      await mounted.unmount();
      protoDs.dispose();
    }
  });

  test("M3: ArcaDocumentView clears focus on blur and fires onFocusTextChange again on refocus", async () => {
    const pId = idHex(9501);
    const tId = idHex(9502);
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [pId],
      blocks: [makeBlock(pId, "core.paragraph", { fields: [["text", ownedTextField(tId)]] })],
      texts: [makeText(tId, "Focus target")],
    });
    const focusEvents: Array<string | null> = [];
    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            isEditable: true,
            onFocusTextChange: (id) => focusEvents.push(id),
          }),
        );
      });
      const editor = mounted.container.querySelector<HTMLElement>(
        '[data-arca-rich-editor="true"]',
      );
      assert.ok(editor);

      await act(async () => {
        editor.focus();
      });
      await act(async () => {
        editor.blur();
      });
      await act(async () => {
        editor.focus();
      });

      assert.deepEqual(
        focusEvents,
        [tId, null, tId],
        "onFocusTextChange must fire [textId, null, textId] across focus -> blur -> refocus",
      );
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("M4: ArcaBlockTextEditor preserves caret on remote prefix insert, preserves concurrent remote edits during IME, and prevents native Undo/Redo fallthrough", async () => {
    const pId = idHex(9601);
    const tId = idHex(9602);
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [pId],
      blocks: [makeBlock(pId, "core.paragraph", { fields: [["text", ownedTextField(tId)]] })],
      texts: [makeText(tId, "World")],
    });
    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: true }),
        );
      });
      const editor = mounted.container.querySelector<HTMLElement>(
        '[data-arca-rich-editor="true"]',
      );
      assert.ok(editor);

      // 1. Caret preservation across remote prefix insert
      await act(async () => {
        editor.focus();
        applyUtf16SelectionToDom(editor, 2, 2);
        document.dispatchEvent(new Event("selectionchange"));
      });
      await act(async () => {
        ds.upsertText(makeText(tId, "Hello World"));
      });
      assert.equal(extractCanonicalTextFromDom(editor), "Hello World");
      const remappedSel = readDomSelectionUtf16(editor);
      assert.ok(remappedSel);
      assert.equal(
        remappedSel.startUtf16,
        8,
        "Caret must remap by +6 after remote prefix insert instead of jumping to end",
      );
      assert.equal(remappedSel.endUtf16, 8);

      // 2. Mid-IME concurrent remote insert must NOT be clobbered on compositionend
      await act(async () => {
        ds.upsertText(makeText(tId, "World"));
      });
      await act(async () => {
        editor.focus();
        applyUtf16SelectionToDom(editor, 5, 5);
        document.dispatchEvent(new Event("selectionchange"));
        editor.dispatchEvent(
          new CompositionEvent("compositionstart", { bubbles: true, data: "" }),
        );
      });
      // Remote peer inserts "Hello " at index 0 while user is composing at end of "World"
      await act(async () => {
        ds.upsertText(makeText(tId, "Hello World"));
      });
      await act(async () => {
        editor.textContent = "World日本";
        editor.dispatchEvent(
          new CompositionEvent("compositionend", { bubbles: true, data: "日本" }),
        );
      });
      assert.equal(
        ds.getText(tId)?.visibleText,
        "Hello World日本",
        "Mid-IME concurrent remote edit must NOT be clobbered on compositionend",
      );

      // 3. Cmd+Z calls preventDefault() even when canUndo() === false; Cmd+Y on macOS is NOT intercepted
      const dsEmpty = new ArcaInMemoryBlockDataSource({
        rootChildren: [pId],
        blocks: [makeBlock(pId, "core.paragraph", { fields: [["text", ownedTextField(tId)]] })],
        texts: [makeText(tId, "Undo check")],
      });
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: dsEmpty, isEditable: true }),
        );
      });
      const editor2 = mounted.container.querySelector<HTMLElement>(
        '[data-arca-rich-editor="true"]',
      )!;
      assert.equal(dsEmpty.canUndo(), false);
      const undoEvt = new KeyboardEvent("keydown", {
        key: "z",
        metaKey: true,
        bubbles: true,
        cancelable: true,
      });
      editor2.dispatchEvent(undoEvt);
      assert.equal(
        undoEvt.defaultPrevented,
        true,
        "Cmd+Z must call preventDefault() even when canUndo() is false",
      );

      const macCmdYEvt = new KeyboardEvent("keydown", {
        key: "y",
        metaKey: true,
        bubbles: true,
        cancelable: true,
      });
      editor2.dispatchEvent(macCmdYEvt);
      assert.equal(
        macCmdYEvt.defaultPrevented,
        false,
        "Cmd+Y on macOS must NOT be intercepted as Redo",
      );

      const ctrlYEvt = new KeyboardEvent("keydown", {
        key: "y",
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      editor2.dispatchEvent(ctrlYEvt);
      assert.equal(
        ctrlYEvt.defaultPrevented,
        true,
        "Ctrl+Y must call preventDefault() even when canRedo() is false",
      );
      dsEmpty.dispose();
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("M8: CSS color, font-size, and font-family sanitization reject invalid hex, unsafe var() fallbacks, extreme sizes, and newlines", () => {
    assert.equal(sanitizeCssColor("#12345"), null, "5-digit hex must be rejected");
    assert.equal(sanitizeCssColor("#1234567"), null, "7-digit hex must be rejected");
    assert.equal(sanitizeCssColor("#abc"), "#abc");
    assert.equal(sanitizeCssColor("#abcd"), "#abcd");
    assert.equal(sanitizeCssColor("#2563eb"), "#2563eb");
    assert.equal(sanitizeCssColor("#2563eb80"), "#2563eb80");
    assert.equal(
      sanitizeCssColor("var(--arca-accent, #2563eb)"),
      "var(--arca-accent, #2563eb)",
    );
    assert.equal(
      sanitizeCssColor("var(--x, red !important)"),
      null,
      "var() fallback with !important must be rejected",
    );
    assert.equal(
      sanitizeCssColor("var(--x, red\nbackground:blue)"),
      null,
      "var() fallback with newline must be rejected",
    );

    const textId = idHex(9701);
    const snap = makeText(textId, "ABCD", [
      { key: "core.font-size", start: 0, end: 1, value: Cbor.text("9999999px") },
      { key: "core.font-size", start: 1, end: 2, value: Cbor.text("0px") },
      { key: "core.font-size", start: 2, end: 3, value: Cbor.text("999rem") },
      {
        key: "core.font-family",
        start: 3,
        end: 4,
        value: Cbor.text("Inter\nbackground:red"),
      },
    ]);
    const segs = splitArcaRichTextSegments(snap);
    assert.equal(segs.length, 4);
    assert.equal(segs[0]?.kind === "text" ? segs[0].marks.fontSize : null, "144px");
    assert.equal(segs[1]?.kind === "text" ? segs[1].marks.fontSize : "bad", null);
    assert.equal(segs[2]?.kind === "text" ? segs[2].marks.fontSize : null, "9rem");
    assert.equal(segs[3]?.kind === "text" ? segs[3].marks.fontFamily : "bad", null);
  });

  test("m1: ArcaUnknownBlockFallback subscribes to primary owned text and updates live", async () => {
    const customId = idHex(9801);
    const customTextId = idHex(9802);
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [customId],
      blocks: [
        makeBlock(customId, "acme.unregistered", {
          fields: [["text", ownedTextField(customTextId)]],
        }),
      ],
      texts: [makeText(customTextId, "FallbackBefore")],
    });
    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });
      assert.ok(mounted.container.textContent?.includes("FallbackBefore"));

      await act(async () => {
        ds.upsertText(makeText(customTextId, "FallbackAfter"));
      });
      assert.ok(
        mounted.container.textContent?.includes("FallbackAfter"),
        "ArcaUnknownBlockFallback must re-render when its primary owned text changes",
      );
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });
});
