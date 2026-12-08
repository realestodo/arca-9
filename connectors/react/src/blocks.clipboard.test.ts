import assert from "node:assert/strict";
import test, { after, describe } from "node:test";

import { JSDOM } from "jsdom";

import { Cbor, mentionValue } from "@arca9/collab/client";

import {
  ARCA_CLIPBOARD_MIME,
  ArcaInMemoryBlockDataSource,
  cborToClipboardJson,
  clipboardBlockSpec,
  clipboardBlockToTextSnapshot,
  clipboardBlocksFromParsedPaste,
  clipboardBlocksFromPlainText,
  clipboardJsonToCbor,
  parseArcaClipboardPayload,
  resolveClipboardReplacement,
  serializeDocumentRange,
  type ArcaClipboardBlock,
  type ArcaParsedPasteBlock,
  type ArcaSerializableSlice,
} from "./blocks";

const dom = new JSDOM("<!doctype html><html><body></body></html>");
(globalThis as { DOMParser?: typeof DOMParser }).DOMParser = dom.window
  .DOMParser as unknown as typeof DOMParser;
after(() => {
  dom.window.close();
});

async function fixtureSlices(): Promise<readonly ArcaSerializableSlice[]> {
  const ds = new ArcaInMemoryBlockDataSource();
  const r1 = await ds.createBlock({ kind: "paragraph", text: "Hotel block eight" });
  await ds.setTextMark(r1.textId!, 6, 11, "core.bold", true);
  const r2 = await ds.createBlock({ kind: "heading", level: 2, text: "India  nine" });
  await ds.insertTextInline(r2.textId!, 6, "core.mention", mentionValue("user:ana", "Ana"));
  const r3 = await ds.createBlock({ kind: "bulleted-list", text: "Juliet block ten" });
  const slice = (made: { blockId: string; textId: string | null }, from: number, to: number): ArcaSerializableSlice => ({
    block: ds.getBlock(made.blockId)!,
    text: ds.getText(made.textId!)!,
    fromUtf16: from,
    toUtf16: to,
  });
  const heading = ds.getText(r2.textId!)!;
  return [slice(r1, 6, 17), slice(r2, 0, heading.visibleText.length), slice(r3, 0, 7)];
}

describe("G1 clipboard: serialization (G1-04 shape)", () => {
  test("serializeDocumentRange writes plain text, semantic html and the private payload", async () => {
    const out = serializeDocumentRange(await fixtureSlices());
    assert.equal(out.plain, "block eight\nIndia Ana nine\n- Juliet ");
    assert.equal(out.html, "<p><strong>block</strong> eight</p><h2>India Ana nine</h2><ul><li>Juliet </li></ul>");
    const parsed = JSON.parse(out.json) as {
      version: number;
      blocks: Array<{ type: string; fields: Record<string, unknown>; text: string; marks: unknown[]; inlines: Array<{ offset: number; kind: string }>; slots: unknown }>;
    };
    assert.equal(parsed.version, 1);
    assert.deepEqual(
      parsed.blocks.map((b) => b.type),
      ["core.paragraph", "core.heading", "core.paragraph"],
    );
    assert.equal(parsed.blocks[0]!.text, "block eight");
    assert.deepEqual(parsed.blocks[0]!.marks, [
      { key: "core.bold", start: 0, end: 5, value: { k: "bool", v: true } },
    ]);
    assert.equal(parsed.blocks[1]!.fields["level"], 2);
    assert.equal(parsed.blocks[1]!.text, "India ￼ nine");
    assert.equal(parsed.blocks[1]!.inlines.length, 1);
    assert.equal(parsed.blocks[1]!.inlines[0]!.offset, 6);
    assert.equal(parsed.blocks[1]!.inlines[0]!.kind, "core.mention");
    assert.equal(parsed.blocks[2]!.fields["list_type"], "bulleted");
    assert.equal(parsed.blocks[2]!.text, "Juliet ");
    assert.deepEqual(parsed.blocks[0]!.slots, {});
  });

  test("the html has three block elements and no styles", async () => {
    const out = serializeDocumentRange(await fixtureSlices());
    const doc = new JSDOM(out.html).window.document;
    assert.equal(doc.body.querySelectorAll("p,h1,h2,h3,h4,h5,h6,li,blockquote,pre").length, 3);
    assert.equal(doc.body.querySelectorAll("[style]").length, 0);
    assert.equal(doc.body.querySelectorAll("script").length, 0);
  });
});

