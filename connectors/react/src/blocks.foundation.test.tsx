import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test, { after, describe } from "node:test";
import { pathToFileURL } from "node:url";

import { JSDOM } from "jsdom";
import React, { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";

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
  type Patch,
  type PlacementTarget,
  type TextView,
} from "@arca9/collab/client";

import { ArcaReactStore } from "./index";
import {
  ArcaBlockLocalState,
  ArcaBlockRendererRegistry,
  ArcaInMemoryBlockDataSource,
  ArcaUnknownBlockFallback,
  OFFICIAL_BLOCK_TYPE_IDS,
  blockSnapshotFromComponentView,
  buildDocumentTableLayout,
  computeFlatListOrdinals,
  computeFootnoteIndex,
  computeTableOfContents,
  createArcaBlockRenderContext,
  createArcaEmbeddedBlockDataSource,
  createArcaThinBlockDataSource,
  decodeStrictAsciiHexBytes,
  deriveDatasetChartProjection,
  deriveDatasetTableProjection,
  formatListMarker,
  getBlockSlotChildren,
  getBlockSortedSlotNames,
  getFootnoteComponentId,
  getFootnoteOrdinal,
  isTableCellCovered,
  parseArcaBlockStyle,
  readBlockBigIntField,
  readBlockBoolField,
  readBlockFloatField,
  readBlockIntField,
  readBlockMapField,
  readBlockOwnedTextId,
  readBlockPrimaryOwnedTextId,
  readBlockReferenceField,
  readBlockStringField,
  textSnapshotFromTextView,
  validateRemoteMediaUrl,
  type ArcaBlockNodeSnapshot,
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
  window: Window & typeof globalThis;
};
globals.window = dom.window as unknown as Window & typeof globalThis;
globals.document = dom.window.document;
globals.HTMLElement = dom.window.HTMLElement;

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

