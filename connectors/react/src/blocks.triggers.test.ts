import assert from "node:assert/strict";
import test, { describe } from "node:test";

import {
  detectInlineTrigger,
  isArcaMarkdownShortcutEnabled,
  type ArcaMarkdownShortcutKind,
} from "./blocks";

describe("G4 detectInlineTrigger boundary characters", () => {
  test("the default rule accepts only the start of the text and whitespace before the trigger", () => {
    assert.equal(detectInlineTrigger("(@an", 4, "@"), null);
    assert.equal(detectInlineTrigger(",@an", 4, "@"), null);
    assert.deepEqual(detectInlineTrigger("@an", 3, "@"), {
      query: "an",
      triggerStartUtf16: 0,
      triggerEndUtf16: 3,
    });
    assert.deepEqual(detectInlineTrigger("hi @an", 6, "@"), {
      query: "an",
      triggerStartUtf16: 3,
      triggerEndUtf16: 6,
    });
  });

  test("configured boundary characters open the trigger", () => {
    assert.deepEqual(detectInlineTrigger("Ping (@an", 9, "@", { boundaryChars: "(," }), {
      query: "an",
      triggerStartUtf16: 6,
      triggerEndUtf16: 9,
    });
    assert.deepEqual(detectInlineTrigger("Cc a,@an", 8, "@", { boundaryChars: "(," }), {
      query: "an",
      triggerStartUtf16: 5,
      triggerEndUtf16: 8,
    });
  });

  test("characters that are not configured stay refused", () => {
    assert.equal(detectInlineTrigger("a;@x", 4, "@", { boundaryChars: "(," }), null);
    assert.equal(detectInlineTrigger("word@x", 6, "@", { boundaryChars: "(," }), null);
  });

  test("an empty boundaryChars behaves like no option", () => {
    assert.equal(detectInlineTrigger("(@an", 4, "@", { boundaryChars: "" }), null);
    assert.equal(detectInlineTrigger("(@an", 4, "@", {}), null);
  });

  test("whitespace inside the query still ends the token", () => {
    assert.equal(detectInlineTrigger("(@a b", 5, "@", { boundaryChars: "(" }), null);
  });

  test("the option is generic: it applies to the slash trigger only when passed", () => {
    assert.equal(detectInlineTrigger("(/x", 3, "/"), null);
    assert.deepEqual(detectInlineTrigger("(/x", 3, "/", { boundaryChars: "(" }), {
      query: "x",
      triggerStartUtf16: 1,
      triggerEndUtf16: 3,
    });
  });
});

describe("Item 15 isArcaMarkdownShortcutEnabled option resolution", () => {
  const ALL_KINDS: readonly ArcaMarkdownShortcutKind[] = [
    "heading",
    "bulleted-list",
    "numbered-list",
    "task-list",
    "blockquote",
    "horizontal-rule",
  ];

  test("enables all markdown shortcut kinds by default when shortcuts or markdown is omitted", () => {
    for (const kind of ALL_KINDS) {
      assert.equal(isArcaMarkdownShortcutEnabled(undefined, kind), true);
      assert.equal(isArcaMarkdownShortcutEnabled({}, kind), true);
      assert.equal(isArcaMarkdownShortcutEnabled({ markdown: true }, kind), true);
    }
  });

  test("markdown: false disables all markdown kinds including horizontal-rule unless horizontalRule overrides", () => {
    for (const kind of ALL_KINDS) {
      assert.equal(isArcaMarkdownShortcutEnabled({ markdown: false }, kind), false);
    }
    assert.equal(
      isArcaMarkdownShortcutEnabled({ markdown: false, horizontalRule: true }, "horizontal-rule"),
      true,
    );
    assert.equal(
      isArcaMarkdownShortcutEnabled({ markdown: false, horizontalRule: true }, "heading"),
      false,
    );
  });

  test("markdown allowlist enables only listed kinds and horizontalRule overrides independently", () => {
    const allow = { markdown: ["heading", "bulleted-list"] as const };
    assert.equal(isArcaMarkdownShortcutEnabled(allow, "heading"), true);
    assert.equal(isArcaMarkdownShortcutEnabled(allow, "bulleted-list"), true);
    assert.equal(isArcaMarkdownShortcutEnabled(allow, "numbered-list"), false);
    assert.equal(isArcaMarkdownShortcutEnabled(allow, "task-list"), false);
    assert.equal(isArcaMarkdownShortcutEnabled(allow, "blockquote"), false);
    assert.equal(isArcaMarkdownShortcutEnabled(allow, "horizontal-rule"), false);

    assert.equal(
      isArcaMarkdownShortcutEnabled({ horizontalRule: false }, "horizontal-rule"),
      false,
    );
    assert.equal(isArcaMarkdownShortcutEnabled({ horizontalRule: false }, "heading"), true);
    assert.equal(
      isArcaMarkdownShortcutEnabled(
        { markdown: ["horizontal-rule"], horizontalRule: false },
        "horizontal-rule",
      ),
      false,
    );
  });
});
