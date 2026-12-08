import assert from "node:assert/strict";
import test, { after, describe } from "node:test";

import type { PlacementTarget } from "@arca9/collab/client";
import { JSDOM } from "jsdom";

import {
  ARCA_COLUMN_GROUP_MAX_COLUMNS,
  DEFAULT_ARCA_LINK_SCHEMES,
  clampArcaColumnGroupCount,
  computeBlockDropPosition,
  hasFilesInDragTypes,
  htmlContainsImage,
  isBlockInSubtree,
  parseRichHtmlPaste,
  pickNearestBlockByY,
  planArcaBlockMove,
  planBlockMoveNeighbors,
  readPasteStyleIntent,
  validateArcaLinkUrl,
  type ArcaBlockDropReader,
  type ArcaBlockNodeSnapshot,
} from "./blocks";

const dom = new JSDOM("<!doctype html><html><body></body></html>");
(globalThis as typeof globalThis & { DOMParser: typeof DOMParser }).DOMParser =
  dom.window.DOMParser;

after(() => {
  dom.window.close();
});

const ROOT: PlacementTarget = { kind: "scopeRoot" };

function slot(parentIdHex: string, name: string): PlacementTarget {
  return { kind: "slot", parentIdHex, slot: name };
}

function block(id: string, target: PlacementTarget | null): ArcaBlockNodeSnapshot {
  return {
    id,
    typeId: "core.paragraph",
    schemaVersion: 1,
    lifecycle:
      target === null ? { state: "detached" } : { state: "attached", target, index: 0 },
    fields: new Map(),
    slots: new Map(),
  };
}

/** s1 and s2 at the root; p1 p2 p3 in s1/content; q1 in s2/content; "gone" is detached. */
function reader(): ArcaBlockDropReader {
  const blocks = new Map<string, ArcaBlockNodeSnapshot>([
    ["s1", block("s1", ROOT)],
    ["s2", block("s2", ROOT)],
    ["p1", block("p1", slot("s1", "content"))],
    ["p2", block("p2", slot("s1", "content"))],
    ["p3", block("p3", slot("s1", "content"))],
    ["q1", block("q1", slot("s2", "content"))],
    ["gone", block("gone", null)],
  ]);
  const children = new Map<string, readonly string[]>([
    ["s1/content", ["p1", "p2", "p3"]],
    ["s2/content", ["q1"]],
  ]);
  return {
    getBlock: (id) => blocks.get(id) ?? null,
    getRootChildren: () => ["s1", "s2"],
    getSlotChildren: (parentId, slotName) => children.get(`${parentId}/${slotName}`) ?? [],
  };
}

function marksOf(html: string): string[] {
  return parseRichHtmlPaste(html).flatMap((b) =>
    b.marks.map((m) => `${m.key}:${m.startOffsetScalar}-${m.endOffsetScalar}`),
  );
}

