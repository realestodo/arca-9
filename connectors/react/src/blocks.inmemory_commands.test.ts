import assert from "node:assert/strict";
import test, { describe } from "node:test";

import {
  ArcaInMemoryBlockDataSource,
  readBlockIntField,
  readBlockStringField,
  type ArcaBlockCreateSpec,
} from "./blocks";
import type { FieldView } from "@arca9/collab/client";
import type { ArcaBlockNodeSnapshot } from "./blocks";
import { mentionValue } from "@arca9/collab/client";

describe("In-memory data source: G8 list identity, heading Enter, Backspace after a non-text block", () => {
  test("Enter at offset 0 of a non-empty heading adds an empty paragraph above and keeps the heading", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const above = await ds.createBlock({ kind: "paragraph", text: "above" });
      const heading = await ds.createBlock({ kind: "heading", level: 2, text: "Foxtrot heading" });
      const result = await ds.splitBlock(heading.blockId, 0);
      assert.equal(result.action, "paragraph-before-heading");
      assert.equal(result.focusBlockId, heading.blockId);
      assert.equal(result.focusTextId, heading.textId);
      assert.equal(result.focusUtf16Offset, 0);
      assert.deepEqual([...ds.getRootChildren()], [above.blockId, result.newBlockId, heading.blockId]);
      const kept = ds.getBlock(heading.blockId);
      assert.equal(kept?.typeId, "core.heading");
      assert.equal(readBlockIntField(kept!, "level"), 2);
      assert.equal(ds.getText(heading.textId!)?.visibleText, "Foxtrot heading");
      assert.equal(ds.getBlock(result.newBlockId!)?.typeId, "core.paragraph");
      assert.equal(ds.getText(result.newTextId!)?.visibleText, "");
    } finally {
      ds.dispose();
    }
  });

  test("Enter at the end of a heading and in an empty heading keep their previous behaviour", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const heading = await ds.createBlock({ kind: "heading", level: 1, text: "Title" });
      const atEnd = await ds.splitBlock(heading.blockId, 5);
      assert.equal(atEnd.action, "paragraph-after-heading");
      const empty = await ds.createBlock({ kind: "heading", level: 1 });
      const inEmpty = await ds.splitBlock(empty.blockId, 0);
      assert.equal(inEmpty.action, "paragraph-after-heading");
    } finally {
      ds.dispose();
    }
  });

  test("Backspace at offset 0 never merges a paragraph into a code block, equation, image caption or divider", async () => {
    const cases: ReadonlyArray<{
      readonly name: string;
      readonly spec: ArcaBlockCreateSpec;
      readonly expectedText: string | null;
    }> = [
      { name: "code block", spec: { kind: "code-block", code: "const a = 1;" }, expectedText: "const a = 1;" },
      { name: "equation", spec: { kind: "equation", tex: "x^2" }, expectedText: "x^2" },
      {
        name: "image caption",
        spec: { kind: "image", url: "https://example.com/a.png", caption: "cap" },
        expectedText: "cap",
      },
      { name: "divider", spec: { kind: "horizontal-rule" }, expectedText: null },
    ];
    for (const entry of cases) {
      const ds = new ArcaInMemoryBlockDataSource();
      try {
        const previous = await ds.createBlock(entry.spec);
        const paragraph = await ds.createBlock({ kind: "paragraph", text: "after" });
        const result = await ds.mergeWithPreviousBlock(paragraph.blockId);
        assert.equal(result.action, "previous-not-text", entry.name);
        assert.equal(result.targetBlockId, previous.blockId, entry.name);
        assert.ok(ds.getBlock(paragraph.blockId), `${entry.name}: the paragraph must still exist`);
        assert.equal(ds.getText(paragraph.textId!)?.visibleText, "after", entry.name);
        assert.deepEqual([...ds.getRootChildren()], [previous.blockId, paragraph.blockId], entry.name);
        if (entry.expectedText !== null) {
          assert.equal(ds.getText(previous.textId!)?.visibleText, entry.expectedText, entry.name);
        }
      } finally {
        ds.dispose();
      }
    }
  });

  test("Backspace at offset 0 still merges a paragraph into the previous paragraph", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const first = await ds.createBlock({ kind: "paragraph", text: "Alpha" });
      const second = await ds.createBlock({ kind: "paragraph", text: "Beta" });
      const result = await ds.mergeWithPreviousBlock(second.blockId);
      assert.equal(result.action, "merged");
      assert.equal(ds.getText(first.textId!)?.visibleText, "AlphaBeta");
      assert.deepEqual([...ds.getRootChildren()], [first.blockId]);
    } finally {
      ds.dispose();
    }
  });

  test("a numbered item after a non-numbered block starts a new list; the next numbered item continues it", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const one = await ds.createBlock({ kind: "paragraph", text: "one" });
      const two = await ds.createBlock({ kind: "paragraph", text: "two" });
      const between = await ds.createBlock({ kind: "paragraph", text: "between" });
      const again = await ds.createBlock({ kind: "paragraph", text: "again" });
      await ds.convertBlock(one.blockId, { kind: "numbered-list" });
      await ds.convertBlock(two.blockId, { kind: "numbered-list" });
      await ds.convertBlock(again.blockId, { kind: "numbered-list" });
      const idOne = readBlockStringField(ds.getBlock(one.blockId)!, "list_id");
      const idTwo = readBlockStringField(ds.getBlock(two.blockId)!, "list_id");
      const idAgain = readBlockStringField(ds.getBlock(again.blockId)!, "list_id");
      assert.ok(idOne !== null && idOne.length > 0);
      assert.equal(idTwo, idOne);
      assert.ok(idAgain !== null && idAgain.length > 0 && idAgain !== idOne);
      assert.equal(readBlockStringField(ds.getBlock(between.blockId)!, "list_id"), null);
      assert.equal(ds.getListOrdinal(one.blockId)?.ordinal, 1);
      assert.equal(ds.getListOrdinal(two.blockId)?.ordinal, 2);
      assert.equal(ds.getListOrdinal(again.blockId)?.ordinal, 1);
    } finally {
      ds.dispose();
    }
  });

  test("converting an already numbered block keeps its list identity", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const item = await ds.createBlock({ kind: "paragraph", text: "one" });
      await ds.convertBlock(item.blockId, { kind: "numbered-list" });
      const first = readBlockStringField(ds.getBlock(item.blockId)!, "list_id");
      await ds.convertBlock(item.blockId, { kind: "numbered-list" });
      assert.equal(readBlockStringField(ds.getBlock(item.blockId)!, "list_id"), first);
    } finally {
      ds.dispose();
    }
  });

  test("Enter continues the list identity and an empty item leaves the list and drops it", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const item = await ds.createBlock({ kind: "paragraph", text: "one" });
      await ds.convertBlock(item.blockId, { kind: "numbered-list" });
      const identity = readBlockStringField(ds.getBlock(item.blockId)!, "list_id");
      const split = await ds.splitBlock(item.blockId, 3);
      assert.equal(split.action, "split");
      assert.equal(readBlockStringField(ds.getBlock(split.newBlockId!)!, "list_id"), identity);
      assert.equal(ds.getListOrdinal(split.newBlockId!)?.ordinal, 2);
      const exit = await ds.splitBlock(split.newBlockId!, 0);
      assert.equal(exit.action, "exit-list");
      assert.equal(readBlockStringField(ds.getBlock(split.newBlockId!)!, "list_id"), null);
    } finally {
      ds.dispose();
    }
  });
});

