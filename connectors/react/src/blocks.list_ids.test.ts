import assert from "node:assert/strict";
import test, { describe } from "node:test";

import { Cbor, type CborValue, type FieldView } from "@arca9/collab/client";

import {
  createArcaListId,
  resolveNumberedListIdForNewItem,
  type ArcaBlockNodeSnapshot,
} from "./blocks";

function listItem(
  id: string,
  fields: ReadonlyArray<readonly [string, CborValue]>,
): ArcaBlockNodeSnapshot {
  const map = new Map<string, FieldView>();
  for (const [name, value] of fields) {
    map.set(name, { kind: "value", isSet: true, value });
  }
  return {
    id,
    typeId: "core.paragraph",
    schemaVersion: 1,
    lifecycle: { state: "attached", target: { kind: "scopeRoot" }, index: 0 },
    fields: map,
    slots: new Map(),
  };
}

function minter(): { readonly create: () => string; readonly calls: () => number } {
  let count = 0;
  return {
    create: () => {
      count += 1;
      return `minted-${count}`;
    },
    calls: () => count,
  };
}

const NUMBERED: ReadonlyArray<readonly [string, CborValue]> = [
  ["list_type", Cbor.text("numbered")],
];

describe("G8 numbered list identity", () => {
  test("the first block of a slot starts a new list with a fresh identity", () => {
    const m = minter();
    const id = resolveNumberedListIdForNewItem({
      currentKind: null,
      indent: 0,
      explicitListId: undefined,
      previousSibling: null,
      createListId: m.create,
    });
    assert.equal(id, "minted-1");
    assert.equal(m.calls(), 1);
  });

  test("a plain paragraph or a bulleted item before the block starts a new list", () => {
    for (const fields of [
      [] as ReadonlyArray<readonly [string, CborValue]>,
      [["list_type", Cbor.text("bulleted")]] as ReadonlyArray<readonly [string, CborValue]>,
    ]) {
      const m = minter();
      const id = resolveNumberedListIdForNewItem({
        currentKind: null,
        indent: 0,
        explicitListId: undefined,
        previousSibling: listItem("a1", fields),
        createListId: m.create,
      });
      assert.equal(id, "minted-1");
    }
  });

  test("a deeper numbered item before the block continues its list identity", () => {
    const m = minter();
    const previous = listItem("a1", [...NUMBERED, ["indent", Cbor.int(1)], ["list_id", Cbor.text("L1")]]);
    const id = resolveNumberedListIdForNewItem({
      currentKind: null,
      indent: 0,
      explicitListId: undefined,
      previousSibling: previous,
      createListId: m.create,
    });
    assert.equal(id, "L1");
    assert.equal(m.calls(), 0);
  });

  test("a shallower numbered item before the block starts a new nested list", () => {
    const m = minter();
    const previous = listItem("a1", [...NUMBERED, ["list_id", Cbor.text("L1")]]);
    const id = resolveNumberedListIdForNewItem({
      currentKind: null,
      indent: 1,
      explicitListId: undefined,
      previousSibling: previous,
      createListId: m.create,
    });
    assert.equal(id, "minted-1");
  });

  test("a numbered item at the same indent before the block continues its list identity", () => {
    const m = minter();
    const previous = listItem("a1", [...NUMBERED, ["list_id", Cbor.text("L1")]]);
    const id = resolveNumberedListIdForNewItem({
      currentKind: null,
      indent: 0,
      explicitListId: undefined,
      previousSibling: previous,
      createListId: m.create,
    });
    assert.equal(id, "L1");
    assert.equal(m.calls(), 0);
  });

  test("continuing a list whose previous item has no identity writes nothing", () => {
    const m = minter();
    const id = resolveNumberedListIdForNewItem({
      currentKind: null,
      indent: 0,
      explicitListId: undefined,
      previousSibling: listItem("a1", NUMBERED),
      createListId: m.create,
    });
    assert.equal(id, undefined);
    assert.equal(m.calls(), 0);
  });

  test("an explicit list id wins and nothing is minted", () => {
    const m = minter();
    const id = resolveNumberedListIdForNewItem({
      currentKind: null,
      indent: 0,
      explicitListId: "X",
      previousSibling: null,
      createListId: m.create,
    });
    assert.equal(id, "X");
    assert.equal(m.calls(), 0);
  });

  test("an empty explicit list id is ignored", () => {
    const m = minter();
    const id = resolveNumberedListIdForNewItem({
      currentKind: null,
      indent: 0,
      explicitListId: "",
      previousSibling: null,
      createListId: m.create,
    });
    assert.equal(id, "minted-1");
  });

  test("a block that already is a numbered item keeps its identity", () => {
    const m = minter();
    const id = resolveNumberedListIdForNewItem({
      currentKind: "numbered",
      indent: 0,
      explicitListId: undefined,
      previousSibling: null,
      createListId: m.create,
    });
    assert.equal(id, undefined);
    assert.equal(m.calls(), 0);
  });

  test("createArcaListId returns 24 lowercase hex characters", () => {
    assert.match(createArcaListId(), /^[0-9a-f]{24}$/);
  });

  test("createArcaListId returns a different value on every call", () => {
    const seen = new Set<string>();
    for (let i = 0; i < 50; i += 1) {
      seen.add(createArcaListId());
    }
    assert.equal(seen.size, 50);
  });
});
