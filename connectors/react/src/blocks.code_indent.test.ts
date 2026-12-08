import assert from "node:assert/strict";
import test, { describe } from "node:test";

import { ARCA_CODE_INDENT_UNIT, computeCodeIndentEdit, type ArcaCodeIndentEdit } from "./blocks";

function applyEdit(text: string, edit: ArcaCodeIndentEdit): string {
  return (
    text.slice(0, edit.startUtf16) +
    edit.insertedText +
    text.slice(edit.startUtf16 + edit.deleteLenUtf16)
  );
}

describe("G8 code block Tab and Shift+Tab", () => {
  test("the indent unit is two spaces", () => {
    assert.equal(ARCA_CODE_INDENT_UNIT, "  ");
  });

  test("Tab with a caret inserts one unit at the caret", () => {
    const edit = computeCodeIndentEdit("ab", 1, 1, false);
    assert.ok(edit);
    assert.deepEqual(edit, {
      startUtf16: 1,
      deleteLenUtf16: 0,
      insertedText: "  ",
      selectionStartUtf16: 3,
      selectionEndUtf16: 3,
    });
    assert.equal(applyEdit("ab", edit), "a  b");
  });

  test("Tab in an empty text inserts one unit", () => {
    const edit = computeCodeIndentEdit("", 0, 0, false);
    assert.ok(edit);
    assert.equal(applyEdit("", edit), "  ");
    assert.equal(edit.selectionStartUtf16, 2);
  });

  test("Shift+Tab on a line with four leading spaces removes two and moves the caret left by two", () => {
    const text = "    foo\nbar";
    const edit = computeCodeIndentEdit(text, 6, 6, true);
    assert.ok(edit);
    assert.deepEqual(edit, {
      startUtf16: 0,
      deleteLenUtf16: 2,
      insertedText: "",
      selectionStartUtf16: 4,
      selectionEndUtf16: 4,
    });
    assert.equal(applyEdit(text, edit), "  foo\nbar");
  });

  test("Shift+Tab removes only the spaces that exist", () => {
    const edit = computeCodeIndentEdit(" x", 2, 2, true);
    assert.ok(edit);
    assert.equal(applyEdit(" x", edit), "x");
    assert.equal(edit.selectionStartUtf16, 1);
  });

  test("Shift+Tab never inserts: no leading spaces gives null, a tab character is not a space", () => {
    assert.equal(computeCodeIndentEdit("bar", 1, 1, true), null);
    assert.equal(computeCodeIndentEdit("\tfoo", 2, 2, true), null);
    assert.equal(computeCodeIndentEdit("", 0, 0, true), null);
  });

  test("Shift+Tab with the caret inside the leading spaces clamps the caret to the line start", () => {
    const edit = computeCodeIndentEdit("    foo", 1, 1, true);
    assert.ok(edit);
    assert.equal(applyEdit("    foo", edit), "  foo");
    assert.equal(edit.selectionStartUtf16, 0);
    assert.equal(edit.selectionEndUtf16, 0);
  });

  test("Shift+Tab with the caret at the line start keeps it there", () => {
    const edit = computeCodeIndentEdit("  a", 0, 0, true);
    assert.ok(edit);
    assert.equal(applyEdit("  a", edit), "a");
    assert.equal(edit.selectionStartUtf16, 0);
  });

  test("Tab on a multi-line selection indents every touched line in one replacement", () => {
    const text = "ab\ncd\nef";
    const edit = computeCodeIndentEdit(text, 1, 4, false);
    assert.ok(edit);
    assert.deepEqual(edit, {
      startUtf16: 0,
      deleteLenUtf16: 5,
      insertedText: "  ab\n  cd",
      selectionStartUtf16: 3,
      selectionEndUtf16: 8,
    });
    assert.equal(applyEdit(text, edit), "  ab\n  cd\nef");
  });

  test("a selection that ends right after a line break does not touch the next line", () => {
    const text = "ab\ncd";
    const edit = computeCodeIndentEdit(text, 0, 3, false);
    assert.ok(edit);
    assert.equal(applyEdit(text, edit), "  ab\ncd");
    assert.equal(edit.selectionStartUtf16, 0);
    assert.equal(edit.selectionEndUtf16, 5);
  });

  test("Shift+Tab on a multi-line selection outdents each line by its own amount", () => {
    const text = "    a\n b\nc";
    const edit = computeCodeIndentEdit(text, 2, 8, true);
    assert.ok(edit);
    assert.deepEqual(edit, {
      startUtf16: 0,
      deleteLenUtf16: 8,
      insertedText: "  a\nb",
      selectionStartUtf16: 0,
      selectionEndUtf16: 5,
    });
    assert.equal(applyEdit(text, edit), "  a\nb\nc");
  });

  test("Tab on a non-collapsed single-line selection indents the line and never replaces the selection", () => {
    const text = "foo bar";
    const edit = computeCodeIndentEdit(text, 4, 7, false);
    assert.ok(edit);
    assert.deepEqual(edit, {
      startUtf16: 0,
      deleteLenUtf16: 0,
      insertedText: "  ",
      selectionStartUtf16: 6,
      selectionEndUtf16: 9,
    });
    assert.equal(applyEdit(text, edit), "  foo bar");
  });

  test("Tab skips empty lines inside a multi-line selection", () => {
    const text = "a\n\nb";
    const edit = computeCodeIndentEdit(text, 0, 4, false);
    assert.ok(edit);
    assert.equal(applyEdit(text, edit), "  a\n\n  b");
    assert.equal(edit.selectionEndUtf16, 8);
  });

  test("a reversed selection gives the same edit as the ordered one", () => {
    assert.deepEqual(
      computeCodeIndentEdit("ab\ncd", 4, 1, false),
      computeCodeIndentEdit("ab\ncd", 1, 4, false),
    );
  });

  test("Shift+Tab on lines that all lack leading spaces returns null", () => {
    assert.equal(computeCodeIndentEdit("a\nb\nc", 0, 5, true), null);
  });
});