function mount(): { container: HTMLDivElement; root: Root; unmount: () => Promise<void> } {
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

function refField(targetComponentIdHex: string, targetScopeIdHex = idHex(1)): FieldView {
  return {
    kind: "reference",
    reference: { targetScopeIdHex, targetComponentIdHex },
  };
}

function mapField(entries: ReadonlyArray<readonly [string, CborValue]>): FieldView {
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

function makeText(id: string, visibleText: string): ArcaTextNodeSnapshot {
  return { id, visibleText, marks: [], inlines: [] };
}

function encodeDatasetCellKeyHex(rowId: string, fieldId: string): string {
  return bytesToLowerHex(
    encodeCborValue(Cbor.array([Cbor.text(rowId), Cbor.text(fieldId)])),
  );
}

describe("RBL1 types and snapshot field helpers", () => {
  test("reads typed fields, primary owned text, and sorted slots", () => {
    const view: ComponentView = {
      componentIdHex: idHex(10),
      definition: {
        typeId: "core.image",
        schemaVersion: 1,
        definitionHashHex: "00".repeat(32),
      },
      lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
      fields: new Map<string, FieldView>([
        ["url", valField(Cbor.text("https://example.com/a.png"))],
        ["indent", valField(Cbor.int(4))],
        ["big", valField(Cbor.int(-9223372036854775808n))],
        ["checked", valField(Cbor.bool(true))],
        ["width", valField(Cbor.text("320.5"))],
        ["caption", ownedTextField(idHex(20))],
        ["source", refField(idHex(30), idHex(31))],
        ["meta", mapField([["k", Cbor.text("v")]])],
      ]),
      slots: [
        { slot: "zeta", childrenIdHex: [idHex(41)] },
        { slot: "alpha", childrenIdHex: [idHex(40)] },
      ],
    };

    const snap = blockSnapshotFromComponentView(view);
    assert.equal(readBlockStringField(snap, "url"), "https://example.com/a.png");
    assert.equal(readBlockIntField(snap, "indent"), 4);
    assert.equal(readBlockBigIntField(snap, "big"), -9223372036854775808n);
    assert.equal(readBlockIntField(snap, "big"), null);
    assert.equal(readBlockBoolField(snap, "checked"), true);
    assert.equal(readBlockFloatField(snap, "width"), 320.5);
    assert.equal(readBlockOwnedTextId(snap, "caption"), idHex(20));
    assert.equal(readBlockPrimaryOwnedTextId(snap), idHex(20));
    assert.deepEqual(readBlockReferenceField(snap, "source"), {
      targetScopeIdHex: idHex(31),
      targetComponentIdHex: idHex(30),
    });
    assert.equal(readBlockMapField(snap, "meta").get("k")?.kind, "text");
    assert.deepEqual(getBlockSortedSlotNames(snap), ["alpha", "zeta"]);
    assert.deepEqual(getBlockSlotChildren(snap, "alpha"), [idHex(40)]);
    assert.deepEqual(getBlockSlotChildren(snap, "missing"), []);

    const textSnap = textSnapshotFromTextView({
      textIdHex: idHex(20),
      visible: "Hello",
      marks: [],
      inlines: [],
    });
    assert.equal(textSnap.id, idHex(20));
    assert.equal(textSnap.visibleText, "Hello");
  });

  test("parseArcaBlockStyle clamps indent/text_indent and validates align/line_height", () => {
    const valid = makeBlock(idHex(1), "core.paragraph", {
      fields: [
        ["text_align", valField(Cbor.text("justify"))],
        ["line_height", valField(Cbor.text("1.75"))],
        ["indent", valField(Cbor.int(99))],
        ["text_indent", valField(Cbor.int(-99))],
        ["align", valField(Cbor.text("center"))],
      ],
    });
    assert.deepEqual(parseArcaBlockStyle(valid), {
      textAlign: "justify",
      lineHeight: 1.75,
      indent: 16,
      textIndent: -16,
      mediaAlign: "center",
    });

    const invalid = makeBlock(idHex(2), "core.paragraph", {
      fields: [
        ["text_align", valField(Cbor.text("diagonal"))],
        ["line_height", valField(Cbor.text("NaN"))],
        ["indent", valField(Cbor.int(-5))],
        ["text_indent", valField(Cbor.int(42))],
        ["align", valField(Cbor.text("top"))],
      ],
    });
    assert.deepEqual(parseArcaBlockStyle(invalid), {
      textAlign: null,
      lineHeight: null,
      indent: 0,
      textIndent: 16,
      mediaAlign: null,
    });
  });
});

describe("RBL1 ADR-0023 L1-L3 flat-list ordinals, TOC, and footnotes", () => {
  test("computes L1-L3 ordinals, list_levels restart_after, bijective alpha, and Roman 1..=3999 fallback", () => {
    const b1 = makeBlock(idHex(101), "core.paragraph", {
      fields: [
        ["list_type", valField(Cbor.text("numbered"))],
        ["list_id", valField(Cbor.text("L1"))],
        ["list_start", valField(Cbor.int(5))],
        ["checked", valField(Cbor.bool(true))], // L2: ignored on non-task
        [
          "list_levels",
          valField(
            Cbor.array([
              Cbor.map([[Cbor.text("start"), Cbor.int(1)]]),
              Cbor.map([
                [Cbor.text("start"), Cbor.int(1)],
                [Cbor.text("restart_after"), Cbor.int(0)],
              ]),
            ]),
          ),
        ],
      ],
    });
    const b2 = makeBlock(idHex(102), "core.paragraph", {
      fields: [
        ["list_type", valField(Cbor.text("numbered"))],
        ["list_id", valField(Cbor.text("L1"))],
        ["indent", valField(Cbor.int(1))],
        ["list_style", valField(Cbor.text("lower-alpha"))],
      ],
    });
    const b3 = makeBlock(idHex(103), "core.paragraph", {
      fields: [
        ["list_type", valField(Cbor.text("numbered"))],
        ["list_id", valField(Cbor.text("L1"))],
        ["indent", valField(Cbor.int(1))],
        ["list_style", valField(Cbor.text("lower-alpha"))],
      ],
    });
    // L1: non-list block does not reset counters
    const nonList = makeBlock(idHex(104), "core.paragraph");
    // Level 0 item restarts level 1 because restart_after == 0
    const b4 = makeBlock(idHex(105), "core.paragraph", {
      fields: [
        ["list_type", valField(Cbor.text("numbered"))],
        ["list_id", valField(Cbor.text("L1"))],
        ["indent", valField(Cbor.int(0))],
      ],
    });
    const b5 = makeBlock(idHex(106), "core.paragraph", {
      fields: [
        ["list_type", valField(Cbor.text("numbered"))],
        ["list_id", valField(Cbor.text("L1"))],
        ["indent", valField(Cbor.int(1))],
        ["list_style", valField(Cbor.text("lower-roman"))],
      ],
    });
    const b6 = makeBlock(idHex(107), "core.paragraph", {
      fields: [
        ["list_type", valField(Cbor.text("numbered"))],
        ["list_id", valField(Cbor.text("L1"))],
        ["list_restart", valField(Cbor.int(27))],
        ["list_style", valField(Cbor.text("upper-alpha"))],
      ],
    });
    const b7 = makeBlock(idHex(108), "core.paragraph", {
      fields: [
        ["list_type", valField(Cbor.text("task"))],
        ["checked", valField(Cbor.bool(true))],
      ],
    });

    const blocks = new Map(
      [b1, b2, b3, nonList, b4, b5, b6, b7].map((b) => [b.id, b]),
    );
    const ordinals = computeFlatListOrdinals(
      [b1.id, b2.id, b3.id, nonList.id, b4.id, b5.id, b6.id, b7.id],
      (id) => blocks.get(id) ?? null,
      (id, slot) => blocks.get(id)?.slots.get(slot) ?? [],
    );

    assert.equal(ordinals.get(b1.id)?.ordinal, 5);
    assert.equal(ordinals.get(b1.id)?.checked, null);
    assert.equal(ordinals.get(b2.id)?.ordinal, 1);
    assert.equal(ordinals.get(b2.id)?.marker, "a.");
    assert.equal(ordinals.get(b3.id)?.ordinal, 2);
    assert.equal(ordinals.get(b3.id)?.marker, "b.");
    assert.equal(ordinals.has(nonList.id), false);
    assert.equal(ordinals.get(b4.id)?.ordinal, 6);
    assert.equal(ordinals.get(b5.id)?.ordinal, 1); // restarted by restart_after: 0
    assert.equal(ordinals.get(b5.id)?.marker, "i.");
    assert.equal(ordinals.get(b6.id)?.ordinal, 27);
    assert.equal(ordinals.get(b6.id)?.marker, "AA.");
    assert.equal(ordinals.get(b7.id)?.kind, "task");
    assert.equal(ordinals.get(b7.id)?.checked, true);
    assert.equal(ordinals.get(b7.id)?.marker, "☑");

    // Bijective alpha & Roman 1..=3999 edge cases
    assert.equal(formatListMarker("numbered", 26, 0, "lower-alpha", null), "z.");
    assert.equal(formatListMarker("numbered", 27, 0, "lower-alpha", null), "aa.");
    assert.equal(formatListMarker("numbered", 28, 0, "lower-alpha", null), "ab.");
    assert.equal(formatListMarker("numbered", 0, 0, "lower-alpha", null), "0.");
    assert.equal(formatListMarker("numbered", 3999, 0, "upper-roman", null), "MMMCMXCIX.");
    assert.equal(formatListMarker("numbered", 4000, 0, "upper-roman", null), "4000.");
    assert.equal(formatListMarker("numbered", 0, 0, "lower-roman", null), "0.");
  });

  test("cross-checks catalog-parity-v1-goldens.json flat-list ordinals and TOC parity", () => {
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
        snapshot_blob_hex: string;
      }>;
    };

    const listFamily = goldens.families.find(
      (f) => f.id === "cross-flat-list-ordinals-v1",
    );
    assert.ok(listFamily, "cross-flat-list-ordinals-v1 must exist in goldens");
    const listStore = ArcaReactStore.fromSnapshot(
      hexToFixedBytes(listFamily.snapshot_blob_hex),
      idHex(99),
    );
    const listDs = createArcaEmbeddedBlockDataSource(listStore);
    try {
      const roots = listDs.getRootChildren();
      assert.equal(roots.length, 7);
      // Matches tools/oracle/catalog_replay.py lines 948-961 exactly!
      assert.equal(listDs.getListOrdinal(roots[0]!)?.ordinal, 1);
      assert.equal(listDs.getListOrdinal(roots[0]!)?.checked, null);
      assert.equal(listDs.getListOrdinal(roots[1]!)?.ordinal, 1);
      assert.equal(listDs.getListOrdinal(roots[2]!)?.ordinal, 2);
      assert.equal(listDs.getListOrdinal(roots[3]!), null); // L1 non-list break
      assert.equal(listDs.getListOrdinal(roots[4]!)?.ordinal, 10);
      assert.equal(listDs.getListOrdinal(roots[5]!)?.ordinal, 11);
      assert.equal(listDs.getListOrdinal(roots[6]!)?.kind, "task");
      assert.equal(listDs.getListOrdinal(roots[6]!)?.checked, true);
    } finally {
      listDs.dispose();
      listStore.free();
    }

    const tocFamily = goldens.families.find((f) => f.id === "def-core-toc-v1");
    assert.ok(tocFamily, "def-core-toc-v1 must exist in goldens");
    const tocStore = ArcaReactStore.fromSnapshot(
      hexToFixedBytes(tocFamily.snapshot_blob_hex),
      idHex(98),
    );
    const tocDs = createArcaEmbeddedBlockDataSource(tocStore);
    try {
      const toc = tocDs.getTocEntries();
      assert.equal(toc.length, 4);
      assert.deepEqual(
        toc.map((entry) => entry.level),
        [2, 1, 2, 3],
      );
    } finally {
      tocDs.dispose();
      tocStore.free();
    }
  });

  test("TOC, footnote index, and flat-list ordinals guard against cyclic slots without infinite loops", () => {
    const aId = idHex(201);
    const bId = idHex(202);
    const f1Id = idHex(203);
    const f2Id = idHex(204);
    const hTextId = idHex(205);

    const a = makeBlock(aId, "core.heading", {
      fields: [
        ["level", valField(Cbor.int(2))],
        ["text", ownedTextField(hTextId)],
        ["list_type", valField(Cbor.text("numbered"))],
      ],
      slots: [["content", [bId, f1Id]]],
    });
    const b = makeBlock(bId, "core.blockquote", {
      slots: [["content", [aId, f2Id]]], // cycle back to a!
    });
    const f1 = makeBlock(f1Id, "core.footnote-definition", {
      fields: [["identifier", valField(Cbor.text("fn-1"))]],
    });
    const f2 = makeBlock(f2Id, "core.footnote-definition", {
      fields: [["identifier", valField(Cbor.text("fn-2"))]],
    });

    const blocks = new Map([a, b, f1, f2].map((x) => [x.id, x]));
    const texts = new Map([[hTextId, makeText(hTextId, "Cyclic Heading")]]);
    const blockLookup = (id: string) => blocks.get(id) ?? null;
    const slotLookup = (id: string, slot: string) => blocks.get(id)?.slots.get(slot) ?? [];
    const textLookup = (id: string) => texts.get(id) ?? null;

    const ordinals = computeFlatListOrdinals([aId], blockLookup, slotLookup);
    assert.equal(ordinals.get(aId)?.ordinal, 1);

    const toc = computeTableOfContents([aId], blockLookup, slotLookup, textLookup);
    assert.deepEqual(toc, [{ componentId: aId, level: 2, title: "Cyclic Heading" }]);

    const footnotes = computeFootnoteIndex([aId], blockLookup, slotLookup);
    assert.equal(footnotes.entries.length, 2);
    // Document DFS order: a -> b -> f2 (ordinal 1), then a -> f1 (ordinal 2).
    assert.equal(getFootnoteOrdinal(footnotes, "fn-2"), 1);
    assert.equal(getFootnoteOrdinal(footnotes, "fn-1"), 2);
    assert.equal(getFootnoteComponentId(footnotes, "fn-2"), f2Id);
  });
});

