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
  encodeHostStep,
  hexToFixedBytes,
  manifestJsonToCborValue,
  resolveDefinition,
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

import {
  ArcaReactStore,
  DEFAULT_ARCA_EMBED_PROVIDERS,
  resolveArcaEmbedPlayer,
  resolveArcaMediaUrlMode as resolveArcaMediaUrlModeFromRoot,
  type ArcaEmbedProviderId,
  type ArcaMediaUrlMode as ArcaMediaUrlModeFromRoot,
  type ArcaMediaUrlPolicyByDefinition as ArcaMediaUrlPolicyByDefinitionFromRoot,
} from "./index";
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
  initialFieldsForBlockSpec,
  normalizeColumnGroupWeights,
  readBlockStringField,
  readDomSelectionUtf16,
  resolveArcaMediaInfo,
  resolveArcaMediaUrlMode,
  sanitizeCssColor,
  sortExcalidrawElements,
  splitArcaRichTextSegments,
  type ArcaBlockDataSource,
  type ArcaBlockNodeSnapshot,
  type ArcaExcalidrawElement,
  type ArcaMediaUrlMode,
  type ArcaMediaUrlPolicy,
  type ArcaMediaUrlPolicyByDefinition,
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

describe("RBL2 51-family golden rendering E2E", () => {
  test("renders all 51 families from catalog-parity-v1-goldens.json inside <ArcaDocumentView /> without errors", async () => {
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
    assert.equal(goldens.families.length, 51);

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

describe("Wave 1 Block Library: Item 3 Media (alt, asset_ref, resolveAssetURL, responsive width) & Item 2 core.flow-block in Official FLOW Containers", () => {
  test("Item 3: core.image alt fallback preserves explicit empty string decorative alt, explicit alt, and fallback chain", async () => {
    const imgExplicitId = idHex(9901);
    const imgDecorativeId = idHex(9902);
    const imgFallbackId = idHex(9903);
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [imgExplicitId, imgDecorativeId, imgFallbackId],
      blocks: [
        makeBlock(imgExplicitId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/hero.png"))],
            ["alt", valField(Cbor.text("System architecture diagram"))],
            ["provider", valField(Cbor.text("AcmeCDN"))],
          ],
        }),
        makeBlock(imgDecorativeId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/divider.png"))],
            ["alt", valField(Cbor.text(""))],
            ["provider", valField(Cbor.text("AcmeCDN"))],
          ],
        }),
        makeBlock(imgFallbackId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/fallback.png"))],
            ["provider", valField(Cbor.text("FallbackProvider"))],
          ],
        }),
      ],
      texts: [],
    });

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });

      const imgExplicit = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${imgExplicitId}"] img[data-arca-image="true"]`,
      );
      const imgDecorative = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${imgDecorativeId}"] img[data-arca-image="true"]`,
      );
      const imgFallback = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${imgFallbackId}"] img[data-arca-image="true"]`,
      );

      assert.ok(imgExplicit);
      assert.equal(imgExplicit.getAttribute("alt"), "System architecture diagram");

      assert.ok(imgDecorative);
      assert.equal(
        imgDecorative.getAttribute("alt"),
        "",
        "explicit empty alt must be preserved as decorative WCAG alt=\"\" without falling back to provider/Image",
      );

      assert.ok(imgFallback);
      assert.equal(imgFallback.getAttribute("alt"), "FallbackProvider");
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("Item 3: asset_ref + resolveAssetURL precedence, metadata passing, strict http:/https: scheme rejection (javascript:/data:/blob:), and fallback", async () => {
    const imgAssetWinsId = idHex(9911);
    const imgJsRejectedId = idHex(9912);
    const imgDataRejectedId = idHex(9913);
    const videoAssetId = idHex(9914);
    const blobSha = new Uint8Array(32).fill(0xab);
    const blobRecord = Cbor.map([
      [Cbor.text("sha256"), Cbor.bytes(blobSha)],
      [Cbor.text("byte_length"), Cbor.uint(2048)],
      [Cbor.text("media_type"), Cbor.text("image/webp")],
      [Cbor.text("external_url"), Cbor.text("https://blob-fallback.example.com/ext.webp")],
    ]);

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [imgAssetWinsId, imgJsRejectedId, imgDataRejectedId, videoAssetId],
      blocks: [
        makeBlock(imgAssetWinsId, "core.image", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset://hero-v1"))],
            ["url", valField(Cbor.text("https://direct-url.example.com/old.png"))],
            ["blob", valField(blobRecord)],
          ],
        }),
        makeBlock(imgJsRejectedId, "core.image", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset://evil-js"))],
            ["url", valField(Cbor.text("https://safe-fallback.example.com/ok.png"))],
          ],
        }),
        makeBlock(imgDataRejectedId, "core.image", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset://evil-data"))],
            ["source_url", valField(Cbor.text("https://source-fallback.example.com/ok.png"))],
          ],
        }),
        makeBlock(videoAssetId, "core.video", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset://clip-42"))],
          ],
        }),
      ],
      texts: [],
    });

    const receivedMeta: Array<{
      readonly assetRef: string;
      readonly blockId: string;
      readonly typeId: string;
      readonly mediaType: string | null;
    }> = [];

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            isEditable: false,
            actions: {
              resolveAssetURL: (assetRef, meta) => {
                receivedMeta.push({ assetRef, ...meta });
                if (assetRef === "asset://hero-v1") {
                  return "https://signed.example.com/hero-v1.webp?sig=1";
                }
                if (assetRef === "asset://evil-js") {
                  return "javascript:alert(document.domain)";
                }
                if (assetRef === "asset://evil-data") {
                  return "data:image/svg+xml,<svg onload=alert(1)>";
                }
                if (assetRef === "asset://clip-42") {
                  return "https://signed.example.com/clip-42.mp4";
                }
                return null;
              },
              resolveBlobURL: () => "https://blob-resolver.example.com/unused.webp",
            },
          }),
        );
      });

      const imgWins = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${imgAssetWinsId}"] img`,
      );
      assert.equal(imgWins?.getAttribute("src"), "https://signed.example.com/hero-v1.webp?sig=1");

      const heroMeta = receivedMeta.find((m) => m.assetRef === "asset://hero-v1");
      assert.deepEqual(heroMeta, {
        assetRef: "asset://hero-v1",
        blockId: imgAssetWinsId,
        typeId: "core.image",
        mediaType: "image/webp",
      });

      const imgJs = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${imgJsRejectedId}"] img`,
      );
      assert.equal(
        imgJs?.getAttribute("src"),
        "https://safe-fallback.example.com/ok.png",
        "javascript: from resolveAssetURL must be rejected and fall back to validated url",
      );

      const imgData = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${imgDataRejectedId}"] img`,
      );
      assert.equal(
        imgData?.getAttribute("src"),
        "https://source-fallback.example.com/ok.png",
        "data: from resolveAssetURL must be rejected and fall back to validated source_url",
      );

      const videoEl = mounted.container.querySelector<HTMLVideoElement>(
        `[data-arca-block-id="${videoAssetId}"] video`,
      );
      assert.equal(videoEl?.getAttribute("src"), "https://signed.example.com/clip-42.mp4");
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("Item 3: <video> and <audio> forward non-empty alt as aria-label and omit aria-label when empty or absent", async () => {
    const videoWithAltId = idHex(9941);
    const videoEmptyAltId = idHex(9942);
    const audioWithAltId = idHex(9943);
    const audioNoAltId = idHex(9944);

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [videoWithAltId, videoEmptyAltId, audioWithAltId, audioNoAltId],
      blocks: [
        makeBlock(videoWithAltId, "core.video", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/demo.mp4"))],
            ["alt", valField(Cbor.text("Product walkthrough video"))],
          ],
        }),
        makeBlock(videoEmptyAltId, "core.video", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/ambient.mp4"))],
            ["alt", valField(Cbor.text(""))],
          ],
        }),
        makeBlock(audioWithAltId, "core.audio", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/ep1.mp3"))],
            ["alt", valField(Cbor.text("Podcast episode 1"))],
          ],
        }),
        makeBlock(audioNoAltId, "core.audio", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/ep2.mp3"))],
          ],
        }),
      ],
      texts: [],
    });

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });

      const videoWithAlt = mounted.container.querySelector<HTMLVideoElement>(
        `[data-arca-block-id="${videoWithAltId}"] video[data-arca-video="true"]`,
      );
      assert.equal(videoWithAlt?.getAttribute("aria-label"), "Product walkthrough video");

      const videoEmptyAlt = mounted.container.querySelector<HTMLVideoElement>(
        `[data-arca-block-id="${videoEmptyAltId}"] video[data-arca-video="true"]`,
      );
      assert.equal(videoEmptyAlt?.getAttribute("aria-label"), null);
      assert.equal(videoEmptyAlt?.getAttribute("aria-hidden"), null);

      const audioWithAlt = mounted.container.querySelector<HTMLAudioElement>(
        `[data-arca-block-id="${audioWithAltId}"] audio[data-arca-audio="true"]`,
      );
      assert.equal(audioWithAlt?.getAttribute("aria-label"), "Podcast episode 1");

      const audioNoAlt = mounted.container.querySelector<HTMLAudioElement>(
        `[data-arca-block-id="${audioNoAltId}"] audio[data-arca-audio="true"]`,
      );
      assert.equal(audioNoAlt?.getAttribute("aria-label"), null);
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("Item 3: responsive decimal_percent (50%, clamped 10%..100%) and positive_decimal px (480px, clamped 80..960px) widths + create specs", async () => {
    // Check initialFieldsForBlockSpec supports alt (including ""), assetRef, string/number width.
    const imgFields = initialFieldsForBlockSpec({
      kind: "image",
      alt: "",
      assetRef: "asset://spec-img",
      width: "50%",
    });
    assert.deepEqual(imgFields, [
      ["alt", Cbor.text("")],
      ["asset_ref", Cbor.text("asset://spec-img")],
      ["width", Cbor.text("50%")],
    ]);
    const videoNumWidthFields = initialFieldsForBlockSpec({
      kind: "video",
      alt: "Demo clip",
      width: 480,
    });
    assert.deepEqual(videoNumWidthFields, [
      ["alt", Cbor.text("Demo clip")],
      ["width", Cbor.text("480")],
    ]);

    const imgPctId = idHex(9921);
    const imgPctLowId = idHex(9922);
    const imgPctHighId = idHex(9923);
    const imgPxId = idHex(9924);
    const videoPctId = idHex(9925);
    const filePctId = idHex(9926);
    const embedPctId = idHex(9927);

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [
        imgPctId,
        imgPctLowId,
        imgPctHighId,
        imgPxId,
        videoPctId,
        filePctId,
        embedPctId,
      ],
      blocks: [
        makeBlock(imgPctId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/a.png"))],
            ["width", valField(Cbor.text("50%"))],
          ],
        }),
        makeBlock(imgPctLowId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/b.png"))],
            ["width", valField(Cbor.text("4%"))],
          ],
        }),
        makeBlock(imgPctHighId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/c.png"))],
            ["width", valField(Cbor.text("140%"))],
          ],
        }),
        makeBlock(imgPxId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://cdn.example.com/d.png"))],
            ["width", valField(Cbor.text("480"))],
          ],
        }),
        makeBlock(videoPctId, "core.video", {
          fields: [["width", valField(Cbor.text("75%"))]],
        }),
        makeBlock(filePctId, "core.file", {
          fields: [
            ["name", valField(Cbor.text("report.pdf"))],
            ["width", valField(Cbor.text("60%"))],
          ],
        }),
        makeBlock(embedPctId, "core.media-embed", {
          fields: [
            ["url", valField(Cbor.text("https://embed.example.com/view"))],
            ["width", valField(Cbor.text("85%"))],
          ],
        }),
      ],
      texts: [],
    });

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, { dataSource: ds, isEditable: false }),
        );
      });

      const figureWidth = (blockId: string): string =>
        mounted.container.querySelector<HTMLElement>(
          `[data-arca-block-id="${blockId}"] figure[data-arca-media-figure="true"]`,
        )?.style.width ?? "";

      assert.equal(figureWidth(imgPctId), "50%");
      assert.equal(figureWidth(imgPctLowId), "10%");
      assert.equal(figureWidth(imgPctHighId), "100%");
      assert.equal(figureWidth(imgPxId), "480px");
      assert.equal(figureWidth(videoPctId), "75%");
      assert.equal(figureWidth(filePctId), "60%");
      assert.equal(figureWidth(embedPctId), "85%");
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });

  test("Item 2 & Item 3 E2E on live WASM ArcaReactStore + ArcaEmbeddedBlockDataSource: custom core.flow-block inside official FLOW containers + media createBlock", async () => {
    const store = ArcaReactStore.create({
      documentIdHex: idHex(9931),
      scopeIdHex: idHex(9932),
      actorIdHex: idHex(9933),
    });
    const customFlowManifest = manifestJsonToCborValue({
      manifest_format: 1,
      type_id: "acme.flow-widget",
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {
        label: {
          kind: "profile_state",
          state_class: "replicated",
          required: true,
          immutable: false,
          value_schema: { type: "text", max_bytes: 128 },
        },
      },
      slots: {},
      commands: [],
      anchors: [],
      capabilities: ["core.flow-block"],
      migration_policy: "explicit_only",
    });

    let ds: ReturnType<typeof createArcaEmbeddedBlockDataSource> | null = null;
    const mounted = mount();
    try {
      store.transactHostCommand(
        false,
        encodeHostStep({
          kind: "appendRegistryDefinitions",
          definitions: [customFlowManifest],
        }),
      );
      ds = createArcaEmbeddedBlockDataSource(store);

      // Create official FLOW containers and attach acme.flow-widget inside each!
      const callout = await ds.createBlock({ kind: "callout", variant: "info" });
      const quote = await ds.createBlock({ kind: "blockquote" });
      const details = await ds.createBlock({ kind: "details", summaryText: "More" });
      const cols = await ds.createBlock({ kind: "column-group", columnCount: 2 });
      const footnote = await ds.createBlock({ kind: "footnote-definition", identifier: "fn1" });
      const table = await ds.createBlock({ kind: "table", rows: 1, columns: 1, headerRow: false });

      const tableBlock = ds.getBlock(table.blockId)!;
      const firstColId = tableBlock.slots.get("columns")![0]!;
      const firstRowId = tableBlock.slots.get("rows")![0]!;
      const firstColGroupColId = cols.childBlockIds![0]!;

      const containerTargets: Array<{ readonly label: string; readonly target: PlacementTarget }> = [
        { label: "in-callout", target: { kind: "slot", parentIdHex: callout.blockId, slot: "content" } },
        { label: "in-blockquote", target: { kind: "slot", parentIdHex: quote.blockId, slot: "content" } },
        { label: "in-details", target: { kind: "slot", parentIdHex: details.blockId, slot: "content" } },
        { label: "in-column", target: { kind: "slot", parentIdHex: firstColGroupColId, slot: "content" } },
        { label: "in-footnote", target: { kind: "slot", parentIdHex: footnote.blockId, slot: "content" } },
        { label: "in-table-cell", target: { kind: "slot", parentIdHex: firstRowId, slot: `cell:${firstColId}` } },
      ];

      for (const entry of containerTargets) {
        await ds.createBlock(
          {
            kind: "custom",
            typeId: "acme.flow-widget",
            initialFields: [["label", Cbor.text(entry.label)]],
          },
          { target: entry.target },
        );
      }

      // Also create an official core.image via createBlock with alt, assetRef, and responsive width "50%".
      const img = await ds.createBlock({
        kind: "image",
        alt: "Live WASM image",
        assetRef: "asset://wasm-hero",
        width: "50%",
      });

      const registry = createStandardArcaBlockRegistry();
      registry.register("acme.flow-widget", (ctx) =>
        createElement(
          "div",
          {
            "data-arca-block-id": ctx.blockId,
            "data-arca-block-type": ctx.block.typeId,
            "data-acme-widget": "true",
          },
          readBlockStringField(ctx.block, "label") ?? "",
        ),
      );

      const localState = new ArcaBlockLocalState();
      localState.setDetailsOpen(details.blockId, true);

      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds!,
            registry,
            localState,
            isEditable: false,
            actions: {
              resolveAssetURL: (ref) =>
                ref === "asset://wasm-hero" ? "https://assets.example.com/wasm-hero.png" : null,
            },
          }),
        );
      });

      for (const entry of containerTargets) {
        assert.ok(
          mounted.container.textContent?.includes(entry.label),
          `Expected custom core.flow-block widget ${entry.label} to render inside official FLOW container`,
        );
      }

      const liveImg = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${img.blockId}"] img[data-arca-image="true"]`,
      );
      const liveFig = mounted.container.querySelector<HTMLElement>(
        `[data-arca-block-id="${img.blockId}"] figure[data-arca-media-figure="true"]`,
      );
      assert.equal(liveImg?.getAttribute("src"), "https://assets.example.com/wasm-hero.png");
      assert.equal(liveImg?.getAttribute("alt"), "Live WASM image");
      assert.equal(liveFig?.style.width, "50%");

      // Also verify resolveArcaMediaInfo directly for null-safe typing.
      assert.equal(typeof resolveArcaMediaInfo, "function");
      assert.equal(typeof resolveDefinition, "function");
    } finally {
      await mounted.unmount();
      ds?.dispose();
      store.free();
    }
  });

  test("Wave A Item 17: ArcaTocBlock renders sanitized optional color and rejects CSS injection payloads", async () => {
    const plainTocId = idHex(9301);
    const hexTocId = idHex(9302);
    const rgbTocId = idHex(9303);
    const unsafeTocId = idHex(9304);
    const headingId = idHex(9305);
    const headingTextId = idHex(9306);

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [plainTocId, hexTocId, rgbTocId, unsafeTocId, headingId],
      blocks: [
        makeBlock(plainTocId, "core.toc"),
        makeBlock(hexTocId, "core.toc", {
          fields: [["color", valField(Cbor.text("#2563eb"))]],
        }),
        makeBlock(rgbTocId, "core.toc", {
          fields: [["color", valField(Cbor.text("rgb(16, 185, 129)"))]],
        }),
        makeBlock(unsafeTocId, "core.toc", {
          fields: [
            ["color", valField(Cbor.text("red; background: url(javascript:alert(1))"))],
          ],
        }),
        makeBlock(headingId, "core.heading", {
          fields: [
            ["level", valField(Cbor.int(1))],
            ["text", ownedTextField(headingTextId)],
          ],
        }),
      ],
      texts: [makeText(headingTextId, "Overview")],
    });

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

      const plainNav = mounted.container.querySelector<HTMLElement>(
        `nav[data-arca-block-id="${plainTocId}"]`,
      );
      const hexNav = mounted.container.querySelector<HTMLElement>(
        `nav[data-arca-block-id="${hexTocId}"]`,
      );
      const rgbNav = mounted.container.querySelector<HTMLElement>(
        `nav[data-arca-block-id="${rgbTocId}"]`,
      );
      const unsafeNav = mounted.container.querySelector<HTMLElement>(
        `nav[data-arca-block-id="${unsafeTocId}"]`,
      );

      assert.ok(plainNav && hexNav && rgbNav && unsafeNav);
      assert.equal(plainNav.getAttribute("data-arca-toc-color"), null);
      assert.equal(plainNav.style.color, "");

      assert.equal(hexNav.getAttribute("data-arca-toc-color"), "#2563eb");
      assert.equal(hexNav.style.color, "rgb(37, 99, 235)");

      assert.equal(rgbNav.getAttribute("data-arca-toc-color"), "rgb(16, 185, 129)");
      assert.equal(rgbNav.style.color, "rgb(16, 185, 129)");

      // Unsafe CSS payload must be dropped completely.
      assert.equal(unsafeNav.getAttribute("data-arca-toc-color"), null);
      assert.equal(unsafeNav.style.color, "");

      // Unstyled mode keeps data-arca-toc-color sanitized and emits zero inline styles.
      const unstyledMounted = mount();
      try {
        await act(async () => {
          unstyledMounted.root.render(
            createElement(ArcaDocumentView, {
              dataSource: ds,
              isEditable: false,
              unstyled: true,
            }),
          );
        });
        const unstyledHexNav = unstyledMounted.container.querySelector<HTMLElement>(
          `nav[data-arca-block-id="${hexTocId}"]`,
        );
        const unstyledUnsafeNav = unstyledMounted.container.querySelector<HTMLElement>(
          `nav[data-arca-block-id="${unsafeTocId}"]`,
        );
        assert.equal(unstyledHexNav?.getAttribute("data-arca-toc-color"), "#2563eb");
        assert.equal(unstyledHexNav?.getAttribute("style"), null);
        assert.equal(unstyledUnsafeNav?.getAttribute("data-arca-toc-color"), null);
      } finally {
        await unstyledMounted.unmount();
      }
    } finally {
      await mounted.unmount();
    }
  });

  test("Wave B Item 3b (probe-06-external-url-guard renderer): mediaUrlPolicy 'asset-ref-only', 'resolved-only', and default 'allow-external' across all 5 media block renderers", async () => {
    const imgId = idHex(9501);
    const vidId = idHex(9502);
    const audId = idHex(9503);
    const fileId = idHex(9504);
    const embedId = idHex(9505);
    const imgWithAssetId = idHex(9506);
    const vidWithAssetId = idHex(9507);
    const audWithAssetId = idHex(9508);
    const fileWithAssetId = idHex(9509);
    const embedWithAssetId = idHex(9510);
    const imgUnsafeAssetId = idHex(9511);

    const blobField = valField(
      Cbor.map([
        [Cbor.text("sha256"), Cbor.bytes(new Uint8Array(32).fill(0x5a))],
        [Cbor.text("byte_length"), Cbor.uint(2048)],
        [Cbor.text("media_type"), Cbor.text("image/png")],
        [Cbor.text("external_url"), Cbor.text("https://blob-external.example/leak.png")],
      ]),
    );

    const externalOnlyDs = new ArcaInMemoryBlockDataSource({
      rootChildren: [imgId, vidId, audId, fileId, embedId],
      blocks: [
        makeBlock(imgId, "core.image", {
          fields: [
            ["url", valField(Cbor.text("https://external.example/img.png"))],
            ["source_url", valField(Cbor.text("https://source.example/img.png"))],
            ["blob", blobField],
            ["alt", valField(Cbor.text("External image"))],
          ],
        }),
        makeBlock(vidId, "core.video", {
          fields: [
            ["url", valField(Cbor.text("https://external.example/vid.mp4"))],
            ["source_url", valField(Cbor.text("https://source.example/vid.mp4"))],
            ["blob", blobField],
          ],
        }),
        makeBlock(audId, "core.audio", {
          fields: [
            ["url", valField(Cbor.text("https://external.example/aud.mp3"))],
            ["source_url", valField(Cbor.text("https://source.example/aud.mp3"))],
            ["blob", blobField],
          ],
        }),
        makeBlock(fileId, "core.file", {
          fields: [
            ["name", valField(Cbor.text("report.pdf"))],
            ["url", valField(Cbor.text("https://external.example/report.pdf"))],
            ["source_url", valField(Cbor.text("https://source.example/report.pdf"))],
            ["blob", blobField],
          ],
        }),
        makeBlock(embedId, "core.media-embed", {
          fields: [
            ["provider", valField(Cbor.text("YouTube"))],
            ["url", valField(Cbor.text("https://external.example/embed/123"))],
            ["source_url", valField(Cbor.text("https://source.example/embed/123"))],
          ],
        }),
      ],
    });

    const assetRefDs = new ArcaInMemoryBlockDataSource({
      rootChildren: [
        imgWithAssetId,
        vidWithAssetId,
        audWithAssetId,
        fileWithAssetId,
        embedWithAssetId,
        imgUnsafeAssetId,
      ],
      blocks: [
        makeBlock(imgWithAssetId, "core.image", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset:img-1"))],
            ["url", valField(Cbor.text("https://external.example/should-ignore.png"))],
            ["alt", valField(Cbor.text("Trusted image"))],
          ],
        }),
        makeBlock(vidWithAssetId, "core.video", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset:vid-1"))],
            ["url", valField(Cbor.text("https://external.example/should-ignore.mp4"))],
          ],
        }),
        makeBlock(audWithAssetId, "core.audio", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset:aud-1"))],
            ["url", valField(Cbor.text("https://external.example/should-ignore.mp3"))],
          ],
        }),
        makeBlock(fileWithAssetId, "core.file", {
          fields: [
            ["name", valField(Cbor.text("safe.pdf"))],
            ["asset_ref", valField(Cbor.text("asset:file-1"))],
            ["url", valField(Cbor.text("https://external.example/should-ignore.pdf"))],
          ],
        }),
        makeBlock(embedWithAssetId, "core.media-embed", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset:embed-1"))],
            ["url", valField(Cbor.text("https://external.example/should-ignore-embed"))],
          ],
        }),
        makeBlock(imgUnsafeAssetId, "core.image", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset:unsafe-js"))],
            ["url", valField(Cbor.text("https://external.example/fallback-must-not-fire.png"))],
          ],
        }),
      ],
    });

    const mounted = mount();
    try {
      // 1. mediaUrlPolicy: "asset-ref-only" with NO asset_ref (only url/source_url/blob/resolveBlobURL)
      const assetOnlyPolicy: ArcaMediaUrlPolicy = "asset-ref-only";
      let blobResolverCalls = 0;
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: externalOnlyDs,
            isEditable: false,
            actions: {
              mediaUrlPolicy: assetOnlyPolicy,
              resolveAssetURL: (ref) => `https://assets.internal.test/${ref}`,
              resolveBlobURL: () => {
                blobResolverCalls += 1;
                return "blob:https://app.internal.test/5a5a5a";
              },
            },
          }),
        );
      });

      assert.equal(
        blobResolverCalls,
        0,
        "asset-ref-only must NEVER invoke resolveBlobURL",
      );
      assert.equal(mounted.container.querySelectorAll("img").length, 0);
      assert.equal(mounted.container.querySelectorAll("video").length, 0);
      assert.equal(mounted.container.querySelectorAll("audio").length, 0);
      assert.equal(mounted.container.querySelectorAll("iframe").length, 0);
      assert.equal(mounted.container.querySelectorAll("a[href]").length, 0);
      assert.equal(
        mounted.container.innerHTML.includes("external.example"),
        false,
        "asset-ref-only must never leak external url into DOM attributes or displayUrl",
      );
      assert.equal(
        mounted.container.innerHTML.includes("source.example"),
        false,
        "asset-ref-only must never leak source_url into DOM",
      );
      assert.equal(
        mounted.container.innerHTML.includes("blob-external.example"),
        false,
        "asset-ref-only must never leak blob.external_url into DOM",
      );
      assert.equal(
        mounted.container.innerHTML.includes("blob:"),
        false,
        "asset-ref-only must never display blob: placeholder URLs",
      );
      assert.ok(
        mounted.container.querySelector(
          `[data-arca-block-id="${imgId}"] [data-arca-media-placeholder="true"]`,
        ),
        "blocked image must render safe placeholder",
      );

      // 2. mediaUrlPolicy: "asset-ref-only" WITH asset_ref -> resolves ONLY through resolveAssetURL
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: assetRefDs,
            isEditable: false,
            actions: {
              mediaUrlPolicy: "asset-ref-only",
              resolveAssetURL: (ref) =>
                ref === "asset:unsafe-js"
                  ? "javascript:alert(1)"
                  : `https://assets.internal.test/${encodeURIComponent(ref)}`,
              resolveBlobURL: () => {
                blobResolverCalls += 1;
                return "blob:https://app.internal.test/should-not-call";
              },
            },
          }),
        );
      });

      assert.equal(blobResolverCalls, 0);
      assert.equal(
        mounted.container
          .querySelector<HTMLImageElement>(
            `[data-arca-block-id="${imgWithAssetId}"] img[data-arca-image="true"]`,
          )
          ?.getAttribute("src"),
        "https://assets.internal.test/asset%3Aimg-1",
      );
      assert.equal(
        mounted.container
          .querySelector<HTMLVideoElement>(
            `[data-arca-block-id="${vidWithAssetId}"] video[data-arca-video="true"]`,
          )
          ?.getAttribute("src"),
        "https://assets.internal.test/asset%3Avid-1",
      );
      assert.equal(
        mounted.container
          .querySelector<HTMLAudioElement>(
            `[data-arca-block-id="${audWithAssetId}"] audio[data-arca-audio="true"]`,
          )
          ?.getAttribute("src"),
        "https://assets.internal.test/asset%3Aaud-1",
      );
      assert.equal(
        mounted.container
          .querySelector<HTMLAnchorElement>(
            `[data-arca-block-id="${fileWithAssetId}"] a[data-arca-media-open="true"]`,
          )
          ?.getAttribute("href"),
        "https://assets.internal.test/asset%3Afile-1",
      );
      assert.equal(
        mounted.container
          .querySelector<HTMLAnchorElement>(
            `[data-arca-block-id="${embedWithAssetId}"] a[data-arca-media-open="true"]`,
          )
          ?.getAttribute("href"),
        "https://assets.internal.test/asset%3Aembed-1",
      );
      // Unsafe resolveAssetURL output must NOT fall back to external url; renders placeholder instead.
      assert.equal(
        mounted.container.querySelector(
          `[data-arca-block-id="${imgUnsafeAssetId}"] img`,
        ),
        null,
      );
      assert.ok(
        mounted.container.querySelector(
          `[data-arca-block-id="${imgUnsafeAssetId}"] [data-arca-media-placeholder="true"]`,
        ),
      );
      assert.equal(mounted.container.innerHTML.includes("external.example"), false);

      // 3. mediaUrlPolicy: "resolved-only" -> blocks url/source_url/blob.external_url, allows resolveBlobURL & resolveAssetURL
      const resolvedOnlyPolicy: ArcaMediaUrlPolicy = "resolved-only";
      let resolvedOnlyBlobCalls = 0;
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: externalOnlyDs,
            isEditable: false,
            actions: {
              mediaUrlPolicy: resolvedOnlyPolicy,
              resolveBlobURL: (_sha, _mime) => {
                resolvedOnlyBlobCalls += 1;
                return "blob:https://app.internal.test/resolved-blob";
              },
            },
          }),
        );
      });

      assert.ok(
        resolvedOnlyBlobCalls >= 4,
        "resolved-only must allow resolveBlobURL for blocks with blob metadata",
      );
      assert.equal(
        mounted.container
          .querySelector<HTMLImageElement>(
            `[data-arca-block-id="${imgId}"] img[data-arca-image="true"]`,
          )
          ?.getAttribute("src"),
        "blob:https://app.internal.test/resolved-blob",
      );
      // core.media-embed has no blob and no asset_ref -> blocked cleanly with zero <a href>
      assert.equal(
        mounted.container.querySelector(
          `[data-arca-block-id="${embedId}"] a[href]`,
        ),
        null,
      );
      assert.equal(mounted.container.innerHTML.includes("external.example"), false);
      assert.equal(mounted.container.innerHTML.includes("source.example"), false);
      assert.equal(mounted.container.innerHTML.includes("blob-external.example"), false);

      // 4. Default (omitted / "allow-external") preserves 100% backward compatibility
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: externalOnlyDs,
            isEditable: false,
          }),
        );
      });
      assert.equal(
        mounted.container
          .querySelector<HTMLImageElement>(
            `[data-arca-block-id="${imgId}"] img[data-arca-image="true"]`,
          )
          ?.getAttribute("src"),
        "https://external.example/img.png",
      );
      assert.equal(
        mounted.container
          .querySelector<HTMLAnchorElement>(
            `[data-arca-block-id="${embedId}"] a[data-arca-media-open="true"]`,
          )
          ?.getAttribute("href"),
        "https://external.example/embed/123",
      );
    } finally {
      await mounted.unmount();
      externalOnlyDs.dispose();
      assetRefDs.dispose();
    }
  });

  test("Wave E Addendum F: per-definition mediaUrlPolicy allows external core.video & core.media-embed while locking core.image/core.audio/core.file to asset_ref only, with versioned precedence and prototype-key safety", async () => {
    // Re-export parity between @arca9/react root and @arca9/react/blocks.
    assert.equal(resolveArcaMediaUrlModeFromRoot, resolveArcaMediaUrlMode);
    const rootModeCheck: ArcaMediaUrlModeFromRoot = "asset-ref-only";
    const rootPolicyCheck: ArcaMediaUrlPolicyByDefinitionFromRoot = {
      default: rootModeCheck,
      byDefinition: {
        "core.video": "allow-external",
        "core.media-embed": "allow-external",
      },
    };
    const perDefPolicy: ArcaMediaUrlPolicy = rootPolicyCheck;

    // 1. Direct helper precedence & fail-closed edge cases.
    assert.equal(resolveArcaMediaUrlMode(undefined, "core.image", 1), "allow-external");
    assert.equal(resolveArcaMediaUrlMode("asset-ref-only", "core.video", 1), "asset-ref-only");
    assert.equal(resolveArcaMediaUrlMode("resolved-only", "core.video", 1), "resolved-only");
    assert.equal(
      resolveArcaMediaUrlMode("malformed-mode" as unknown as ArcaMediaUrlMode, "core.image", 1),
      "asset-ref-only",
      "malformed string mode must fail closed to asset-ref-only",
    );
    assert.equal(
      resolveArcaMediaUrlMode(
        {
          default: "asset-ref-only",
          byDefinition: {
            "core.video": "allow-external",
            "core.video@2": "resolved-only",
          },
        },
        "core.video",
        2,
      ),
      "resolved-only",
      "exact typeId@schemaVersion entry must take precedence over bare typeId",
    );
    assert.equal(
      resolveArcaMediaUrlMode(
        {
          default: "asset-ref-only",
          byDefinition: {
            "core.video": "allow-external",
            "core.video@2": "resolved-only",
          },
        },
        "core.video",
        1,
      ),
      "allow-external",
      "unmatched schemaVersion must fall back to bare typeId entry",
    );
    // Prototype-key safety: inherited Object.prototype keys must never match byDefinition.
    assert.equal(resolveArcaMediaUrlMode(perDefPolicy, "toString", 1), "asset-ref-only");
    assert.equal(resolveArcaMediaUrlMode(perDefPolicy, "__proto__", 1), "asset-ref-only");
    assert.equal(resolveArcaMediaUrlMode(perDefPolicy, "constructor", 1), "asset-ref-only");
    assert.equal(
      resolveArcaMediaUrlMode(
        {
          default: "allow-external",
          byDefinition: {
            "core.image": "not-a-valid-mode" as unknown as ArcaMediaUrlMode,
          },
        },
        "core.image",
        1,
      ),
      "asset-ref-only",
      "malformed byDefinition mode must fail closed to asset-ref-only",
    );
    assert.equal(
      resolveArcaMediaUrlMode(
        { default: "bad-default" as unknown as ArcaMediaUrlMode },
        "core.image",
        1,
      ),
      "asset-ref-only",
      "malformed default mode must fail closed to asset-ref-only",
    );

    // 2. Single-document rendering test mixing all 5 block types under Addendum F policy.
    const extImgId = idHex(9601);
    const assetImgId = idHex(9602);
    const extAudioId = idHex(9603);
    const extFileId = idHex(9604);
    const ytVideoId = idHex(9605);
    const embedId = idHex(9606);
    const videoV2BlockedId = idHex(9607);

    const blobField = valField(
      Cbor.map([
        [Cbor.text("sha256"), Cbor.bytes(new Uint8Array(32).fill(0x7c))],
        [Cbor.text("byte_length"), Cbor.uint(4096)],
        [Cbor.text("media_type"), Cbor.text("image/png")],
        [Cbor.text("external_url"), Cbor.text("https://blocked-blob.example/leak.png")],
      ]),
    );

    const singleDocDs = new ArcaInMemoryBlockDataSource({
      rootChildren: [
        extImgId,
        assetImgId,
        extAudioId,
        extFileId,
        ytVideoId,
        embedId,
        videoV2BlockedId,
      ],
      blocks: [
        makeBlock(extImgId, "core.image", {
          schemaVersion: 1,
          fields: [
            ["url", valField(Cbor.text("https://blocked-img.example/pic.png"))],
            ["source_url", valField(Cbor.text("https://blocked-img-src.example/pic.png"))],
            ["blob", blobField],
            ["alt", valField(Cbor.text("Blocked external image"))],
          ],
        }),
        makeBlock(assetImgId, "core.image", {
          schemaVersion: 1,
          fields: [
            ["asset_ref", valField(Cbor.text("asset:hero-1"))],
            ["url", valField(Cbor.text("https://ignored-img.example/should-not-render.png"))],
            ["alt", valField(Cbor.text("Allowed internal asset image"))],
          ],
        }),
        makeBlock(extAudioId, "core.audio", {
          schemaVersion: 1,
          fields: [
            ["url", valField(Cbor.text("https://blocked-audio.example/track.mp3"))],
            ["blob", blobField],
          ],
        }),
        makeBlock(extFileId, "core.file", {
          schemaVersion: 1,
          fields: [
            ["name", valField(Cbor.text("blocked.pdf"))],
            ["url", valField(Cbor.text("https://blocked-file.example/blocked.pdf"))],
            ["blob", blobField],
          ],
        }),
        makeBlock(ytVideoId, "core.video", {
          schemaVersion: 1,
          fields: [
            ["provider", valField(Cbor.text("YouTube"))],
            ["url", valField(Cbor.text("https://www.youtube.com/watch?v=dQw4w9WgXcQ"))],
          ],
        }),
        makeBlock(embedId, "core.media-embed", {
          schemaVersion: 1,
          fields: [
            ["provider", valField(Cbor.text("YouTube"))],
            ["url", valField(Cbor.text("https://www.youtube.com/embed/dQw4w9WgXcQ"))],
          ],
        }),
        makeBlock(videoV2BlockedId, "core.video", {
          schemaVersion: 2,
          fields: [
            ["url", valField(Cbor.text("https://blocked-video-v2.example/clip.mp4"))],
          ],
        }),
      ],
    });

    const mounted = mount();
    try {
      let blobCalls = 0;
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: singleDocDs,
            isEditable: false,
            actions: {
              mediaUrlPolicy: {
                default: "asset-ref-only",
                byDefinition: {
                  "core.video": "allow-external",
                  "core.video@2": "asset-ref-only",
                  "core.media-embed": "allow-external",
                },
              },
              resolveAssetURL: (ref) =>
                `https://assets.internal.test/${encodeURIComponent(ref)}`,
              resolveBlobURL: () => {
                blobCalls += 1;
                return "blob:https://app.internal.test/should-not-fire";
              },
            },
          }),
        );
      });

      assert.equal(
        blobCalls,
        0,
        "asset-ref-only default blocks must never invoke resolveBlobURL",
      );

      // 1) core.image with ONLY external url -> NO <img>, placeholder rendered, zero URL leak
      const extImgNode = mounted.container.querySelector(
        `[data-arca-block-id="${extImgId}"]`,
      )!;
      assert.equal(extImgNode.querySelector("img"), null);
      assert.equal(extImgNode.querySelector("a[href]"), null);
      assert.ok(extImgNode.querySelector('[data-arca-media-placeholder="true"]'));
      assert.equal(extImgNode.innerHTML.includes("blocked-img.example"), false);
      assert.equal(extImgNode.innerHTML.includes("blocked-img-src.example"), false);
      assert.equal(extImgNode.innerHTML.includes("blocked-blob.example"), false);

      // 2) core.image with asset_ref -> <img> strictly through resolveAssetURL
      const assetImgEl = mounted.container.querySelector<HTMLImageElement>(
        `[data-arca-block-id="${assetImgId}"] img[data-arca-image="true"]`,
      );
      assert.equal(
        assetImgEl?.getAttribute("src"),
        "https://assets.internal.test/asset%3Ahero-1",
      );
      assert.equal(
        mounted.container.innerHTML.includes("ignored-img.example"),
        false,
      );

      // 3) core.audio and core.file with ONLY external url -> NO <audio>, NO <a href>, zero leak
      const extAudioNode = mounted.container.querySelector(
        `[data-arca-block-id="${extAudioId}"]`,
      )!;
      assert.equal(extAudioNode.querySelector("audio"), null);
      assert.equal(extAudioNode.querySelector("a[href]"), null);
      assert.equal(extAudioNode.innerHTML.includes("blocked-audio.example"), false);

      const extFileNode = mounted.container.querySelector(
        `[data-arca-block-id="${extFileId}"]`,
      )!;
      assert.equal(extFileNode.querySelector("a[href]"), null);
      assert.equal(extFileNode.innerHTML.includes("blocked-file.example"), false);

      // 4) YouTube core.video@1 -> sandboxed YouTube iframe player (NOT broken <video>) & link rendered!
      assert.equal(
        mounted.container.querySelector(
          `[data-arca-block-id="${ytVideoId}"] video[data-arca-video="true"]`,
        ),
        null,
      );
      const ytVideoIframe = mounted.container.querySelector<HTMLIFrameElement>(
        `[data-arca-block-id="${ytVideoId}"] iframe[data-arca-embed-iframe="true"]`,
      );
      assert.equal(
        ytVideoIframe?.getAttribute("src"),
        "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
      );
      assert.equal(ytVideoIframe?.getAttribute("data-arca-embed-provider"), "youtube");
      assert.equal(
        mounted.container
          .querySelector<HTMLAnchorElement>(
            `[data-arca-block-id="${ytVideoId}"] a[data-arca-media-open="true"]`,
          )
          ?.getAttribute("href"),
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
      );

      // 5) core.media-embed@1 -> sandboxed YouTube iframe player & external embed link rendered!
      const embedIframe = mounted.container.querySelector<HTMLIFrameElement>(
        `[data-arca-block-id="${embedId}"] iframe[data-arca-embed-iframe="true"]`,
      );
      assert.equal(
        embedIframe?.getAttribute("src"),
        "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ",
      );
      assert.equal(embedIframe?.getAttribute("data-arca-embed-provider"), "youtube");
      assert.equal(
        mounted.container
          .querySelector<HTMLAnchorElement>(
            `[data-arca-block-id="${embedId}"] a[data-arca-media-open="true"]`,
          )
          ?.getAttribute("href"),
        "https://www.youtube.com/embed/dQw4w9WgXcQ",
      );

      // 6) core.video@2 overridden by exact versioned key "core.video@2": "asset-ref-only" -> blocked!
      const videoV2Node = mounted.container.querySelector(
        `[data-arca-block-id="${videoV2BlockedId}"]`,
      )!;
      assert.equal(videoV2Node.querySelector("video"), null);
      assert.equal(videoV2Node.querySelector("iframe"), null);
      assert.equal(videoV2Node.querySelector("a[href]"), null);
      assert.equal(videoV2Node.innerHTML.includes("blocked-video-v2.example"), false);
    } finally {
      await mounted.unmount();
      singleDocDs.dispose();
    }
  });

  test("Alpha.5 Item 1: core.video and core.media-embed render YouTube/Vimeo/Loom/Figma sandboxed iframes, asset_ref/mp4 <video>, and link-card-only for non-allowlisted hosts", async () => {
    assert.deepEqual([...DEFAULT_ARCA_EMBED_PROVIDERS], ["youtube", "vimeo", "loom", "figma"]);

    // Unit checks on resolveArcaEmbedPlayer (strict allowlist + fail-closed spoofing)
    assert.equal(
      resolveArcaEmbedPlayer("https://youtu.be/dQw4w9WgXcQ?t=1m30s")?.embedUrl,
      "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ?start=90",
    );
    assert.equal(
      resolveArcaEmbedPlayer("https://vimeo.com/123456789/abcdef1234")?.embedUrl,
      "https://player.vimeo.com/video/123456789?h=abcdef1234",
    );
    assert.equal(
      resolveArcaEmbedPlayer("https://www.loom.com/share/0123456789abcdef0123456789abcdef")?.embedUrl,
      "https://www.loom.com/embed/0123456789abcdef0123456789abcdef",
    );
    assert.equal(
      resolveArcaEmbedPlayer("https://www.figma.com/design/abc123/Brand-Kit?node-id=1-2")?.embedUrl,
      "https://www.figma.com/embed?embed_host=arca9&url=https%3A%2F%2Fwww.figma.com%2Fdesign%2Fabc123%2FBrand-Kit%3Fnode-id%3D1-2",
    );
    // Fail-closed spoofing & dangerous schemes
    assert.equal(resolveArcaEmbedPlayer("https://evil-youtube.com/watch?v=dQw4w9WgXcQ"), null);
    assert.equal(resolveArcaEmbedPlayer("https://youtube.com.evil.com/watch?v=dQw4w9WgXcQ"), null);
    assert.equal(resolveArcaEmbedPlayer("https://user:pass@www.youtube.com/watch?v=dQw4w9WgXcQ"), null);
    assert.equal(resolveArcaEmbedPlayer("javascript:alert(1)"), null);
    assert.equal(resolveArcaEmbedPlayer("data:text/html,<script>alert(1)</script>"), null);
    assert.equal(
      resolveArcaEmbedPlayer("https://www.figma.com/embed?url=https://evil.example/file/abc"),
      null,
    );
    assert.equal(
      resolveArcaEmbedPlayer("https://www.youtube.com/watch?v=dQw4w9WgXcQ", []),
      null,
    );
    assert.equal(
      resolveArcaEmbedPlayer("https://www.youtube.com/watch?v=dQw4w9WgXcQ", ["vimeo"]),
      null,
    );

    const ytId = idHex(10901);
    const vimeoId = idHex(10902);
    const loomId = idHex(10903);
    const figmaId = idHex(10904);
    const assetVideoId = idHex(10905);
    const mp4VideoId = idHex(10906);
    const unknownVideoId = idHex(10907);
    const unknownEmbedId = idHex(10908);

    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [
        ytId,
        vimeoId,
        loomId,
        figmaId,
        assetVideoId,
        mp4VideoId,
        unknownVideoId,
        unknownEmbedId,
      ],
      blocks: [
        makeBlock(ytId, "core.video", {
          fields: [["url", valField(Cbor.text("https://youtu.be/dQw4w9WgXcQ"))]],
        }),
        makeBlock(vimeoId, "core.video", {
          fields: [["url", valField(Cbor.text("https://vimeo.com/76979871"))]],
        }),
        makeBlock(loomId, "core.media-embed", {
          fields: [
            ["url", valField(Cbor.text("https://www.loom.com/share/0123456789abcdef0123456789abcdef"))],
          ],
        }),
        makeBlock(figmaId, "core.media-embed", {
          fields: [
            ["url", valField(Cbor.text("https://www.figma.com/file/xyz789/Guide"))],
          ],
        }),
        makeBlock(assetVideoId, "core.video", {
          fields: [
            ["asset_ref", valField(Cbor.text("asset:clip-1"))],
            ["url", valField(Cbor.text("https://youtu.be/dQw4w9WgXcQ"))],
          ],
        }),
        makeBlock(mp4VideoId, "core.video", {
          fields: [["url", valField(Cbor.text("https://cdn.example.com/reel.mp4"))]],
        }),
        makeBlock(unknownVideoId, "core.video", {
          fields: [["url", valField(Cbor.text("https://untrusted.example/watch/999"))]],
        }),
        makeBlock(unknownEmbedId, "core.media-embed", {
          fields: [["url", valField(Cbor.text("https://untrusted.example/embed/999"))]],
        }),
      ],
      texts: [],
    });

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            isEditable: false,
            actions: {
              mediaUrlPolicy: {
                default: "asset-ref-only",
                byDefinition: {
                  "core.video": "allow-external",
                  "core.media-embed": "allow-external",
                },
              },
              resolveAssetURL: (ref) => `https://storage.internal.test/${encodeURIComponent(ref)}`,
            },
          }),
        );
      });

      // 4 allowlisted providers -> sandboxed iframe, NO autoplay, NO <video>
      for (const [id, provider, expectedPrefix] of [
        [ytId, "youtube", "https://www.youtube-nocookie.com/embed/dQw4w9WgXcQ"],
        [vimeoId, "vimeo", "https://player.vimeo.com/video/76979871"],
        [loomId, "loom", "https://www.loom.com/embed/0123456789abcdef0123456789abcdef"],
        [figmaId, "figma", "https://www.figma.com/embed?embed_host=arca9&url="],
      ] as const) {
        const node = mounted.container.querySelector(`[data-arca-block-id="${id}"]`)!;
        assert.equal(node.querySelector("video"), null);
        const iframe = node.querySelector<HTMLIFrameElement>(
          'iframe[data-arca-embed-iframe="true"]',
        );
        assert.ok(iframe, `expected iframe for ${provider}`);
        assert.equal(iframe.getAttribute("data-arca-embed-provider"), provider);
        assert.ok(iframe.getAttribute("src")?.startsWith(expectedPrefix));
        assert.equal(iframe.getAttribute("allow")?.includes("autoplay"), false);
        assert.ok(iframe.getAttribute("sandbox")?.includes("allow-scripts"));
        assert.equal(iframe.getAttribute("sandbox")?.includes("allow-top-navigation"), false);
        assert.ok(node.querySelector('a[data-arca-media-open="true"]'));
      }

      // asset_ref video takes precedence over external url -> <video>, NO iframe
      const assetNode = mounted.container.querySelector(`[data-arca-block-id="${assetVideoId}"]`)!;
      assert.equal(assetNode.querySelector("iframe"), null);
      assert.equal(
        assetNode.querySelector('video[data-arca-video="true"]')?.getAttribute("src"),
        "https://storage.internal.test/asset%3Aclip-1",
      );

      // Direct .mp4 video -> <video>, NO iframe
      const mp4Node = mounted.container.querySelector(`[data-arca-block-id="${mp4VideoId}"]`)!;
      assert.equal(mp4Node.querySelector("iframe"), null);
      assert.equal(
        mp4Node.querySelector('video[data-arca-video="true"]')?.getAttribute("src"),
        "https://cdn.example.com/reel.mp4",
      );

      // Non-allowlisted hosts -> NO <video>, NO <iframe>, ONLY link card + Open link
      for (const id of [unknownVideoId, unknownEmbedId]) {
        const node = mounted.container.querySelector(`[data-arca-block-id="${id}"]`)!;
        assert.equal(node.querySelector("video"), null);
        assert.equal(node.querySelector("iframe"), null);
        assert.ok(node.querySelector('a[data-arca-media-open="true"]'));
      }

      // Custom allowedEmbedProviders: [] disables all iframes cleanly
      const emptyAllowed: readonly ArcaEmbedProviderId[] = [];
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            isEditable: false,
            actions: {
              mediaUrlPolicy: {
                default: "asset-ref-only",
                byDefinition: {
                  "core.video": "allow-external",
                  "core.media-embed": "allow-external",
                },
              },
              allowedEmbedProviders: emptyAllowed,
              resolveAssetURL: (ref) => `https://storage.internal.test/${encodeURIComponent(ref)}`,
            },
          }),
        );
      });
      assert.equal(mounted.container.querySelector("iframe"), null);
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });
});