describe("G10 link scheme predicate", () => {
  test("DEFAULT_ARCA_LINK_SCHEMES is the frozen four-scheme default", () => {
    assert.deepEqual([...DEFAULT_ARCA_LINK_SCHEMES], ["http", "https", "mailto", "tel"]);
    assert.equal(Object.isFrozen(DEFAULT_ARCA_LINK_SCHEMES), true);
  });

  test("validateArcaLinkUrl accepts web, mailto and tel links and returns the normalized href", () => {
    assert.equal(validateArcaLinkUrl("https://example.com/docs"), "https://example.com/docs");
    assert.equal(
      validateArcaLinkUrl("  https://cdn.example.com/photo.png?w=800  "),
      "https://cdn.example.com/photo.png?w=800",
    );
    assert.equal(validateArcaLinkUrl("http://localhost:8080/a"), "http://localhost:8080/a");
    assert.equal(validateArcaLinkUrl("mailto:ana@example.com"), "mailto:ana@example.com");
    assert.equal(validateArcaLinkUrl("tel:+56912345678"), "tel:+56912345678");
    assert.ok(validateArcaLinkUrl("MAILTO:ana@example.com")?.startsWith("mailto:"));
  });

  test("validateArcaLinkUrl refuses script schemes, unlisted schemes, schemeless and malformed input", () => {
    for (const bad of [
      "javascript:alert(1)",
      "JAVASCRIPT:alert(1)",
      "  javascript:alert(1)",
      "java\tscript:alert(1)",
      "java\nscript:alert(1)",
      "data:text/html,<b>x</b>",
      "vbscript:msgbox(1)",
      "file:///etc/passwd",
      "ftp://example.com/f",
      "example.com",
      "example.com:8080",
      "/relative/path",
      "//example.com/x",
      "http:no-slashes",
      "https:///missing-host",
      "mailto:",
      "tel:",
      "   ",
      "",
    ]) {
      assert.equal(validateArcaLinkUrl(bad), null, JSON.stringify(bad));
    }
  });

  test("validateArcaLinkUrl honours a host list but never script schemes", () => {
    assert.equal(validateArcaLinkUrl("sms:+56912345678", ["sms"]), "sms:+56912345678");
    assert.equal(validateArcaLinkUrl("https://a.example.com/", ["sms"]), null);
    assert.equal(validateArcaLinkUrl("javascript:alert(1)", ["javascript"]), null);
    assert.equal(validateArcaLinkUrl("data:text/plain,x", ["data"]), null);
    assert.equal(validateArcaLinkUrl("vbscript:x", ["vbscript"]), null);
    assert.ok(validateArcaLinkUrl("MAILTO:ana@example.com", [" Mailto: "])?.startsWith("mailto:"));
    assert.equal(validateArcaLinkUrl("https://a.example.com/", []), null);
  });
});

describe("G8 column group clamp", () => {
  test("clampArcaColumnGroupCount clamps to 1..5 and defaults to 2", () => {
    assert.equal(ARCA_COLUMN_GROUP_MAX_COLUMNS, 5);
    const cases: ReadonlyArray<readonly [number | undefined, number]> = [
      [6, 5],
      [5, 5],
      [4, 4],
      [2, 2],
      [1, 1],
      [0, 1],
      [-3, 1],
      [undefined, 2],
      [Number.NaN, 2],
      [2.9, 2],
      [Number.POSITIVE_INFINITY, 5],
      [Number.NEGATIVE_INFINITY, 1],
    ];
    for (const [requested, expected] of cases) {
      assert.equal(clampArcaColumnGroupCount(requested), expected, String(requested));
    }
  });
});