describe("RBL1 M1-M3 table grid layout with overlapping-span clamping", () => {
  test("clamps concurrent overlapping spans and masks covered cells without stacking", () => {
    const tblId = idHex(300);
    const c0 = idHex(301);
    const c1 = idHex(302);
    const c2 = idHex(303);
    const r0 = idHex(310);
    const r1 = idHex(311);

    const table = makeBlock(tblId, "core.table", {
      fields: [["margin_left", valField(Cbor.text("12.5"))]],
      slots: [
        ["columns", [c0, c1, c2]],
        ["rows", [r0, r1]],
      ],
    });
    const col0 = makeBlock(c0, "core.table-column", {
      fields: [["width", valField(Cbor.int(120))]],
    });
    const col1 = makeBlock(c1, "core.table-column", {
      fields: [["width", valField(Cbor.int(160))]],
    });
    const col2 = makeBlock(c2, "core.table-column");

    // Row 0: col 1 spans 2 rows down into (1,1), with header + background + borders
    const row0 = makeBlock(r0, "core.table-row", {
      fields: [
        ["height", valField(Cbor.int(40))],
        [
          "cell_attributes",
          mapField([
            [
              c1,
              Cbor.map([
                [Cbor.text("header"), Cbor.bool(true)],
                [Cbor.text("background"), Cbor.text("#eef2ff")],
                [Cbor.text("row_span"), Cbor.int(2)],
                [
                  Cbor.text("borders"),
                  Cbor.map([[Cbor.text("bottom"), Cbor.text("1px solid #ccc")]]),
                ],
              ]),
            ],
          ]),
        ],
      ],
    });

    // Row 1: col 0 concurrently requests col_span = 3, which MUST clamp to 1 because (1,1) is covered!
    const row1 = makeBlock(r1, "core.table-row", {
      fields: [
        [
          "cell_attributes",
          mapField([
            [
              c0,
              Cbor.map([
                [Cbor.text("col_span"), Cbor.int(3)],
                [Cbor.text("row_span"), Cbor.int(5)], // also exceeds row count -> clamps to 1
              ]),
            ],
          ]),
        ],
      ],
    });

    const blocks = new Map(
      [table, col0, col1, col2, row0, row1].map((b) => [b.id, b]),
    );
    const layout = buildDocumentTableLayout(
      tblId,
      (id) => blocks.get(id) ?? null,
      (id, slot) => blocks.get(id)?.slots.get(slot) ?? [],
    );

    assert.equal(layout.marginLeft, 12.5);
    assert.equal(layout.columns.length, 3);
    assert.equal(layout.columns[0]?.width, 120);
    assert.equal(layout.rows.length, 2);

    // Row 0 has 3 visible cells: (0,0), (0,1) [rowSpan=2], (0,2)
    assert.equal(layout.rows[0]?.cells.length, 3);
    const spanned = layout.rows[0]?.cells[1]!;
    assert.equal(spanned.rowSpan, 2);
    assert.equal(spanned.colSpan, 1);
    assert.equal(spanned.isHeader, true);
    assert.equal(spanned.background, "#eef2ff");
    assert.ok(spanned.borders["bottom"]);

    // (1,1) is covered
    assert.equal(isTableCellCovered(layout, 1, 1), true);
    // Row 1 has ONLY 2 visible cells: (1,0) clamped to colSpan=1, and (1,2)
    assert.equal(layout.rows[1]?.cells.length, 2);
    assert.equal(layout.rows[1]?.cells[0]?.colIndex, 0);
    assert.equal(layout.rows[1]?.cells[0]?.colSpan, 1);
    assert.equal(layout.rows[1]?.cells[0]?.rowSpan, 1);
    assert.equal(layout.rows[1]?.cells[1]?.colIndex, 2);
  });
});