describe("G1 clipboard: html safety", () => {
  test("html escapes text and refuses unsafe link schemes", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    const plain = await ds.createBlock({ kind: "paragraph", text: "<script>alert(1)</script> & \"x\"" });
    const linked = await ds.createBlock({ kind: "paragraph", text: "click" });
    await ds.setTextMark(linked.textId!, 0, 5, "core.link", "javascript:alert(1)", "Fixed");
    const ok = await ds.createBlock({ kind: "paragraph", text: "docs" });
    await ds.setTextMark(ok.textId!, 0, 4, "core.link", "https://example.com/docs", "Fixed");
    const slice = (made: { blockId: string; textId: string | null }): ArcaSerializableSlice => {
      const text = ds.getText(made.textId!)!;
      return { block: ds.getBlock(made.blockId)!, text, fromUtf16: 0, toUtf16: text.visibleText.length };
    };
    const html = serializeDocumentRange([slice(plain), slice(linked), slice(ok)]).html;
    assert.ok(html.includes("&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;x&quot;"));
    assert.ok(!html.includes("<script>"));
    assert.ok(!html.includes("javascript:"));
    assert.ok(html.includes('<a href="https://example.com/docs">docs</a>'));
  });
});

describe("G1 clipboard: private payload parsing", () => {
  test("round trip through the JSON text is lossless", async () => {
    const out = serializeDocumentRange(await fixtureSlices());
    const parsed = parseArcaClipboardPayload(out.json);
    assert.ok(parsed);
    assert.deepEqual(JSON.parse(JSON.stringify(parsed)), JSON.parse(out.json));
    assert.equal(ARCA_CLIPBOARD_MIME, "application/x-arca9-blocks+json");
  });

  test("cbor json form is lossless for bytes, bigints, nested maps", () => {
    const value = Cbor.map([
      [Cbor.text("n"), Cbor.int(-5)],
      [Cbor.text("big"), Cbor.uint(18446744073709551615n)],
      [Cbor.text("b"), Cbor.bytes(new Uint8Array([0, 15, 255]))],
      [Cbor.text("list"), Cbor.array([Cbor.bool(true), Cbor.null(), Cbor.text("x")])],
    ]);
    const back = clipboardJsonToCbor(JSON.parse(JSON.stringify(cborToClipboardJson(value))));
    assert.ok(back);
    assert.deepEqual(back, value);
  });

  test("parseArcaClipboardPayload rejects malformed or hostile payloads without throwing", () => {
    const block = (extra: Record<string, unknown>) => ({
      type: "core.paragraph",
      fields: {},
      text: "ab￼cd",
      marks: [],
      inlines: [],
      slots: {},
      ...extra,
    });
    const payload = (blocks: unknown) => JSON.stringify({ version: 1, blocks });
    assert.equal(parseArcaClipboardPayload(""), null);
    assert.equal(parseArcaClipboardPayload("not json"), null);
    assert.equal(parseArcaClipboardPayload(JSON.stringify({ version: 2, blocks: [block({})] })), null);
    assert.equal(parseArcaClipboardPayload(payload([])), null);
    assert.equal(parseArcaClipboardPayload(payload("x")), null);
    assert.ok(parseArcaClipboardPayload(payload([block({})])));
    assert.equal(parseArcaClipboardPayload(payload([block({ text: 5 })])), null);
    assert.equal(
      parseArcaClipboardPayload(
        payload([block({ marks: [{ key: "core.bold", start: 0, end: 99, value: { k: "bool", v: true } }] })]),
      ),
      null,
    );
    assert.equal(
      parseArcaClipboardPayload(
        payload([block({ marks: [{ key: "core.bold", start: 3, end: 3, value: { k: "bool", v: true } }] })]),
      ),
      null,
    );
    assert.equal(
      parseArcaClipboardPayload(
        payload([block({ inlines: [{ offset: 0, kind: "core.mention", value: { k: "null" } }] })]),
      ),
      null,
    );
    assert.ok(
      parseArcaClipboardPayload(
        payload([block({ inlines: [{ offset: 2, kind: "core.mention", value: { k: "null" } }] })]),
      ),
    );
    let nested: unknown = { k: "null" };
    for (let i = 0; i < 40; i += 1) {
      nested = { k: "array", v: [nested] };
    }
    assert.equal(
      parseArcaClipboardPayload(
        payload([block({ marks: [{ key: "core.bold", start: 0, end: 1, value: nested }] })]),
      ),
      null,
    );
    assert.equal(parseArcaClipboardPayload(payload([block({ fields: { a: { b: 1 } } })])), null);
  });
});