function idHex(seed: number): string {
  return seed.toString(16).padStart(32, "0");
}

function fixtureBlock(
  id: string,
  typeId: string,
  options: {
    readonly target?: { readonly kind: "slot"; readonly parentIdHex: string; readonly slot: string };
    readonly fields?: ReadonlyArray<readonly [string, FieldView]>;
    readonly slots?: ReadonlyArray<readonly [string, readonly string[]]>;
  } = {},
): ArcaBlockNodeSnapshot {
  return {
    id,
    typeId,
    schemaVersion: 1,
    lifecycle: { state: "attached", target: options.target ?? { kind: "scopeRoot" }, index: 0 },
    fields: new Map(options.fields ?? []),
    slots: new Map(options.slots ?? []),
  };
}

describe("In-memory data source: G7 container exit", () => {
  test("Enter on the empty last paragraph of a callout adds a paragraph after the callout and removes the empty one", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const callout = await ds.createBlock({ kind: "callout", text: "Callout text" });
      const innerId = callout.childBlockIds![0]!;
      const first = await ds.splitBlock(innerId, "Callout text".length);
      assert.equal(first.action, "split");
      assert.equal(ds.getSlotChildren(callout.blockId, "content").length, 2);
      const exit = await ds.splitBlock(first.newBlockId!, 0);
      assert.equal(exit.action, "exit-container");
      assert.equal(exit.focusBlockId, exit.newBlockId);
      assert.deepEqual([...ds.getSlotChildren(callout.blockId, "content")], [innerId]);
      const roots = ds.getRootChildren();
      assert.equal(roots[roots.indexOf(callout.blockId) + 1], exit.newBlockId);
      assert.equal(ds.getBlock(exit.newBlockId!)?.typeId, "core.paragraph");
      assert.equal(ds.getText(exit.newTextId!)?.visibleText, "");
      assert.equal(ds.getText(callout.textId!)?.visibleText, "Callout text");
    } finally {
      ds.dispose();
    }
  });

  test("a blockquote whose only child is empty keeps that child and still gets a paragraph after it", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const quote = await ds.createBlock({ kind: "blockquote" });
      const innerId = quote.childBlockIds![0]!;
      const exit = await ds.splitBlock(innerId, 0);
      assert.equal(exit.action, "exit-container");
      assert.deepEqual([...ds.getSlotChildren(quote.blockId, "content")], [innerId]);
      const roots = ds.getRootChildren();
      assert.equal(roots[roots.indexOf(quote.blockId) + 1], exit.newBlockId);
    } finally {
      ds.dispose();
    }
  });

  test("a toggle exits from its content slot only, never from its summary", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const toggle = await ds.createBlock({ kind: "details", summaryText: "", contentText: "Body" });
      const [summaryId, contentId] = toggle.childBlockIds!;
      const inSummary = await ds.splitBlock(summaryId!, 0);
      assert.equal(inSummary.action, "split");
      const grown = await ds.splitBlock(contentId!, "Body".length);
      assert.equal(grown.action, "split");
      const exit = await ds.splitBlock(grown.newBlockId!, 0);
      assert.equal(exit.action, "exit-container");
      assert.deepEqual([...ds.getSlotChildren(toggle.blockId, "content")], [contentId]);
    } finally {
      ds.dispose();
    }
  });

  test("a custom container (a section) is never exited", async () => {
    const sectionId = idHex(901);
    const paragraphId = idHex(902);
    const textId = idHex(903);
    const ds = new ArcaInMemoryBlockDataSource({
      rootChildren: [sectionId],
      blocks: [
        fixtureBlock(sectionId, "com.irrumpe.section", { slots: [["content", [paragraphId]]] }),
        fixtureBlock(paragraphId, "core.paragraph", {
          target: { kind: "slot", parentIdHex: sectionId, slot: "content" },
          fields: [["text", { kind: "ownedText", textIdHex: textId }]],
        }),
      ],
      texts: [{ id: textId, visibleText: "", marks: [], inlines: [] }],
    });
    try {
      const result = await ds.splitBlock(paragraphId, 0);
      assert.equal(result.action, "split");
      assert.equal(ds.getSlotChildren(sectionId, "content").length, 2);
      assert.deepEqual([...ds.getRootChildren()], [sectionId]);
    } finally {
      ds.dispose();
    }
  });

  test("an empty list item inside a callout leaves the list first", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const callout = await ds.createBlock({ kind: "callout" });
      const innerId = callout.childBlockIds![0]!;
      await ds.convertBlock(innerId, { kind: "bulleted-list" });
      const result = await ds.splitBlock(innerId, 0);
      assert.equal(result.action, "exit-list");
      assert.deepEqual([...ds.getSlotChildren(callout.blockId, "content")], [innerId]);
    } finally {
      ds.dispose();
    }
  });

  test("an empty paragraph that is not the last child does not exit", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const callout = await ds.createBlock({ kind: "callout", text: "x" });
      const firstId = callout.childBlockIds![0]!;
      const empty = await ds.splitBlock(firstId, 1);
      await ds.createBlock({ kind: "paragraph" }, { afterBlockId: empty.newBlockId! });
      assert.equal(ds.getSlotChildren(callout.blockId, "content").length, 3);
      const result = await ds.splitBlock(empty.newBlockId!, 0);
      assert.equal(result.action, "split");
      assert.equal(ds.getSlotChildren(callout.blockId, "content").length, 4);
    } finally {
      ds.dispose();
    }
  });
});