describe("RBL1 dataset hex decoding, Int64.min chart precision, and remote media URL allowlist", () => {
  test("decodeStrictAsciiHexBytes safely rejects non-ASCII, odd-length, and non-hex strings", () => {
    assert.deepEqual(
      Array.from(decodeStrictAsciiHexBytes("0aFf10") ?? []),
      [0x0a, 0xff, 0x10],
    );
    assert.deepEqual(Array.from(decodeStrictAsciiHexBytes("") ?? []), []);
    assert.equal(decodeStrictAsciiHexBytes("é"), null);
    assert.equal(decodeStrictAsciiHexBytes("éé"), null);
    assert.equal(decodeStrictAsciiHexBytes("🚀"), null);
    assert.equal(decodeStrictAsciiHexBytes("abc"), null);
    assert.equal(decodeStrictAsciiHexBytes("0g"), null);
  });

  test("deriveDatasetTableProjection and deriveDatasetChartProjection preserve Int64.min without precision loss", () => {
    const dsId = idHex(400);
    const tvId = idHex(401);
    const cvId = idHex(402);
    const badCvId = idHex(403);
    const int64Min = -9223372036854775808n;
    const int64Max = 9223372036854775807n;

    const dataset = makeBlock(dsId, "core.dataset", {
      fields: [
        [
          "columns",
          valField(
            Cbor.array([
              Cbor.map([
                [Cbor.text("field_id"), Cbor.text("name")],
                [Cbor.text("type"), Cbor.text("text")],
              ]),
              Cbor.map([
                [Cbor.text("field_id"), Cbor.text("score")],
                [Cbor.text("type"), Cbor.text("int")],
              ]),
            ]),
          ),
        ],
        [
          "cells",
          mapField([
            [encodeDatasetCellKeyHex("r1", "name"), Cbor.text("Min")],
            [encodeDatasetCellKeyHex("r1", "score"), Cbor.int(int64Min)],
            [encodeDatasetCellKeyHex("r2", "name"), Cbor.text("Max")],
            [encodeDatasetCellKeyHex("r2", "score"), Cbor.int(int64Max)],
            // Corrupted non-ASCII key must be ignored safely
            ["🚀bad", Cbor.text("ignored")],
          ]),
        ],
      ],
    });

    const tableView = makeBlock(tvId, "core.table-view", {
      fields: [["source", refField(dsId)]],
    });
    const chartView = makeBlock(cvId, "core.chart-view", {
      fields: [
        ["source", refField(dsId)],
        ["label_field", valField(Cbor.text("name"))],
        ["value_field", valField(Cbor.text("score"))],
      ],
    });
    // ADR-0023 rule V2 mismatch: value_field is text, not int
    const badChartView = makeBlock(badCvId, "core.chart-view", {
      fields: [
        ["source", refField(dsId)],
        ["label_field", valField(Cbor.text("name"))],
        ["value_field", valField(Cbor.text("name"))],
      ],
    });

    const blocks = new Map(
      [dataset, tableView, chartView, badChartView].map((b) => [b.id, b]),
    );
    const lookup = (id: string) => blocks.get(id) ?? null;

    const tableProj = deriveDatasetTableProjection(tvId, lookup);
    assert.ok(tableProj);
    assert.equal(tableProj.rows.length, 2);
    assert.deepEqual(tableProj.rows[0]?.cells[1]?.value, {
      kind: "int",
      value: int64Min,
    });
    assert.deepEqual(tableProj.rows[1]?.cells[1]?.value, {
      kind: "int",
      value: int64Max,
    });

    const chartProj = deriveDatasetChartProjection(cvId, lookup);
    assert.ok(chartProj);
    assert.equal(chartProj.points.length, 2);
    assert.equal(chartProj.points[0]?.label, "Min");
    assert.equal(chartProj.points[0]?.value, int64Min);
    assert.equal(chartProj.points[1]?.label, "Max");
    assert.equal(chartProj.points[1]?.value, int64Max);

    assert.equal(deriveDatasetChartProjection(badCvId, lookup), null);
  });

  test("validateRemoteMediaUrl enforces strict http/https allowlist with non-empty hostname", () => {
    assert.equal(
      validateRemoteMediaUrl("  https://cdn.example.com/photo.png?w=800  "),
      "https://cdn.example.com/photo.png?w=800",
    );
    assert.equal(
      validateRemoteMediaUrl("http://localhost:8080/asset.mp4"),
      "http://localhost:8080/asset.mp4",
    );
    assert.equal(validateRemoteMediaUrl("javascript:alert(1)"), null);
    assert.equal(validateRemoteMediaUrl("JAVASCRIPT:alert(1)"), null);
    assert.equal(validateRemoteMediaUrl("file:///etc/passwd"), null);
    assert.equal(validateRemoteMediaUrl("data:image/png;base64,AAAA"), null);
    assert.equal(validateRemoteMediaUrl("vbscript:msgbox(1)"), null);
    assert.equal(validateRemoteMediaUrl("ftp://example.com/file.zip"), null);
    assert.equal(validateRemoteMediaUrl("/relative/image.png"), null);
    assert.equal(validateRemoteMediaUrl("example.com/no-scheme.png"), null);
    assert.equal(validateRemoteMediaUrl("http:no-slashes"), null);
    assert.equal(validateRemoteMediaUrl("https:///missing-host"), null);
    assert.equal(validateRemoteMediaUrl("   "), null);
  });
});

