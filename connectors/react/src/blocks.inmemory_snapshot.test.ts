import assert from "node:assert/strict";
import test, { describe } from "node:test";

import {
  Cbor,
  dateValue,
  footnoteReferenceValue,
  inlineEquationValue,
  isArcaError,
  mentionValue,
  type CommentView,
  type FieldView,
  type PlacementTarget,
} from "@arca9/collab/client";

import {
  ARCA_IN_MEMORY_DOCUMENT_VERSION,
  ArcaInMemoryBlockDataSource,
  ArcaUndoCheckpointInvalidError,
  deserializeInMemoryDocument,
  readBlockBigIntField,
  readBlockBoolField,
  readBlockFieldValue,
  readBlockIntField,
  readBlockMapField,
  readBlockReferenceField,
  readBlockStringField,
  type ArcaBlockNodeSnapshot,
  type ArcaInMemoryDocumentSnapshotV1,
  type ArcaTextNodeSnapshot,
} from "./blocks";

function idHex(seed: number): string {
  return seed.toString(16).padStart(32, "0");
}

function slotTarget(parentIdHex: string, slot: string): PlacementTarget {
  return { kind: "slot", parentIdHex, slot };
}

describe("Item 17: ArcaInMemoryBlockDataSource whole-document export/import (v1)", () => {
  test("lossless round-trip preserves nested slots, tables, custom 131 blocks, profile_map, references, marks, inlines, and comments", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      // 1. Heading + rich paragraph with emoji/surrogate pairs, multiple marks, and all 4 canonical inline atoms
      const h1 = await ds.createBlock({ kind: "heading", level: 1, text: "Project Plan" });
      const rich = await ds.createBlock({
        kind: "paragraph",
        text: "Hi 🚀 world  end",
      });
      // Scalar offsets: "Hi 🚀 world  end"
      // H(0) i(1) ' '(2) 🚀(3) ' '(4) w(5) o(6) r(7) l(8) d(9) ' '(10) ' '(11) e(12) n(13) d(14)
      await ds.setTextMark(rich.textId!, 5, 10, "core.bold", true);
      await ds.setTextMark(rich.textId!, 0, 2, "core.color", "#1d4ed8");
      await ds.setTextMark(rich.textId!, 12, 15, "core.link", "https://example.com/plan", "Fixed");
      await ds.insertTextInline(rich.textId!, 11, "core.mention", mentionValue("user:ada", "Ada"));
      await ds.insertTextInline(rich.textId!, 12, "core.date", dateValue("2026-12-05"));
      await ds.insertTextInline(rich.textId!, 13, "core.inline-equation", inlineEquationValue("E=mc^2"));
      await ds.insertTextInline(rich.textId!, 14, "core.footnote-reference", footnoteReferenceValue("fn1"));

      // 2. Nested containers: callout, details, column-group, blockquote
      const callout = await ds.createBlock({
        kind: "callout",
        icon: "!",
        variant: "info",
        backgroundColor: "#eef2ff",
        text: "Callout body",
      });
      const details = await ds.createBlock({
        kind: "details",
        summaryText: "Toggle summary",
        contentText: "Hidden details",
      });
      const cols = await ds.createBlock({
        kind: "column-group",
        columnCount: 2,
        widths: ["40%", "60%"],
      });

      // 3. Table with header row (`cell_attributes` profile_map) and cell text
      const table = await ds.createBlock({
        kind: "table",
        rows: 2,
        columns: 2,
        headerRow: true,
      });
      await ds.replaceTextUtf16Range(table.textId!, 0, 0, "Header A");

      // 4. Custom 131 block with bigint (u64::MAX, i64::MIN, CBOR nint min), bytes, nested CBOR, unset value, profile_map, reference, plus detached block
      const customId = idHex(0x2000_0001);
      const customTextId = idHex(0x2000_0002);
      const detachedId = idHex(0x2000_0003);
      const extScopeId = idHex(0x9999_0001);
      const extCompId = idHex(0x9999_0002);
      const customFields = new Map<string, FieldView>([
        ["section_key", { kind: "value", isSet: true, value: Cbor.text("sec-alpha") }],
        ["u64_max", { kind: "value", isSet: true, value: Cbor.uint(18446744073709551615n) }],
        ["i64_min", { kind: "value", isSet: true, value: Cbor.int(-9223372036854775808n) }],
        ["nint_min", { kind: "value", isSet: true, value: Cbor.int(-18446744073709551616n) }],
        ["flag", { kind: "value", isSet: true, value: Cbor.bool(false) }],
        ["empty_val", { kind: "value", isSet: true, value: Cbor.null() }],
        ["raw_bytes", { kind: "value", isSet: true, value: Cbor.bytes(new Uint8Array([0, 15, 128, 255])) }],
        [
          "nested",
          {
            kind: "value",
            isSet: true,
            value: Cbor.array([
              Cbor.map([
                [Cbor.text("k"), Cbor.int(-42)],
                [Cbor.uint(7), Cbor.bytes(new Uint8Array([1, 2]))],
              ]),
            ]),
          },
        ],
        ["unset_register", { kind: "value", isSet: false }],
        [
          "meta_map",
          {
            kind: "map",
            entries: new Map([
              ["zeta", Cbor.text("last")],
              ["alpha", Cbor.int(1)],
            ]),
          },
        ],
        [
          "source",
          {
            kind: "reference",
            reference: {
              targetScopeIdHex: extScopeId,
              targetComponentIdHex: extCompId,
            },
          },
        ],
        ["text", { kind: "ownedText", textIdHex: customTextId }],
      ]);
      const nextRoots = [...ds.getRootChildren(), customId];
      ds.upsertText({ id: customTextId, visibleText: "Custom text", marks: [], inlines: [] });
      ds.upsertBlock({
        id: customId,
        typeId: "com.irrumpe.section",
        schemaVersion: 2,
        lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: nextRoots.length - 1 },
        fields: customFields,
        slots: new Map(),
      });
      ds.upsertBlock({
        id: detachedId,
        typeId: "core.paragraph",
        schemaVersion: 1,
        lifecycle: { state: "detached" },
        fields: new Map(),
        slots: new Map(),
      });
      ds.setRootChildren(nextRoots);

      // 5. Comments with both string and Uint8Array authors
      const comment1: CommentView = {
        commentIdHex: idHex(0x3000_0001),
        textIdHex: rich.textId!,
        start: 0,
        end: 5,
        status: "open",
        quotedContext: "Hi 🚀 ",
        createdBy: "user:ada",
        messages: [
          {
            operationId: {
              actorIdHex: idHex(0x4000_0001),
              actorSequence: 1,
              operationIndex: 0,
            },
            author: "user:ada",
            body: "Looks good",
          },
          {
            operationId: {
              actorIdHex: idHex(0x4000_0002),
              actorSequence: 2,
              operationIndex: 1,
            },
            author: new Uint8Array([0xde, 0xad, 0xbe, 0xef]),
            body: "Binary author reply",
          },
        ],
      };
      const comment2: CommentView = {
        commentIdHex: idHex(0x3000_0002),
        textIdHex: rich.textId!,
        start: 5,
        end: 10,
        status: "resolved",
        quotedContext: null,
        createdBy: new Uint8Array([0x01, 0x02, 0x03]),
        messages: [],
      };
      ds.setComments(rich.textId!, [comment2, comment1]);

      // Export to JSON string (proves zero BigInt / Map / Uint8Array in serialized structure)
      const exportedObj = ds.exportDocument();
      assert.equal(exportedObj.version, ARCA_IN_MEMORY_DOCUMENT_VERSION);
      const json = ds.exportDocumentJson();
      assert.equal(json, JSON.stringify(exportedObj));

      // Hydrate via static fromDocument(json)
      const hydrated = ArcaInMemoryBlockDataSource.fromDocument(json);
      try {
        // Re-export must be byte-for-byte identical!
        assert.equal(hydrated.exportDocumentJson(), json);
        assert.deepEqual([...hydrated.getRootChildren()], [...ds.getRootChildren()]);

        // Verify derivations recomputed
        assert.equal(hydrated.getTocEntries().length, 1);
        assert.equal(hydrated.getTocEntries()[0]?.componentId, h1.blockId);
        assert.equal(hydrated.getTocEntries()[0]?.title, "Project Plan");

        // Verify nested containers & table cell_attributes
        assert.equal(hydrated.getSlotChildren(callout.blockId, "content").length, 1);
        assert.equal(hydrated.getSlotChildren(details.blockId, "summary").length, 1);
        assert.equal(hydrated.getSlotChildren(details.blockId, "content").length, 1);
        assert.equal(hydrated.getSlotChildren(cols.blockId, "columns").length, 2);
        const tableRows = hydrated.getSlotChildren(table.blockId, "rows");
        const tableCols = hydrated.getSlotChildren(table.blockId, "columns");
        assert.equal(tableRows.length, 2);
        assert.equal(tableCols.length, 2);
        const headerRowAttrs = readBlockMapField(hydrated.getBlock(tableRows[0]!)!, "cell_attributes");
        assert.equal(headerRowAttrs.size, 2);
        assert.equal(hydrated.getText(table.textId!)?.visibleText, "Header A");

        // Verify rich text marks + all 4 inlines
        const hydratedRich = hydrated.getText(rich.textId!)!;
        assert.equal(hydratedRich.visibleText, ds.getText(rich.textId!)!.visibleText);
        assert.equal(hydratedRich.marks.length, 3);
        assert.deepEqual(
          hydratedRich.inlines.map((i) => i.kind),
          ["core.mention", "core.date", "core.inline-equation", "core.footnote-reference"],
        );

        // Verify custom 131 block fields (bigints, bytes, nested CBOR, unset register, map, reference)
        const hydratedCustom = hydrated.getBlock(customId)!;
        assert.equal(hydratedCustom.typeId, "com.irrumpe.section");
        assert.equal(hydratedCustom.schemaVersion, 2);
        assert.equal(readBlockStringField(hydratedCustom, "section_key"), "sec-alpha");
        assert.equal(readBlockBigIntField(hydratedCustom, "u64_max"), 18446744073709551615n);
        assert.equal(readBlockBigIntField(hydratedCustom, "i64_min"), -9223372036854775808n);
        assert.equal(readBlockBigIntField(hydratedCustom, "nint_min"), -18446744073709551616n);
        assert.equal(readBlockBoolField(hydratedCustom, "flag"), false);
        assert.deepEqual(readBlockFieldValue(hydratedCustom, "empty_val"), Cbor.null());
        assert.deepEqual(
          readBlockFieldValue(hydratedCustom, "raw_bytes"),
          Cbor.bytes(new Uint8Array([0, 15, 128, 255])),
        );
        assert.deepEqual(hydratedCustom.fields.get("unset_register"), {
          kind: "value",
          isSet: false,
        });
        assert.deepEqual(
          Array.from(readBlockMapField(hydratedCustom, "meta_map").entries()),
          [
            ["alpha", Cbor.int(1)],
            ["zeta", Cbor.text("last")],
          ],
        );
        assert.deepEqual(readBlockReferenceField(hydratedCustom, "source"), {
          targetScopeIdHex: extScopeId,
          targetComponentIdHex: extCompId,
        });
        assert.deepEqual(hydrated.getBlock(detachedId)?.lifecycle, { state: "detached" });

        // Verify comments (string AND Uint8Array authors)
        const hydratedComments = hydrated.getComments(rich.textId!);
        assert.equal(hydratedComments.length, 2);
        assert.equal(hydratedComments[0]!.commentIdHex, comment1.commentIdHex);
        assert.equal(hydratedComments[0]!.createdBy, "user:ada");
        assert.equal(hydratedComments[0]!.messages.length, 2);
        assert.deepEqual(
          hydratedComments[0]!.messages[1]!.author,
          new Uint8Array([0xde, 0xad, 0xbe, 0xef]),
        );
        assert.equal(hydratedComments[1]!.status, "resolved");
        assert.deepEqual(hydratedComments[1]!.createdBy, new Uint8Array([0x01, 0x02, 0x03]));
      } finally {
        hydrated.dispose();
      }
    } finally {
      ds.dispose();
    }
  });

  test("exportDocumentJson is deterministic regardless of insertion/key order", () => {
    const b1 = idHex(10);
    const b2 = idHex(20);
    const t1 = idHex(11);
    const t2 = idHex(21);

    const makeDoc = (reverseOrder: boolean) => {
      const fieldsA = new Map<string, FieldView>(
        reverseOrder
          ? [
              ["z_meta", { kind: "map", entries: new Map([["b", Cbor.int(2)], ["a", Cbor.int(1)]]) }],
              ["text", { kind: "ownedText", textIdHex: t1 }],
              ["a_flag", { kind: "value", isSet: true, value: Cbor.bool(true) }],
            ]
          : [
              ["a_flag", { kind: "value", isSet: true, value: Cbor.bool(true) }],
              ["text", { kind: "ownedText", textIdHex: t1 }],
              ["z_meta", { kind: "map", entries: new Map([["a", Cbor.int(1)], ["b", Cbor.int(2)]]) }],
            ],
      );
      const block1: ArcaBlockNodeSnapshot = {
        id: b1,
        typeId: "core.paragraph",
        schemaVersion: 1,
        lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
        fields: fieldsA,
        slots: new Map(),
      };
      const block2: ArcaBlockNodeSnapshot = {
        id: b2,
        typeId: "core.paragraph",
        schemaVersion: 1,
        lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 1 },
        fields: new Map([["text", { kind: "ownedText", textIdHex: t2 }]]),
        slots: new Map(),
      };
      const text1: ArcaTextNodeSnapshot = {
        id: t1,
        visibleText: "Hello",
        marks: reverseOrder
          ? [
              { key: "core.italic", start: 0, end: 5, value: Cbor.bool(true) },
              { key: "core.bold", start: 0, end: 5, value: Cbor.bool(true) },
            ]
          : [
              { key: "core.bold", start: 0, end: 5, value: Cbor.bool(true) },
              { key: "core.italic", start: 0, end: 5, value: Cbor.bool(true) },
            ],
        inlines: [],
      };
      const text2: ArcaTextNodeSnapshot = { id: t2, visibleText: "World", marks: [], inlines: [] };

      return new ArcaInMemoryBlockDataSource({
        rootChildren: [b1, b2],
        blocks: reverseOrder ? [block2, block1] : [block1, block2],
        texts: reverseOrder ? [text2, text1] : [text1, text2],
      });
    };

    const docA = makeDoc(false);
    const docB = makeDoc(true);
    try {
      assert.equal(docA.exportDocumentJson(), docB.exportDocumentJson());
    } finally {
      docA.dispose();
      docB.dispose();
    }
  });

  test("post-import createBlock advances idCounter past imported IDs and never collides", async () => {
    const source = new ArcaInMemoryBlockDataSource();
    try {
      const p1 = await source.createBlock({ kind: "paragraph", text: "First" });
      const p2 = await source.createBlock({ kind: "paragraph", text: "Second" });
      const json = source.exportDocumentJson();

      const restored = ArcaInMemoryBlockDataSource.fromDocument(json);
      try {
        const p3 = await restored.createBlock({ kind: "paragraph", text: "Third" });
        assert.notEqual(p3.blockId, p1.blockId);
        assert.notEqual(p3.blockId, p2.blockId);
        assert.notEqual(p3.textId, p1.textId);
        assert.notEqual(p3.textId, p2.textId);
        assert.deepEqual([...restored.getRootChildren()], [p1.blockId, p2.blockId, p3.blockId]);
        assert.equal(restored.getText(p1.textId!)?.visibleText, "First");
        assert.equal(restored.getText(p2.textId!)?.visibleText, "Second");
        assert.equal(restored.getText(p3.textId!)?.visibleText, "Third");

        // Also test importing explicit high hex IDs (including uppercase & u128::MAX)
        const maxId = "ffffffffffffffffffffffffffffffff";
        const highTextId = "0000000000000000000000001000ff00";
        const highSnapshot: ArcaInMemoryDocumentSnapshotV1 = {
          version: 1,
          rootChildren: [maxId.toUpperCase()],
          blocks: [
            {
              id: maxId.toUpperCase(),
              typeId: "core.paragraph",
              schemaVersion: 1,
              lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
              fields: { text: { kind: "ownedText", textIdHex: highTextId.toUpperCase() } },
              slots: {},
            },
          ],
          texts: [{ id: highTextId.toUpperCase(), visibleText: "High", marks: [], inlines: [] }],
        };
        restored.importDocument(highSnapshot);
        assert.deepEqual([...restored.getRootChildren()], [maxId]);
        const nextBlock = await restored.createBlock({ kind: "paragraph", text: "AfterHigh" });
        assert.equal(nextBlock.blockId.length, 32);
        assert.notEqual(nextBlock.blockId, maxId);
        assert.notEqual(nextBlock.blockId, highTextId);
        assert.equal(restored.getText(highTextId)?.visibleText, "High");
        assert.equal(restored.getText(nextBlock.textId!)?.visibleText, "AfterHigh");
      } finally {
        restored.dispose();
      }
    } finally {
      source.dispose();
    }
  });

  test("importDocument handles clearHistory, undo checkpoints, and flushes subscriber notifications", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const p1 = await ds.createBlock({ kind: "paragraph", text: "Original" });
      const beforeJson = ds.exportDocumentJson();
      const checkpoint = ds.createUndoCheckpoint();
      await ds.replaceTextUtf16Range(p1.textId!, 8, 0, " edited");
      assert.equal(ds.canUndo(), true);

      let rootNotifs = 0;
      let textNotifs = 0;
      const offRoot = ds.subscribeRootChildren(() => {
        rootNotifs += 1;
      });
      const offText = ds.subscribeText(p1.textId!, () => {
        textNotifs += 1;
      });

      // Default importDocument clears history and invalidates prior checkpoints
      const other = new ArcaInMemoryBlockDataSource();
      const pOther = await other.createBlock({ kind: "heading", level: 2, text: "Imported" });
      await other.createBlock({ kind: "paragraph", text: "Second imported block" });
      const importedJson = other.exportDocumentJson();
      other.dispose();

      ds.importDocument(importedJson);
      assert.equal(ds.canUndo(), false);
      assert.equal(ds.canRedo(), false);
      assert.equal(rootNotifs, 1);
      assert.equal(textNotifs, 1);
      assert.equal(ds.getBlock(pOther.blockId)?.typeId, "core.heading");
      assert.equal(readBlockIntField(ds.getBlock(pOther.blockId)!, "level"), 2);
      await assert.rejects(
        () => ds.undoToCheckpoint(checkpoint),
        (err: unknown) =>
          err instanceof ArcaUndoCheckpointInvalidError && err.reason === "stale-epoch",
      );

      // clearHistory: false preserves undo point so undo() restores pre-import state
      ds.importDocument(beforeJson, { clearHistory: false });
      assert.equal(ds.canUndo(), true);
      assert.equal(ds.getText(p1.textId!)?.visibleText, "Original");
      await ds.undo();
      assert.equal(ds.getBlock(pOther.blockId)?.typeId, "core.heading");
      assert.equal(ds.getText(pOther.textId!)?.visibleText, "Imported");

      offRoot();
      offText();
    } finally {
      ds.dispose();
    }
  });

  test("exportPlainText and exportHtml safely render nested blocks and strip unsafe links", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      await ds.createBlock({ kind: "heading", level: 2, text: "Summary" });
      const p = await ds.createBlock({ kind: "paragraph", text: "<script> & click" });
      await ds.setTextMark(p.textId!, 11, 16, "core.link", "javascript:alert(1)", "Fixed");
      const ok = await ds.createBlock({ kind: "bulleted-list", text: "Docs" });
      await ds.setTextMark(ok.textId!, 0, 4, "core.link", "https://example.com/docs", "Fixed");
      await ds.createBlock({ kind: "callout", text: "Inside callout" });

      const plain = ds.exportPlainText();
      assert.equal(plain, "Summary\n<script> & click\n- Docs\nInside callout");

      const html = ds.exportHtml();
      assert.ok(html.includes("<h2>Summary</h2>"));
      assert.ok(html.includes("&lt;script&gt; &amp; click"));
      assert.ok(!html.includes("<script>"));
      assert.ok(!html.includes("javascript:"));
      assert.ok(html.includes('<ul><li><a href="https://example.com/docs">Docs</a></li></ul>'));
      assert.ok(html.includes("<p>Inside callout</p>"));
    } finally {
      ds.dispose();
    }
  });

  test("strictly rejects malformed, wrong-version, out-of-bounds, and inconsistent inputs without mutating state", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const p = await ds.createBlock({ kind: "paragraph", text: "Safe" });
      const beforeJson = ds.exportDocumentJson();

      const b1 = idHex(1);
      const b2 = idHex(2);
      const t1 = idHex(11);

      const invalidPayloads: ReadonlyArray<readonly [string, ArcaInMemoryDocumentSnapshotV1 | string]> = [
        ["empty string", ""],
        ["invalid JSON", "{not valid"],
        ["non-object root", "[]"],
        [
          "wrong version 2",
          JSON.stringify({ version: 2, rootChildren: [], blocks: [], texts: [] }),
        ],
        [
          "string version",
          JSON.stringify({ version: "1", rootChildren: [], blocks: [], texts: [] }),
        ],
        [
          "non-hex block ID",
          JSON.stringify({ version: 1, rootChildren: ["not-hex"], blocks: [], texts: [] }),
        ],
        [
          "dangling rootChildren",
          JSON.stringify({ version: 1, rootChildren: [b1], blocks: [], texts: [] }),
        ],
        [
          "duplicate rootChildren",
          JSON.stringify({
            version: 1,
            rootChildren: [b1, b1],
            blocks: [
              {
                id: b1,
                typeId: "core.horizontal-rule",
                schemaVersion: 1,
                lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
                fields: {},
                slots: {},
              },
            ],
            texts: [],
          }),
        ],
        [
          "dangling ownedText reference",
          JSON.stringify({
            version: 1,
            rootChildren: [b1],
            blocks: [
              {
                id: b1,
                typeId: "core.paragraph",
                schemaVersion: 1,
                lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
                fields: { text: { kind: "ownedText", textIdHex: t1 } },
                slots: {},
              },
            ],
            texts: [],
          }),
        ],
        [
          "mark range out of bounds",
          JSON.stringify({
            version: 1,
            rootChildren: [],
            blocks: [],
            texts: [
              {
                id: t1,
                visibleText: "abc",
                marks: [{ key: "core.bold", start: 0, end: 5, value: { k: "bool", v: true } }],
                inlines: [],
              },
            ],
          }),
        ],
        [
          "inline index not U+FFFC",
          JSON.stringify({
            version: 1,
            rootChildren: [],
            blocks: [],
            texts: [
              {
                id: t1,
                visibleText: "abc",
                marks: [],
                inlines: [{ index: 1, kind: "core.mention", value: { k: "null" } }],
              },
            ],
          }),
        ],
        [
          "unknown inline kind",
          JSON.stringify({
            version: 1,
            rootChildren: [],
            blocks: [],
            texts: [
              {
                id: t1,
                visibleText: "\uFFFC",
                marks: [],
                inlines: [{ index: 0, kind: "custom.evil", value: { k: "null" } }],
              },
            ],
          }),
        ],
        [
          "negative value tagged uint",
          JSON.stringify({
            version: 1,
            rootChildren: [b1],
            blocks: [
              {
                id: b1,
                typeId: "core.heading",
                schemaVersion: 1,
                lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
                fields: { level: { kind: "value", isSet: true, value: { k: "uint", v: "-1" } } },
                slots: {},
              },
            ],
            texts: [],
          }),
        ],
        [
          "slot cycle between detached blocks",
          JSON.stringify({
            version: 1,
            rootChildren: [],
            blocks: [
              {
                id: b1,
                typeId: "core.callout",
                schemaVersion: 1,
                lifecycle: { state: "attached", target: slotTarget(b2, "content"), index: 0 },
                fields: {},
                slots: { content: [b2] },
              },
              {
                id: b2,
                typeId: "core.callout",
                schemaVersion: 1,
                lifecycle: { state: "attached", target: slotTarget(b1, "content"), index: 0 },
                fields: {},
                slots: { content: [b1] },
              },
            ],
            texts: [],
          }),
        ],
        [
          "comment referencing missing text",
          JSON.stringify({
            version: 1,
            rootChildren: [],
            blocks: [],
            texts: [],
            comments: {
              [t1]: [
                {
                  commentIdHex: idHex(99),
                  textIdHex: t1,
                  start: 0,
                  end: 0,
                  status: "open",
                  messages: [],
                  quotedContext: null,
                  createdBy: { kind: "text", value: "ada" },
                },
              ],
            },
          }),
        ],
        [
          "comment textIdHex mismatch",
          JSON.stringify({
            version: 1,
            rootChildren: [],
            blocks: [],
            texts: [{ id: t1, visibleText: "hi", marks: [], inlines: [] }],
            comments: {
              [t1]: [
                {
                  commentIdHex: idHex(99),
                  textIdHex: idHex(12),
                  start: 0,
                  end: 1,
                  status: "open",
                  messages: [],
                  quotedContext: null,
                  createdBy: { kind: "text", value: "ada" },
                },
              ],
            },
          }),
        ],
        [
          "oversized CBOR nesting depth",
          (() => {
            let nested: unknown = { k: "null" };
            for (let d = 0; d < 20; d += 1) {
              nested = { k: "array", v: [nested] };
            }
            return JSON.stringify({
              version: 1,
              rootChildren: [b1],
              blocks: [
                {
                  id: b1,
                  typeId: "com.test.deep",
                  schemaVersion: 1,
                  lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
                  fields: { deep: { kind: "value", isSet: true, value: nested } },
                  slots: {},
                },
              ],
              texts: [],
            });
          })(),
        ],
      ];

      for (const [label, payload] of invalidPayloads) {
        assert.throws(
          () => deserializeInMemoryDocument(payload),
          `${label}: deserializeInMemoryDocument must reject`,
        );
        assert.throws(
          () => ds.importDocument(payload),
          `${label}: importDocument must reject`,
        );
      }

      // Existing state must remain 100% untouched after all rejected imports
      assert.equal(ds.exportDocumentJson(), beforeJson);
      assert.equal(ds.getText(p.textId!)?.visibleText, "Safe");

      // fromDocument respects options.canEditInline and does not pollute Object.prototype on __proto__ keys
      const protoJson = JSON.stringify({
        version: 1,
        rootChildren: [b1],
        blocks: [
          {
            id: b1,
            typeId: "com.test.proto",
            schemaVersion: 1,
            lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
            fields: {
              ["__proto__"]: { kind: "value", isSet: true, value: { k: "text", v: "safe" } },
            },
            slots: {},
          },
        ],
        texts: [],
      });
      const readOnlyDs = ArcaInMemoryBlockDataSource.fromDocument(protoJson, {
        canEditInline: false,
      });
      try {
        assert.equal(readOnlyDs.canEditInline, false);
        assert.equal(({} as Record<string, unknown>)["polluted"], undefined);
        assert.equal(readBlockStringField(readOnlyDs.getBlock(b1)!, "__proto__"), "safe");
        assert.ok(readOnlyDs.exportDocumentJson().includes('"__proto__":'));
      } finally {
        readOnlyDs.dispose();
      }
    } finally {
      ds.dispose();
    }
  });

  test("rejects mismatched lifecycle.index, non-attached parents with slot children, and handles deep linear chains without stack overflow", () => {
    const b1 = idHex(0x6001);
    const b2 = idHex(0x6002);
    const b3 = idHex(0x6003);

    const expectInvalidRange = (label: string, payload: ArcaInMemoryDocumentSnapshotV1 | string) => {
      assert.throws(
        () => deserializeInMemoryDocument(payload),
        (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
        `${label}: must reject with typed ArcaError("InvalidRange")`,
      );
    };

    // (a1) corrupt lifecycle.index in rootChildren
    expectInvalidRange("rootChildren lifecycle.index 999", {
      version: 1,
      rootChildren: [b1],
      blocks: [
        {
          id: b1,
          typeId: "core.horizontal-rule",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 999 },
          fields: {},
          slots: {},
        },
      ],
      texts: [],
    });

    // (a2) swapped lifecycle.index in rootChildren
    expectInvalidRange("rootChildren swapped indices", {
      version: 1,
      rootChildren: [b1, b2],
      blocks: [
        {
          id: b1,
          typeId: "core.horizontal-rule",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 1 },
          fields: {},
          slots: {},
        },
        {
          id: b2,
          typeId: "core.horizontal-rule",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
          fields: {},
          slots: {},
        },
      ],
      texts: [],
    });

    // (a3) corrupt lifecycle.index in parent.slots[slot]
    expectInvalidRange("slot child lifecycle.index mismatch", {
      version: 1,
      rootChildren: [b1],
      blocks: [
        {
          id: b1,
          typeId: "core.callout",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
          fields: {},
          slots: { content: [b2, b3] },
        },
        {
          id: b2,
          typeId: "core.horizontal-rule",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: slotTarget(b1, "content"), index: 0 },
          fields: {},
          slots: {},
        },
        {
          id: b3,
          typeId: "core.horizontal-rule",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: slotTarget(b1, "content"), index: 5 },
          fields: {},
          slots: {},
        },
      ],
      texts: [],
    });

    // (b1) tombstoned parent block with non-empty slots containing attached child
    expectInvalidRange("tombstoned parent with attached slot child", {
      version: 1,
      rootChildren: [],
      blocks: [
        {
          id: b1,
          typeId: "core.callout",
          schemaVersion: 1,
          lifecycle: { state: "tombstoned" },
          fields: {},
          slots: { content: [b2] },
        },
        {
          id: b2,
          typeId: "core.horizontal-rule",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: slotTarget(b1, "content"), index: 0 },
          fields: {},
          slots: {},
        },
      ],
      texts: [],
    });

    // (b2) detached parent block with non-empty slots containing attached child
    expectInvalidRange("detached parent with attached slot child", {
      version: 1,
      rootChildren: [],
      blocks: [
        {
          id: b1,
          typeId: "core.callout",
          schemaVersion: 1,
          lifecycle: { state: "detached" },
          fields: {},
          slots: { content: [b2] },
        },
        {
          id: b2,
          typeId: "core.horizontal-rule",
          schemaVersion: 1,
          lifecycle: { state: "attached", target: slotTarget(b1, "content"), index: 0 },
          fields: {},
          slots: {},
        },
      ],
      texts: [],
    });

    // (c1) deeply nested linear chain (8,500 nested blocks) succeeds iteratively across
    // deserializeInMemoryDocument, fromDocument, exportPlainText, and exportHtml
    const depth = 8_500;
    const leafTextId = idHex(0x9000_0001);
    const deepBlocks: Array<{
      readonly id: string;
      readonly typeId: string;
      readonly schemaVersion: number;
      readonly lifecycle:
        | { readonly state: "attached"; readonly target: PlacementTarget; readonly index: number };
      readonly fields: Readonly<Record<string, { readonly kind: "ownedText"; readonly textIdHex: string }>>;
      readonly slots: Readonly<Record<string, readonly string[]>>;
    }> = [];
    for (let i = 0; i < depth; i += 1) {
      const id = idHex(0x7000_0000 + i);
      const isRoot = i === 0;
      const isLeaf = i === depth - 1;
      deepBlocks.push({
        id,
        typeId: isLeaf ? "core.paragraph" : "core.callout",
        schemaVersion: 1,
        lifecycle: {
          state: "attached",
          target: isRoot ? { kind: "scopeRoot" } : slotTarget(idHex(0x7000_0000 + i - 1), "content"),
          index: 0,
        },
        fields: isLeaf ? { text: { kind: "ownedText", textIdHex: leafTextId } } : {},
        slots: isLeaf ? {} : { content: [idHex(0x7000_0000 + i + 1)] },
      });
    }
    const deepSnapshot: ArcaInMemoryDocumentSnapshotV1 = {
      version: 1,
      rootChildren: [idHex(0x7000_0000)],
      blocks: deepBlocks,
      texts: [{ id: leafTextId, visibleText: "Deep leaf ok", marks: [], inlines: [] }],
    };

    const decodedDeep = deserializeInMemoryDocument(deepSnapshot);
    assert.equal(decodedDeep.blocks.size, depth);
    const deepDs = ArcaInMemoryBlockDataSource.fromDocument(deepSnapshot);
    try {
      assert.equal(deepDs.exportPlainText(), "Deep leaf ok");
      assert.equal(deepDs.exportHtml(), "<p>Deep leaf ok</p>");
    } finally {
      deepDs.dispose();
    }

    // (c2) deeply nested cycle (8,500 blocks) rejects with typed ArcaError("InvalidRange"), NOT RangeError
    const deepCycleBlocks = deepBlocks.map((b, i) => {
      if (i === 0) {
        return {
          ...b,
          lifecycle: {
            state: "attached" as const,
            target: slotTarget(idHex(0x7000_0000 + depth - 1), "content"),
            index: 0,
          },
        };
      }
      if (i === depth - 1) {
        return {
          ...b,
          typeId: "core.callout",
          fields: {},
          slots: { content: [idHex(0x7000_0000)] },
        };
      }
      return b;
    });
    expectInvalidRange("deep 8,500-node cycle", {
      version: 1,
      rootChildren: [],
      blocks: deepCycleBlocks,
      texts: [],
    });
  });
});
