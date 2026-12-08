import assert from "node:assert/strict";
import test, { describe } from "node:test";

import { ArcaInMemoryBlockDataSource } from "./blocks";
import { classifyMergeWithPrevious } from "./blocks/guarded_data_source";

describe("G8 guard merge classification after a non-text block", () => {
  test("a code block above a paragraph classifies as noop, like the operation", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      await ds.createBlock({ kind: "code-block", code: "x" });
      const paragraph = await ds.createBlock({ kind: "paragraph", text: "after" });
      assert.equal(classifyMergeWithPrevious(ds, paragraph.blockId).action, "noop");
      assert.equal((await ds.mergeWithPreviousBlock(paragraph.blockId)).action, "previous-not-text");
    } finally {
      ds.dispose();
    }
  });

  test("a paragraph above a paragraph still classifies as merge", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const first = await ds.createBlock({ kind: "paragraph", text: "a" });
      const second = await ds.createBlock({ kind: "paragraph", text: "b" });
      const classification = classifyMergeWithPrevious(ds, second.blockId);
      assert.equal(classification.action, "merge");
      assert.equal(classification.action === "merge" ? classification.previousBlockId : null, first.blockId);
    } finally {
      ds.dispose();
    }
  });
});