describe("RBL1 granular ArcaBlockDataSource isolation and ArcaBlockLocalState", () => {
  test("ArcaEmbeddedBlockDataSource isolates sibling blocks (0 notifications on B when editing A)", async () => {
    const store = ArcaReactStore.create(runtimeIds(501, 502, 503));
    const p1 = store.createParagraph(0);
    const p2 = store.createParagraph(1);
    const blockAId = p1.created.find((c) => c.kind === "component")!.idHex;
    const textAId = p1.created.find((c) => c.kind === "text")!.idHex;
    const blockBId = p2.created.find((c) => c.kind === "component")!.idHex;
    const textBId = p2.created.find((c) => c.kind === "text")!.idHex;

    store.insertText(textAId, 0, "Alpha");
    store.insertText(textBId, 0, "Beta");

    const ds = createArcaEmbeddedBlockDataSource(store);
    try {
      const initialRoots = ds.getRootChildren();
      const initialBlockB = ds.getBlock(blockBId);
      const initialTextB = ds.getText(textBId);
      assert.deepEqual(initialRoots, [blockAId, blockBId]);
      assert.equal(ds.getText(textAId)?.visibleText, "Alpha");
      assert.equal(initialTextB?.visibleText, "Beta");

      let rootNotifs = 0;
      let blockANotifs = 0;
      let blockBNotifs = 0;
      let textANotifs = 0;
      let textBNotifs = 0;
      let ordinalBNotifs = 0;

      ds.subscribeRootChildren(() => {
        rootNotifs += 1;
      });
      ds.subscribeBlock(blockAId, () => {
        blockANotifs += 1;
      });
      ds.subscribeBlock(blockBId, () => {
        blockBNotifs += 1;
      });
      ds.subscribeText(textAId, () => {
        textANotifs += 1;
      });
      ds.subscribeText(textBId, () => {
        textBNotifs += 1;
      });
      ds.subscribeListOrdinal(blockBId, () => {
        ordinalBNotifs += 1;
      });

      // 1. Edit block A's text
      await ds.replaceTextUtf16Range(textAId, 5, 0, "!");
      assert.equal(ds.getText(textAId)?.visibleText, "Alpha!");
      assert.equal(textANotifs, 1);
      assert.equal(blockBNotifs, 0);
      assert.equal(textBNotifs, 0);
      assert.equal(ordinalBNotifs, 0);
      assert.equal(rootNotifs, 0);
      assert.ok(Object.is(ds.getBlock(blockBId), initialBlockB));
      assert.ok(Object.is(ds.getText(textBId), initialTextB));
      assert.ok(Object.is(ds.getRootChildren(), initialRoots));

      // 2. Edit block A's field
      await ds.setBlockField(blockAId, "text_align", null, Cbor.text("center"));
      assert.equal(readBlockStringField(ds.getBlock(blockAId)!, "text_align"), "center");
      assert.equal(blockANotifs, 1);
      assert.equal(blockBNotifs, 0);
      assert.equal(textBNotifs, 0);
      assert.equal(ordinalBNotifs, 0);
      assert.equal(rootNotifs, 0);

      // 3. Undo & redo work through dataSource
      assert.equal(ds.canUndo(), true);
      await ds.undo();
      assert.equal(readBlockStringField(ds.getBlock(blockAId)!, "text_align"), null);
      assert.equal(ds.canRedo(), true);
      await ds.redo();
      assert.equal(readBlockStringField(ds.getBlock(blockAId)!, "text_align"), "center");
    } finally {
      ds.dispose();
      store.free();
    }
  });

  test("ArcaThinBlockDataSource hydrates and applies targeted patch updates with 0 sibling notifications", async () => {
    const blockAId = idHex(601);
    const textAId = idHex(602);
    const blockBId = idHex(603);
    const textBId = idHex(604);

    let textAVisible = "Hi 😀";
    const blockAFields = new Map<string, FieldView>([
      ["text", ownedTextField(textAId)],
    ]);
    const executedSteps: HostStepCommand[] = [];
    const patchListeners = new Set<(event: ArcaThinPatchEventLike) => void>();
    const stateListeners = new Set<() => void>();

    const mockThinStore: ArcaThinStoreLike = {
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
        return [blockAId, blockBId];
      },
      async readComponent(componentIdHex: string): Promise<ComponentView> {
        if (componentIdHex === blockAId) {
          return {
            componentIdHex: blockAId,
            definition: {
              typeId: "core.paragraph",
              schemaVersion: 1,
              definitionHashHex: "00".repeat(32),
            },
            lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
            fields: new Map(blockAFields),
            slots: [],
          };
        }
        return {
          componentIdHex: blockBId,
          definition: {
            typeId: "core.paragraph",
            schemaVersion: 1,
            definitionHashHex: "00".repeat(32),
          },
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 1 },
          fields: new Map<string, FieldView>([["text", ownedTextField(textBId)]]),
          slots: [],
        };
      },
      async readChildren(_target: PlacementTarget) {
        return [];
      },
      async readText(textIdHex: string): Promise<TextView> {
        if (textIdHex === textAId) {
          return { textIdHex, visible: textAVisible, marks: [], inlines: [] };
        }
        return { textIdHex, visible: "Sibling", marks: [], inlines: [] };
      },
      async readCommentIds() {
        return [];
      },
      async readComment(_id: string): Promise<CommentView> {
        throw new Error("no comments");
      },
      async executeStep(step: HostStepCommand) {
        executedSteps.push(step);
        if (step.kind === "insertText" && step.textIdHex === textAId) {
          textAVisible = `${textAVisible}${step.text}`;
        }
      },
      async undo() {},
      async redo() {},
      async closeUndoGroup() {},
    };

    const ds = createArcaThinBlockDataSource(mockThinStore);
    try {
      await ds.hydrate();

      assert.deepEqual(ds.getRootChildren(), [blockAId, blockBId]);
      assert.equal(ds.getText(textAId)?.visibleText, "Hi 😀");
      assert.equal(ds.getText(textBId)?.visibleText, "Sibling");

      let textANotifs = 0;
      let textBNotifs = 0;
      let blockBNotifs = 0;
      ds.subscribeText(textAId, () => {
        textANotifs += 1;
      });
      ds.subscribeText(textBId, () => {
        textBNotifs += 1;
      });
      ds.subscribeBlock(blockBId, () => {
        blockBNotifs += 1;
      });

      // Replace after surrogate pair "Hi 😀" (UTF-16 length 5 -> Unicode scalar index 4!)
      await ds.replaceTextUtf16Range(textAId, 5, 0, "!");
      assert.equal(executedSteps.length, 1);
      assert.deepEqual(executedSteps[0], {
        kind: "insertText",
        textIdHex: textAId,
        scalarIndex: 4,
        text: "!",
      });
      assert.equal(ds.getText(textAId)?.visibleText, "Hi 😀!");
      assert.equal(textANotifs, 1);
      assert.equal(textBNotifs, 0);
      assert.equal(blockBNotifs, 0);

      // Emit live patch for block A field change
      blockAFields.set("text_align", valField(Cbor.text("right")));
      const patch: Patch = {
        kind: "ComponentChanged",
        kindTag: 8,
        componentIdHex: blockAId,
        fieldPaths: [{ field: "text_align" }],
      };
      for (const listener of patchListeners) {
        listener({ patches: [patch] });
      }
      await new Promise((resolve) => setTimeout(resolve, 10));
      assert.equal(readBlockStringField(ds.getBlock(blockAId)!, "text_align"), "right");
      assert.equal(blockBNotifs, 0);
    } finally {
      ds.dispose();
    }
  });

  test("ArcaBlockLocalState toggles details.open locally with 0 CRDT mutations", () => {
    const store = ArcaReactStore.create(runtimeIds(701, 702, 703));
    store.createParagraph(0);
    const hashBefore = store.stateHashHex();
    const pendingBefore = store.pendingOutboundChangeCount();

    const localState = new ArcaBlockLocalState();
    const detailsA = idHex(710);
    const detailsB = idHex(711);

    let aNotifs = 0;
    let bNotifs = 0;
    localState.subscribeDetailsOpen(detailsA, () => {
      aNotifs += 1;
    });
    localState.subscribeDetailsOpen(detailsB, () => {
      bNotifs += 1;
    });

    assert.equal(localState.isDetailsOpen(detailsA, false), false);
    assert.equal(localState.toggleDetailsOpen(detailsA, false), true);
    assert.equal(localState.isDetailsOpen(detailsA, false), true);
    assert.equal(aNotifs, 1);
    assert.equal(bNotifs, 0);

    // Setting same value fires 0 notifications
    localState.setDetailsOpen(detailsA, true);
    assert.equal(aNotifs, 1);

    // 0 CRDT mutations
    assert.equal(store.stateHashHex(), hashBefore);
    assert.equal(store.pendingOutboundChangeCount(), pendingBefore);
    store.free();
  });
});