describe("In-memory data source: G4 insertTextInline trailing text", () => {
  test("the trailing text lands right after the atom in the same call", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const paragraph = await ds.createBlock({ kind: "paragraph", text: "Hi @an" });
      await ds.insertTextInline(
        paragraph.textId!,
        3,
        "core.mention",
        mentionValue("user:ana", "Ana"),
        6,
        " ",
      );
      const snapshot = ds.getText(paragraph.textId!)!;
      assert.equal(snapshot.visibleText, "Hi ￼ ");
      assert.equal(snapshot.inlines.length, 1);
      assert.equal(snapshot.inlines[0]!.index, 3);
    } finally {
      ds.dispose();
    }
  });

  test("without trailing text the atom is the only change", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const paragraph = await ds.createBlock({ kind: "paragraph", text: "Hi @an" });
      await ds.insertTextInline(paragraph.textId!, 3, "core.mention", mentionValue("user:ana", "Ana"), 6);
      assert.equal(ds.getText(paragraph.textId!)?.visibleText, "Hi ￼");
    } finally {
      ds.dispose();
    }
  });
});

describe("In-memory data source: Item 15 atomic applyBlockShortcut & replaceTextTriggerWithBlock", () => {
  test("applyBlockShortcut strips prefix, shifts marks, converts block, and reverts in ONE undo step", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const para = await ds.createBlock({ kind: "paragraph", text: "## BoldTitle" });
      await ds.setTextMark(para.textId!, 3, 7, "core.bold", true);

      const converted = await ds.applyBlockShortcut(para.blockId, {
        prefixLengthUtf16: 3,
        spec: { kind: "heading", level: 2 },
      });
      assert.equal(ds.getBlock(converted.blockId)?.typeId, "core.heading");
      assert.equal(readBlockIntField(ds.getBlock(converted.blockId)!, "level"), 2);
      const headingText = ds.getText(converted.textId!)!;
      assert.equal(headingText.visibleText, "BoldTitle");
      assert.equal(headingText.marks.length, 1);
      assert.equal(headingText.marks[0]!.start, 0);
      assert.equal(headingText.marks[0]!.end, 4);

      // ONE undo restores original paragraph with prefix and original mark offset
      await ds.undo();
      assert.equal(ds.getBlock(para.blockId)?.typeId, "core.paragraph");
      assert.equal(ds.getText(para.textId!)?.visibleText, "## BoldTitle");
      assert.equal(ds.getText(para.textId!)?.marks[0]?.start, 3);
      assert.equal(ds.getText(para.textId!)?.marks[0]?.end, 7);
    } finally {
      ds.dispose();
    }
  });

  test("applyBlockShortcut handles in-place numbered-list and --- horizontal-rule + trailing paragraph in ONE undo step", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const listPara = await ds.createBlock({ kind: "paragraph", text: "1.Item" });
      const listRes = await ds.applyBlockShortcut(listPara.blockId, {
        prefixLengthUtf16: 2,
        spec: { kind: "numbered-list" },
      });
      assert.equal(listRes.blockId, listPara.blockId);
      assert.equal(readBlockStringField(ds.getBlock(listPara.blockId)!, "list_type"), "numbered");
      assert.ok(readBlockStringField(ds.getBlock(listPara.blockId)!, "list_id") !== null);
      assert.equal(ds.getText(listPara.textId!)?.visibleText, "Item");
      await ds.undo();
      assert.equal(readBlockStringField(ds.getBlock(listPara.blockId)!, "list_type"), null);
      assert.equal(ds.getText(listPara.textId!)?.visibleText, "1.Item");

      const hrPara = await ds.createBlock({ kind: "paragraph", text: "---" });
      const trailing = await ds.applyBlockShortcut(hrPara.blockId, {
        prefixLengthUtf16: 3,
        spec: { kind: "horizontal-rule" },
        createTrailingParagraph: true,
      });
      const roots = ds.getRootChildren();
      assert.equal(roots.length, 3);
      assert.equal(ds.getBlock(roots[1]!)?.typeId, "core.horizontal-rule");
      assert.equal(roots[2], trailing.blockId);
      assert.equal(ds.getBlock(trailing.blockId)?.typeId, "core.paragraph");
      assert.equal(ds.getText(trailing.textId!)?.visibleText, "");

      // ONE undo removes both HR and trailing paragraph and restores "---"
      await ds.undo();
      assert.deepEqual([...ds.getRootChildren()], [listPara.blockId, hrPara.blockId]);
      assert.equal(ds.getText(hrPara.textId!)?.visibleText, "---");
    } finally {
      ds.dispose();
    }
  });

  test("replaceTextTriggerWithBlock supports convert and createAfter in ONE undo step", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const p1 = await ds.createBlock({ kind: "paragraph", text: "/callout" });
      const conv = await ds.replaceTextTriggerWithBlock(
        p1.blockId,
        p1.textId!,
        { start: 0, end: 8 },
        { kind: "callout", icon: "!" },
        "convert",
      );
      assert.equal(ds.getBlock(conv.blockId)?.typeId, "core.callout");
      assert.equal(ds.getText(conv.textId!)?.visibleText, "");
      await ds.undo();
      assert.equal(ds.getBlock(p1.blockId)?.typeId, "core.paragraph");
      assert.equal(ds.getText(p1.textId!)?.visibleText, "/callout");

      const p2 = await ds.createBlock({ kind: "paragraph", text: "Intro /h2" });
      const created = await ds.replaceTextTriggerWithBlock(
        p2.blockId,
        p2.textId!,
        { start: 6, end: 9 },
        { kind: "heading", level: 2 },
        "createAfter",
      );
      assert.equal(ds.getText(p2.textId!)?.visibleText, "Intro ");
      assert.equal(ds.getBlock(created.blockId)?.typeId, "core.heading");
      assert.deepEqual([...ds.getRootChildren()], [p1.blockId, p2.blockId, created.blockId]);

      await ds.undo();
      assert.deepEqual([...ds.getRootChildren()], [p1.blockId, p2.blockId]);
      assert.equal(ds.getText(p2.textId!)?.visibleText, "Intro /h2");
    } finally {
      ds.dispose();
    }
  });
});