describe("G5 pure drop helpers", () => {
  test("computeBlockDropPosition splits a block at its midpoint", () => {
    assert.equal(computeBlockDropPosition(100, 40, 50), "before");
    assert.equal(computeBlockDropPosition(100, 40, 119), "before");
    assert.equal(computeBlockDropPosition(100, 40, 120), "after");
    assert.equal(computeBlockDropPosition(100, 40, 500), "after");
  });

  test("pickNearestBlockByY anchors on the nearest block and the last block below all of them", () => {
    const rows = [
      { blockId: "a", top: 0, bottom: 40 },
      { blockId: "b", top: 50, bottom: 90 },
    ];
    assert.deepEqual(pickNearestBlockByY(rows, -10), { blockId: "a", position: "before" });
    assert.deepEqual(pickNearestBlockByY(rows, 10), { blockId: "a", position: "before" });
    assert.deepEqual(pickNearestBlockByY(rows, 30), { blockId: "a", position: "after" });
    assert.deepEqual(pickNearestBlockByY(rows, 44), { blockId: "a", position: "after" });
    assert.deepEqual(pickNearestBlockByY(rows, 47), { blockId: "b", position: "before" });
    assert.deepEqual(pickNearestBlockByY(rows, 200), { blockId: "b", position: "after" });
    assert.equal(pickNearestBlockByY([], 5), null);
  });

  test("planBlockMoveNeighbors computes neighbours without the dragged block and detects no-ops", () => {
    const list = ["a", "b", "c", "d"];
    assert.deepEqual(planBlockMoveNeighbors(list, "c", "a", "before"), {
      index: 0,
      before: { kind: "start" },
      after: { kind: "component", componentIdHex: "a" },
      isNoop: false,
    });
    assert.deepEqual(planBlockMoveNeighbors(list, "c", "b", "after"), {
      index: 2,
      before: { kind: "component", componentIdHex: "b" },
      after: { kind: "component", componentIdHex: "d" },
      isNoop: true,
    });
    assert.deepEqual(planBlockMoveNeighbors(list, "a", "d", "after"), {
      index: 3,
      before: { kind: "component", componentIdHex: "d" },
      after: { kind: "end" },
      isNoop: false,
    });
    assert.deepEqual(planBlockMoveNeighbors(["a", "b"], "a", null, "after"), {
      index: 1,
      before: { kind: "component", componentIdHex: "b" },
      after: { kind: "end" },
      isNoop: false,
    });
    assert.equal(planBlockMoveNeighbors(["a", "b"], "b", null, "after")?.isNoop, true);
    assert.deepEqual(planBlockMoveNeighbors(["x", "y"], "c", "x", "before"), {
      index: 0,
      before: { kind: "start" },
      after: { kind: "component", componentIdHex: "x" },
      isNoop: false,
    });
    assert.equal(planBlockMoveNeighbors(list, "b", "b", "before"), null);
    assert.equal(planBlockMoveNeighbors(list, "b", "zzz", "before"), null);
  });

  test("hasFilesInDragTypes and htmlContainsImage read the drag payload shape", () => {
    assert.equal(hasFilesInDragTypes(["text/plain"]), false);
    assert.equal(hasFilesInDragTypes(["text/uri-list", "Files"]), true);
    assert.equal(hasFilesInDragTypes(null), false);
    assert.equal(hasFilesInDragTypes(undefined), false);
    assert.equal(hasFilesInDragTypes({ length: 1, 0: "Files" } as ArrayLike<string>), true);
    assert.equal(htmlContainsImage('<p><img src="x"></p>'), true);
    assert.equal(htmlContainsImage("<IMG SRC=x>"), true);
    assert.equal(htmlContainsImage("<img/>"), true);
    assert.equal(htmlContainsImage("<imgx>"), false);
    assert.equal(htmlContainsImage("<p>text</p>"), false);
  });

  test("isBlockInSubtree and planArcaBlockMove protect the hierarchy and re-resolve the target", () => {
    const r = reader();
    assert.equal(isBlockInSubtree(r, "p2", "s1"), true);
    assert.equal(isBlockInSubtree(r, "s1", "s1"), true);
    assert.equal(isBlockInSubtree(r, "s2", "s1"), false);
    assert.equal(isBlockInSubtree(r, "q1", "s1"), false);
    assert.equal(isBlockInSubtree(r, "nope", "s1"), false);

    const toTop = planArcaBlockMove(r, "p3", {
      blockId: "p1",
      position: "before",
      target: slot("s1", "content"),
      index: 0,
    });
    assert.ok(toTop);
    assert.deepEqual(toTop.target, slot("s1", "content"));
    assert.deepEqual(toTop.before, { kind: "start" });
    assert.deepEqual(toTop.after, { kind: "component", componentIdHex: "p1" });
    assert.equal(toTop.isNoop, false);

    const crossSlot = planArcaBlockMove(r, "p1", {
      blockId: "q1",
      position: "after",
      target: slot("s2", "content"),
      index: 1,
    });
    assert.ok(crossSlot);
    assert.deepEqual(crossSlot.target, slot("s2", "content"));
    assert.deepEqual(crossSlot.before, { kind: "component", componentIdHex: "q1" });
    assert.deepEqual(crossSlot.after, { kind: "end" });
    assert.equal(crossSlot.isNoop, false);

    const intoEmptyTail = planArcaBlockMove(r, "p1", {
      blockId: null,
      position: "after",
      target: slot("s2", "content"),
      index: 1,
    });
    assert.ok(intoEmptyTail);
    assert.deepEqual(intoEmptyTail.before, { kind: "component", componentIdHex: "q1" });

    const samePlace = planArcaBlockMove(r, "s1", {
      blockId: "s2",
      position: "before",
      target: ROOT,
      index: 1,
    });
    assert.ok(samePlace);
    assert.equal(samePlace.isNoop, true);

    assert.equal(
      planArcaBlockMove(r, "s1", {
        blockId: "p2",
        position: "after",
        target: slot("s1", "content"),
        index: 2,
      }),
      null,
      "a block never moves into its own subtree",
    );
    assert.equal(
      planArcaBlockMove(r, "s1", {
        blockId: null,
        position: "after",
        target: slot("s1", "content"),
        index: 3,
      }),
      null,
      "a block never moves into its own slot",
    );
    assert.equal(
      planArcaBlockMove(r, "gone", {
        blockId: "p1",
        position: "before",
        target: slot("s1", "content"),
        index: 0,
      }),
      null,
    );
    assert.equal(
      planArcaBlockMove(r, "p1", {
        blockId: "nope",
        position: "before",
        target: slot("s1", "content"),
        index: 0,
      }),
      null,
    );
  });
});