describe("RBL1 ArcaBlockRendererRegistry precedence and recursive slot rendering", () => {
  test("resolves exact (typeId, version) > wildcard (typeId, null) > fallback and renders custom 131 recursive slots", async () => {
    // All 24 official definitions match schemas/component-registry-official.json
    const schemaPath = join(
      __dirname,
      "..",
      "..",
      "..",
      "schemas",
      "component-registry-official.json",
    );
    const schema = JSON.parse(readFileSync(schemaPath, "utf8")) as {
      definitions: Array<{ type_id: string }>;
    };
    assert.deepEqual(
      [...OFFICIAL_BLOCK_TYPE_IDS],
      schema.definitions.map((d) => d.type_id).sort(),
    );
    assert.equal(OFFICIAL_BLOCK_TYPE_IDS.length, 24);

    const registry = new ArcaBlockRendererRegistry();
    const wildcardRenderer = () => createElement("div", { "data-kind": "wildcard" }, "wild");
    const v2Renderer = () => createElement("div", { "data-kind": "v2" }, "v2");

    registry.register("irrumpe.gallery", wildcardRenderer);
    registry.register("irrumpe.gallery", v2Renderer, 2);

    assert.equal(registry.resolve("irrumpe.gallery", 2), v2Renderer);
    assert.equal(registry.resolve("irrumpe.gallery", 1), wildcardRenderer);
    assert.equal(registry.resolve("unknown.block", 1), registry.fallbackRenderer);

    // Clone isolation
    const cloned = registry.clone();
    cloned.unregister("irrumpe.gallery", 2);
    assert.equal(cloned.resolve("irrumpe.gallery", 2), wildcardRenderer);
    assert.equal(registry.resolve("irrumpe.gallery", 2), v2Renderer);

    // Recursive slot rendering via ArcaUnknownBlockFallback and custom 131 renderer
    const galleryId = idHex(801);
    const childId = idHex(802);
    const childTextId = idHex(803);
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [galleryId],
      blocks: [
        makeBlock(galleryId, "irrumpe.gallery", {
          slots: [["items", [childId]]],
        }),
        makeBlock(childId, "custom.card", {
          fields: [["text", ownedTextField(childTextId)]],
        }),
      ],
      texts: [makeText(childTextId, "Nested card copy")],
    });

    const renderRegistry = new ArcaBlockRendererRegistry();
    renderRegistry.register("irrumpe.gallery", (ctx) =>
      createElement(
        "section",
        { "data-custom-gallery": ctx.blockId },
        ctx.renderSlot("items"),
      ),
    );

    const localState = new ArcaBlockLocalState();
    const ctx = createArcaBlockRenderContext({
      blockId: galleryId,
      dataSource: ds,
      registry: renderRegistry,
      localState,
      actions: {},
      isEditable: false,
      focusedTextId: null,
      setFocusedTextId: () => {},
    });
    assert.ok(ctx);

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(React.Fragment, null, renderRegistry.render(ctx)),
        );
      });
      const galleryEl = mounted.container.querySelector("[data-custom-gallery]");
      assert.ok(galleryEl);
      const fallbackEl = galleryEl.querySelector("[data-arca-block-fallback='true']");
      assert.ok(fallbackEl);
      assert.ok(fallbackEl.textContent?.includes("custom.card@1"));
      assert.ok(fallbackEl.textContent?.includes("Nested card copy"));
    } finally {
      await mounted.unmount();
      ds.dispose();
    }
  });
});