describe("G1 clipboard: fragments", () => {
  test("clipboardBlockToTextSnapshot converts UTF-16 offsets to scalar indices", () => {
    const block: ArcaClipboardBlock = {
      type: "core.paragraph",
      fields: {},
      text: "\u{1F600}ab￼z",
      marks: [{ key: "core.bold", start: 2, end: 4, value: { k: "bool", v: true } }],
      inlines: [{ offset: 4, kind: "core.mention", value: cborToClipboardJson(mentionValue("user:ana", "Ana")) }],
      slots: {},
    };
    const snapshot = clipboardBlockToTextSnapshot(block, "t");
    assert.equal(snapshot.id, "t");
    assert.equal(snapshot.visibleText, block.text);
    assert.deepEqual(
      snapshot.marks.map((m) => [m.key, m.start, m.end]),
      [["core.bold", 1, 3]],
    );
    assert.deepEqual(
      snapshot.inlines.map((i) => [i.index, i.kind]),
      [[3, "core.mention"]],
    );
  });

  test("clipboardBlockSpec maps types and clamps values", () => {
    const base = { text: "x", marks: [], inlines: [], slots: {} };
    assert.deepEqual(
      clipboardBlockSpec({ ...base, type: "core.paragraph", fields: { list_type: "bulleted", indent: 2 } }),
      { kind: "paragraph", listType: "bulleted", indent: 2 },
    );
    assert.deepEqual(
      clipboardBlockSpec({ ...base, type: "core.paragraph", fields: { list_type: "task", checked: true } }),
      { kind: "paragraph", listType: "task", checked: true },
    );
    assert.deepEqual(clipboardBlockSpec({ ...base, type: "core.heading", fields: { level: 9 } }), {
      kind: "heading",
      level: 6,
    });
    assert.deepEqual(clipboardBlockSpec({ ...base, type: "core.heading", fields: {} }), {
      kind: "heading",
      level: 2,
    });
    assert.deepEqual(
      clipboardBlockSpec({ ...base, type: "core.code-block", fields: { language: "ts" } }),
      { kind: "code-block", language: "ts" },
    );
    assert.deepEqual(clipboardBlockSpec({ ...base, type: "core.blockquote", fields: {} }), {
      kind: "blockquote",
    });
    assert.deepEqual(clipboardBlockSpec({ ...base, type: "core.image", fields: {} }), {
      kind: "paragraph",
    });
  });

  test("clipboardBlocksFromPlainText splits lines and drops only separating blank lines", () => {
    const texts = (value: string) => clipboardBlocksFromPlainText(value).map((b) => b.text);
    assert.deepEqual(texts("uno\ndos\ntres"), ["uno", "dos", "tres"]);
    assert.deepEqual(texts("uno\n\n\ndos"), ["uno", "dos"]);
    assert.deepEqual(texts("uno\n"), ["uno", ""]);
    assert.deepEqual(texts("\nuno"), ["", "uno"]);
    assert.deepEqual(texts("\n"), ["", ""]);
    assert.deepEqual(texts("a\r\nb\rc"), ["a", "b", "c"]);
    assert.ok(clipboardBlocksFromPlainText("a\nb").every((b) => b.type === "core.paragraph"));
  });

  test("clipboardBlocksFromParsedPaste converts scalar mark offsets to UTF-16", () => {
    const parsed: ArcaParsedPasteBlock[] = [
      { kind: "heading", headingLevel: 3, text: "Hi", marks: [] },
      {
        kind: "bulleted-list",
        text: "a\u{1F600}b",
        marks: [{ key: "bold", value: Cbor.bool(true), startOffsetScalar: 2, endOffsetScalar: 3 }],
      },
      { kind: "blockquote", text: "q", marks: [] },
    ];
    const blocks = clipboardBlocksFromParsedPaste(parsed);
    assert.deepEqual(
      blocks.map((b) => b.type),
      ["core.heading", "core.paragraph", "core.blockquote"],
    );
    assert.equal(blocks[0]!.fields["level"], 3);
    assert.equal(blocks[1]!.fields["list_type"], "bulleted");
    assert.deepEqual(blocks[1]!.marks, [
      { key: "core.bold", start: 3, end: 4, value: { k: "bool", v: true } },
    ]);
  });

  test("resolveClipboardReplacement prefers the private payload, then html, then plain text", async () => {
    const out = serializeDocumentRange(await fixtureSlices());
    const fromPrivate = resolveClipboardReplacement((type) =>
      type === ARCA_CLIPBOARD_MIME ? out.json : type === "text/plain" ? "ignored" : "",
    );
    assert.equal(fromPrivate?.kind, "blocks");
    const fromHtml = resolveClipboardReplacement((type) =>
      type === "text/html" ? "<p>one</p><p>two</p>" : "",
    );
    assert.equal(fromHtml?.kind, "blocks");
    assert.equal(fromHtml?.kind === "blocks" ? fromHtml.blocks.length : 0, 2);
    const multiLine = resolveClipboardReplacement((type) => (type === "text/plain" ? "uno\ndos\ntres" : ""));
    assert.equal(multiLine?.kind === "blocks" ? multiLine.blocks.length : 0, 3);
    const oneLine = resolveClipboardReplacement((type) => (type === "text/plain" ? "hello" : ""));
    assert.deepEqual(oneLine, { kind: "text", text: "hello" });
    assert.equal(resolveClipboardReplacement(() => ""), null);
    const badPrivate = resolveClipboardReplacement((type) =>
      type === ARCA_CLIPBOARD_MIME ? "{bad" : type === "text/plain" ? "fallback" : "",
    );
    assert.deepEqual(badPrivate, { kind: "text", text: "fallback" });
  });
});