describe("G8 HTML paste style rule", () => {
  test("readPasteStyleIntent reads weight, style and decoration declarations", () => {
    assert.deepEqual(
      { ...readPasteStyleIntent(null) },
      { bold: null, italic: null, underline: null, strikethrough: null },
    );
    assert.equal(readPasteStyleIntent("font-weight:normal;").bold, false);
    assert.equal(readPasteStyleIntent("font-weight: 700").bold, true);
    assert.equal(readPasteStyleIntent("font-weight:600").bold, true);
    assert.equal(readPasteStyleIntent("font-weight:599").bold, false);
    assert.equal(readPasteStyleIntent("FONT-WEIGHT: BOLD !important").bold, true);
    assert.equal(readPasteStyleIntent("font-weight:inherit").bold, null);
    assert.equal(readPasteStyleIntent("font-style:italic").italic, true);
    assert.equal(readPasteStyleIntent("font-style:oblique 10deg").italic, true);
    assert.equal(readPasteStyleIntent("font-style:normal").italic, false);
    assert.equal(readPasteStyleIntent("text-decoration:none").underline, false);
    assert.equal(readPasteStyleIntent("text-decoration:underline").underline, true);
    assert.equal(readPasteStyleIntent("text-decoration:underline").strikethrough, false);
    assert.equal(readPasteStyleIntent("text-decoration-line:line-through").strikethrough, true);
    assert.equal(readPasteStyleIntent("color:red").underline, null);
  });

  test("parseRichHtmlPaste keeps Google Docs wrapper paragraphs apart and bolds only the real bold span", () => {
    const run = (weight: number, text: string): string =>
      `<span style="font-size:11pt;font-family:Arial,sans-serif;color:#000000;background-color:transparent;font-weight:${weight};font-style:normal;text-decoration:none;vertical-align:baseline;white-space:pre-wrap;">${text}</span>`;
    const para = (inner: string): string =>
      `<p dir="ltr" style="line-height:1.38;margin-top:0pt;margin-bottom:0pt;">${inner}</p>`;
    const html =
      `<meta charset='utf-8'><meta charset="utf-8"><b style="font-weight:normal;" id="docs-internal-guid-0a1b2c3d">` +
      para(run(400, "First paragraph plain words")) +
      para(run(400, "Second paragraph with a ") + run(700, "bold") + run(400, " word")) +
      `</b><br class="Apple-interchange-newline">`;
    const blocks = parseRichHtmlPaste(html);
    assert.equal(blocks.length, 2);
    assert.equal(blocks[0]!.kind, "paragraph");
    assert.equal(blocks[0]!.text, "First paragraph plain words");
    assert.deepEqual(blocks[0]!.marks, []);
    assert.equal(blocks[1]!.text, "Second paragraph with a bold word");
    assert.deepEqual(
      blocks[1]!.marks.map((m) => [m.key, m.startOffsetScalar, m.endOffsetScalar]),
      [["core.bold", 24, 28]],
    );
  });

  test("parseRichHtmlPaste applies style overrides to b, strong, i, em, u, s and spans", () => {
    assert.deepEqual(marksOf('<b style="font-weight:normal">x</b>'), []);
    assert.deepEqual(marksOf('<b style="font-weight:600">x</b>'), ["core.bold:0-1"]);
    assert.deepEqual(marksOf('<b style="font-weight:599">x</b>'), []);
    assert.deepEqual(marksOf("<strong>x</strong>"), ["core.bold:0-1"]);
    assert.deepEqual(marksOf('<span style="font-weight:bold">x</span>'), ["core.bold:0-1"]);
    assert.deepEqual(marksOf('<span style="font-weight:700">x</span>'), ["core.bold:0-1"]);
    assert.deepEqual(marksOf('<span style="font-weight:400">x</span>'), []);
    assert.deepEqual(marksOf("<span>x</span>"), []);
    assert.deepEqual(marksOf('<i style="font-style:normal">x</i>'), []);
    assert.deepEqual(marksOf("<em>x</em>"), ["core.italic:0-1"]);
    assert.deepEqual(marksOf('<span style="font-style:italic">x</span>'), ["core.italic:0-1"]);
    assert.deepEqual(marksOf('<u style="text-decoration:none">x</u>'), []);
    assert.deepEqual(marksOf("<u>x</u>"), ["core.underline:0-1"]);
    assert.deepEqual(marksOf('<s style="text-decoration:underline">x</s>'), []);
    assert.deepEqual(
      marksOf('<span style="text-decoration: underline line-through">x</span>'),
      ["core.underline:0-1", "core.strikethrough:0-1"],
    );
    assert.deepEqual(
      marksOf('<span style="text-decoration-line: line-through">x</span>'),
      ["core.strikethrough:0-1"],
    );
    assert.deepEqual(marksOf('<h2 style="font-weight:700">Title</h2>'), []);
  });

  test("parseRichHtmlPaste carries wrapper marks into the blocks it contains", () => {
    const blocks = parseRichHtmlPaste("<strong><p>one</p><p>two</p></strong>");
    assert.equal(blocks.length, 2);
    assert.deepEqual(
      blocks.map((b) => b.text),
      ["one", "two"],
    );
    assert.deepEqual(
      blocks.map((b) => b.marks.map((m) => `${m.key}:${m.startOffsetScalar}-${m.endOffsetScalar}`)),
      [["core.bold:0-3"], ["core.bold:0-3"]],
    );
    assert.deepEqual(marksOf('<a href="https://example.com/x"><div>card</div></a>'), [
      "core.link:0-4",
    ]);
    const flat = parseRichHtmlPaste("<b>a</b><b>b</b>");
    assert.equal(flat.length, 1);
    assert.equal(flat[0]!.text, "ab");
    assert.deepEqual(marksOf("<b>a</b><b>b</b>"), ["core.bold:0-1", "core.bold:1-2"]);
  });

  test("parseRichHtmlPaste filters link schemes", () => {
    assert.deepEqual(marksOf('<a href="mailto:a@b.co">x</a>'), ["core.link:0-1"]);
    assert.deepEqual(marksOf('<a href="tel:+56912345678">x</a>'), ["core.link:0-1"]);
    assert.deepEqual(marksOf('<a href="https://example.com/">x</a>'), ["core.link:0-1"]);
    assert.deepEqual(marksOf('<a href="javascript:alert(1)">x</a>'), []);
    assert.deepEqual(marksOf('<a href="data:text/html,x">x</a>'), []);
    const onlyHttps = parseRichHtmlPaste('<a href="mailto:a@b.co">x</a>', {
      linkSchemes: ["https"],
    });
    assert.deepEqual(
      onlyHttps.flatMap((b) => b.marks),
      [],
    );
  });

  test("parseRichHtmlPaste keeps the shape of the demo payload", () => {
    assert.deepEqual(
      marksOf(
        '<strong>BoldPaste</strong> <em>ItalicPaste</em> <a href="https://example.com">ExLink</a>',
      ),
      ["core.bold:0-9", "core.italic:10-21", "core.link:22-28"],
    );
    const blocks = parseRichHtmlPaste(
      '<strong>BoldPaste</strong> <em>ItalicPaste</em> <a href="https://example.com">ExLink</a>',
    );
    assert.equal(blocks.length, 1);
    assert.equal(blocks[0]!.text, "BoldPaste ItalicPaste ExLink");
  });
});