describe("RBL1 WASM-free and Node-free browser ESM bundles", () => {
  test("dist/blocks.bundle.mjs, dist/blocks/*.mjs, and dist/thin_client.mjs are WASM-free, Node-free, and importable", async () => {
    const distDir = join(__dirname, "../dist");
    const blocksBundlePath = join(distDir, "blocks.bundle.mjs");
    const thinClientPath = join(distDir, "thin_client.mjs");
    const blocksDir = join(distDir, "blocks");

    assert.equal(existsSync(blocksBundlePath), true, "dist/blocks.bundle.mjs must exist");
    assert.equal(existsSync(thinClientPath), true, "dist/thin_client.mjs must exist");
    assert.equal(existsSync(blocksDir), true, "dist/blocks/ must exist");

    const filesToCheck = [
      blocksBundlePath,
      thinClientPath,
      ...readdirSync(blocksDir)
        .filter((f) => f.endsWith(".mjs"))
        .map((f) => join(blocksDir, f)),
    ];

    for (const filePath of filesToCheck) {
      const code = readFileSync(filePath, "utf8");
      assert.equal(
        /\brequire\s*\(/.test(code),
        false,
        `${filePath} must not contain CommonJS require()`,
      );
      assert.equal(
        /['"]node:[^'"]+['"]/.test(code),
        false,
        `${filePath} must not import node:*`,
      );
      assert.equal(
        /WebAssembly|collab_wasm|WasmRuntime|@arca9\/collab\/browser|@arcanine\/collab\/browser/.test(code),
        false,
        `${filePath} must not reference WASM or browser WASM bundle`,
      );
    }

    const blocksMod = await import(pathToFileURL(blocksBundlePath).href);
    assert.equal(typeof blocksMod.computeFlatListOrdinals, "function");
    assert.equal(typeof blocksMod.ArcaBlockRendererRegistry, "function");
    assert.equal(typeof blocksMod.createArcaEmbeddedBlockDataSource, "function");
    assert.equal(typeof blocksMod.createArcaThinBlockDataSource, "function");

    const thinMod = await import(pathToFileURL(thinClientPath).href);
    assert.equal(typeof thinMod.ArcaThinReactStore, "function");
  });
});
