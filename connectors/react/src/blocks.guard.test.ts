import assert from "node:assert/strict";
import test, { describe } from "node:test";

import {
  Cbor,
  dateValue,
  mentionValue,
  type CborValue,
  type FieldView,
  type PlacementTarget,
} from "@arca9/collab/client";

import {
  ArcaBlockCommandRefusedError,
  ArcaInMemoryBlockDataSource,
  ArcaUndoCheckpointInvalidError,
  cborToClipboardJson,
  clipboardBlocksFromPlainText,
  createArcaEmbeddedBlockDataSource,
  createArcaGuardedBlockDataSource,
  createArcaThinBlockDataSource,
  isArcaBlockCommandRefusedError,
  readBlockMapField,
  readBlockPrimaryOwnedTextId,
  readBlockStringField,
  reportArcaCommandError,
  type ArcaBlockActions,
  type ArcaBlockCommandIntent,
  type ArcaBlockCommandPolicy,
  type ArcaBlockDataSource,
  type ArcaBlockNodeSnapshot,
  type ArcaClipboardBlock,
  type ArcaEmbeddedPatchEventLike,
  type ArcaEmbeddedStoreLike,
  type ArcaTextNodeSnapshot,
  type ArcaThinPatchEventLike,
  type ArcaThinSnapshotLike,
  type ArcaThinStoreLike,
  type ResolvedArcaPlacement,
} from "./blocks";
import {
  buildArcaDuplicateAttachments,
  buildArcaDuplicatePostSteps,
  planBlockDuplicate,
  remapDuplicateMapKey,
  remapDuplicateSlotName,
  type ArcaDuplicateCreated,
} from "./blocks/duplicate_plan";
import { classifyMergeWithPrevious } from "./blocks/guarded_data_source";
import {
  ARCA_UNDO_CHECKPOINT_MAX_STEPS,
  createArcaUndoCheckpointToken,
  runArcaUndoUntilEmpty,
  validateArcaUndoCheckpoint,
} from "./blocks/undo_checkpoint";

function idHex(seed: number): string {
  return seed.toString(16).padStart(32, "0");
}

function valField(value: CborValue): FieldView {
  return { kind: "value", isSet: true, value };
}

function ownedTextField(textIdHex: string): FieldView {
  return { kind: "ownedText", textIdHex };
}

function mapField(entries: ReadonlyArray<readonly [string, CborValue]>): FieldView {
  return { kind: "map", entries: new Map(entries) };
}

function slotTarget(parentIdHex: string, slot: string): PlacementTarget {
  return { kind: "slot", parentIdHex, slot };
}

function attachedAt(target: PlacementTarget, index: number): ArcaBlockNodeSnapshot["lifecycle"] {
  return { state: "attached", target, index };
}

function makeBlock(
  id: string,
  typeId: string,
  options?: {
    lifecycle?: ArcaBlockNodeSnapshot["lifecycle"];
    fields?: ReadonlyArray<readonly [string, FieldView]>;
    slots?: ReadonlyArray<readonly [string, readonly string[]]>;
  },
): ArcaBlockNodeSnapshot {
  return {
    id,
    typeId,
    schemaVersion: 1,
    lifecycle: options?.lifecycle ?? attachedAt({ kind: "scopeRoot" }, 0),
    fields: new Map(options?.fields ?? []),
    slots: new Map(options?.slots ?? []),
  };
}

function makeText(
  id: string,
  visibleText: string,
  extra?: {
    marks?: ArcaTextNodeSnapshot["marks"];
    inlines?: ArcaTextNodeSnapshot["inlines"];
  },
): ArcaTextNodeSnapshot {
  return { id, visibleText, marks: extra?.marks ?? [], inlines: extra?.inlines ?? [] };
}

function lookups(
  blocks: readonly ArcaBlockNodeSnapshot[],
  texts: readonly ArcaTextNodeSnapshot[],
): {
  getBlock: (id: string) => ArcaBlockNodeSnapshot | null;
  getText: (id: string) => ArcaTextNodeSnapshot | null;
} {
  const blockMap = new Map(blocks.map((block) => [block.id, block] as const));
  const textMap = new Map(texts.map((text) => [text.id, text] as const));
  return {
    getBlock: (id) => blockMap.get(id) ?? null,
    getText: (id) => textMap.get(id) ?? null,
  };
}

const SECTION = idHex(1);
const P1 = idHex(11);
const P2 = idHex(12);
const P3 = idHex(13);
const T1 = idHex(21);
const T2 = idHex(22);
const T3 = idHex(23);

function makeDocument(): ArcaInMemoryBlockDataSource {
  const content = slotTarget(SECTION, "content");
  return new ArcaInMemoryBlockDataSource({
    rootChildren: [SECTION],
    blocks: [
      makeBlock(SECTION, "com.test.section", {
        fields: [["section_key", valField(Cbor.text("alpha"))]],
        slots: [["content", [P1, P2, P3]]],
      }),
      makeBlock(P1, "core.paragraph", {
        lifecycle: attachedAt(content, 0),
        fields: [["text", ownedTextField(T1)]],
      }),
      makeBlock(P2, "core.paragraph", {
        lifecycle: attachedAt(content, 1),
        fields: [["text", ownedTextField(T2)]],
      }),
      makeBlock(P3, "core.paragraph", {
        lifecycle: attachedAt(content, 2),
        fields: [["text", ownedTextField(T3)]],
      }),
    ],
    texts: [makeText(T1, "Alpha"), makeText(T2, "Bravo"), makeText(T3, "Charlie")],
  });
}

const TABLE = idHex(100);
const COL_A = idHex(101);
const COL_B = idHex(102);
const ROW = idHex(103);
const CELL_A = idHex(104);
const CELL_B = idHex(105);
const TXT_A = idHex(114);
const TXT_B = idHex(115);

function tableFixture(): {
  blocks: ArcaBlockNodeSnapshot[];
  texts: ArcaTextNodeSnapshot[];
} {
  return {
    blocks: [
      makeBlock(TABLE, "core.table", {
        slots: [
          ["columns", [COL_A, COL_B]],
          ["rows", [ROW]],
        ],
      }),
      makeBlock(COL_A, "core.table-column", {
        lifecycle: attachedAt(slotTarget(TABLE, "columns"), 0),
      }),
      makeBlock(COL_B, "core.table-column", {
        lifecycle: attachedAt(slotTarget(TABLE, "columns"), 1),
      }),
      makeBlock(ROW, "core.table-row", {
        lifecycle: attachedAt(slotTarget(TABLE, "rows"), 0),
        fields: [
          [
            "cell_attributes",
            mapField([[COL_A, Cbor.map([[Cbor.text("header"), Cbor.bool(true)]])]]),
          ],
        ],
        slots: [
          [`cell:${COL_A}`, [CELL_A]],
          [`cell:${COL_B}`, [CELL_B]],
        ],
      }),
      makeBlock(CELL_A, "core.paragraph", {
        lifecycle: attachedAt(slotTarget(ROW, `cell:${COL_A}`), 0),
        fields: [["text", ownedTextField(TXT_A)]],
      }),
      makeBlock(CELL_B, "core.paragraph", {
        lifecycle: attachedAt(slotTarget(ROW, `cell:${COL_B}`), 0),
        fields: [["text", ownedTextField(TXT_B)]],
      }),
    ],
    texts: [makeText(TXT_A, "A1"), makeText(TXT_B, "B1")],
  };
}

function policyRecorder(decide: (intent: ArcaBlockCommandIntent) => boolean = () => true) {
  const seen: ArcaBlockCommandIntent[] = [];
  const readOnly = new Set<string>();
  const listeners = new Set<(blockIds?: readonly string[]) => void>();
  const policy: ArcaBlockCommandPolicy = {
    canExecute: (intent) => {
      seen.push(intent);
      return decide(intent);
    },
    isBlockReadOnly: (blockId) => readOnly.has(blockId),
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
  const notify = (blockIds?: readonly string[]): void => {
    for (const listener of Array.from(listeners)) {
      listener(blockIds);
    }
  };
  return { policy, seen, readOnly, notify };
}

const isRefusal = (error: unknown): boolean => isArcaBlockCommandRefusedError(error);

function codeOf(error: unknown): string | undefined {
  return (error as { code?: string }).code;
}

describe("G6 undo checkpoint primitives", () => {
  test("tokens are frozen plain data and validate against their owner", () => {
    const token = createArcaUndoCheckpointToken(7, 2, 5);
    assert.equal(Object.isFrozen(token), true);
    assert.deepEqual(
      { ...token },
      { kind: "arca-undo-checkpoint", sourceId: 7, epoch: 2, serial: 5 },
    );
    validateArcaUndoCheckpoint(token, { sourceId: 7, epoch: 2, disposed: false });
    const reasonOf = (owner: { sourceId: number; epoch: number; disposed: boolean }): string => {
      try {
        validateArcaUndoCheckpoint(token, owner);
        return "ok";
      } catch (error) {
        assert.ok(error instanceof ArcaUndoCheckpointInvalidError);
        assert.equal(error.code, "UndoCheckpointInvalid");
        return error.reason;
      }
    };
    assert.equal(reasonOf({ sourceId: 8, epoch: 2, disposed: false }), "foreign-source");
    assert.equal(reasonOf({ sourceId: 7, epoch: 3, disposed: false }), "stale-epoch");
    assert.equal(reasonOf({ sourceId: 7, epoch: 2, disposed: true }), "disposed");
  });

  test("runArcaUndoUntilEmpty undoes until canUndo is false and counts the steps", async () => {
    let depth = 3;
    const steps = await runArcaUndoUntilEmpty(
      () => depth > 0,
      async () => {
        depth -= 1;
        return true;
      },
    );
    assert.equal(steps, 3);
    assert.equal(depth, 0);
  });

  test("runArcaUndoUntilEmpty stops when a step performs nothing even if canUndo stays true", async () => {
    let calls = 0;
    const steps = await runArcaUndoUntilEmpty(
      () => true,
      async () => {
        calls += 1;
        return calls < 3;
      },
    );
    assert.equal(steps, 2);
    assert.equal(calls, 3);
  });

  test("runArcaUndoUntilEmpty throws step-limit when the stack never empties", async () => {
    await assert.rejects(
      () =>
        runArcaUndoUntilEmpty(
          () => true,
          async () => true,
          5,
        ),
      (error: unknown) => {
        assert.ok(error instanceof ArcaUndoCheckpointInvalidError);
        assert.equal(error.reason, "step-limit");
        return true;
      },
    );
    assert.ok(ARCA_UNDO_CHECKPOINT_MAX_STEPS >= 1000);
  });
});

describe("G6 embedded and thin checkpoints over fake stores", () => {
  test("embedded: the checkpoint needs an empty undo stack, undoes back to it, and a resync invalidates it", async () => {
    let depth = 0;
    const patchListeners = new Set<(event: ArcaEmbeddedPatchEventLike) => void>();
    const store: ArcaEmbeddedStoreLike = {
      subscribe: () => () => {},
      subscribePatches: (listener) => {
        patchListeners.add(listener);
        return () => {
          patchListeners.delete(listener);
        };
      },
      rootChildren: () => [],
      readComponent: () => {
        throw new Error("unsupported in this fake");
      },
      readChildren: () => [],
      readText: () => {
        throw new Error("unsupported in this fake");
      },
      readCommentIds: () => [],
      readComment: () => {
        throw new Error("unsupported in this fake");
      },
      transactHostCommand: () => ({}),
      replaceUtf16Range: () => ({}),
      canUndo: () => depth > 0,
      canRedo: () => false,
      undoSession: () => {
        if (depth === 0) {
          return null;
        }
        depth -= 1;
        return {};
      },
      redoSession: () => null,
      closeUndoGroup: () => {},
    };
    const ds = createArcaEmbeddedBlockDataSource(store);
    const checkpoint = ds.createUndoCheckpoint();
    depth = 3;
    assert.equal(await ds.undoToCheckpoint(checkpoint), 3);
    assert.equal(depth, 0);
    assert.equal(await ds.undoToCheckpoint(checkpoint), 0);
    depth = 1;
    assert.throws(
      () => ds.createUndoCheckpoint(),
      (error: unknown) =>
        error instanceof ArcaUndoCheckpointInvalidError && error.reason === "floor-not-empty",
    );
    for (const listener of Array.from(patchListeners)) {
      listener({ revision: 1, source: "resync", patches: [] });
    }
    await assert.rejects(
      () => ds.undoToCheckpoint(checkpoint),
      (error: unknown) =>
        error instanceof ArcaUndoCheckpointInvalidError && error.reason === "stale-epoch",
    );
    ds.dispose();
  });

  test("thin: the checkpoint needs a connected session with an empty undo stack and dies with the connection", async () => {
    const state = { status: "connected", canUndo: false, reconnectCount: 0, depth: 0 };
    const stateListeners = new Set<() => void>();
    const store: ArcaThinStoreLike = {
      subscribe: (listener) => {
        stateListeners.add(listener);
        return () => {
          stateListeners.delete(listener);
        };
      },
      subscribePatches: (_listener: (event: ArcaThinPatchEventLike) => void) => () => {},
      getSnapshot: (): ArcaThinSnapshotLike => ({
        status: state.status,
        canUndo: state.canUndo,
        canRedo: false,
        reconnectCount: state.reconnectCount,
      }),
      rootChildren: async () => [],
      readComponent: async () => {
        throw new Error("unsupported in this fake");
      },
      readChildren: async () => [],
      readText: async () => {
        throw new Error("unsupported in this fake");
      },
      readCommentIds: async () => [],
      readComment: async () => {
        throw new Error("unsupported in this fake");
      },
      executeStep: async () => ({}),
      undo: async () => {
        if (state.depth === 0) {
          return { changeIdHex: null };
        }
        state.depth -= 1;
        state.canUndo = state.depth > 0;
        return { changeIdHex: "aa" };
      },
      redo: async () => ({ changeIdHex: null }),
      closeUndoGroup: async () => ({ changeIdHex: null }),
    };
    const emit = (): void => {
      for (const listener of Array.from(stateListeners)) {
        listener();
      }
    };
    const ds = createArcaThinBlockDataSource(store, { autoHydrateOnConnect: false });
    const checkpoint = ds.createUndoCheckpoint();
    state.depth = 2;
    state.canUndo = true;
    assert.equal(await ds.undoToCheckpoint(checkpoint), 2);
    assert.equal(state.depth, 0);
    state.status = "disconnected";
    emit();
    assert.throws(
      () => ds.createUndoCheckpoint(),
      (error: unknown) =>
        error instanceof ArcaUndoCheckpointInvalidError && error.reason === "not-connected",
    );
    state.status = "connected";
    state.reconnectCount = 1;
    emit();
    await assert.rejects(
      () => ds.undoToCheckpoint(checkpoint),
      (error: unknown) =>
        error instanceof ArcaUndoCheckpointInvalidError && error.reason === "stale-epoch",
    );
    ds.dispose();
  });
});

describe("G2 command guard", () => {
  test("reads, subscriptions and flags delegate to the inner source untouched", async () => {
    const inner = makeDocument();
    const { policy, seen } = policyRecorder();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    assert.equal(guarded.getBlock(P1), inner.getBlock(P1));
    assert.equal(guarded.getRootChildren(), inner.getRootChildren());
    assert.equal(
      guarded.getSlotChildren(SECTION, "content"),
      inner.getSlotChildren(SECTION, "content"),
    );
    assert.equal(guarded.getText(T1), inner.getText(T1));
    assert.equal(guarded.canEditInline, inner.canEditInline);
    assert.equal(guarded.canUndo(), false);
    let notified = 0;
    const unsubscribe = guarded.subscribeText(T1, () => {
      notified += 1;
    });
    await inner.replaceTextUtf16Range(T1, 5, 0, "!");
    assert.equal(notified, 1);
    unsubscribe();
    assert.equal(seen.length, 0);
  });

  test("a refusal rejects with ArcaBlockCommandRefusedError and nothing reaches the inner source", async () => {
    const inner = makeDocument();
    const { policy } = policyRecorder((intent) => intent.kind !== "delete");
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await assert.rejects(
      () => guarded.deleteBlock(P2),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.code, "CommandRefused");
        assert.equal(error.intent.kind, "delete");
        assert.equal(error.intent.blockId, P2);
        return true;
      },
    );
    assert.notEqual(inner.getBlock(P2), null);
  });

  test("an allowed command executes", async () => {
    const inner = makeDocument();
    const { policy } = policyRecorder();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    const result = await guarded.deleteBlock(P2);
    assert.equal(result.deleted, true);
    assert.equal(inner.getBlock(P2), null);
  });

  test("a read-only block refuses edits without consulting canExecute; the next block stays editable", async () => {
    const inner = makeDocument();
    const { policy, seen, readOnly } = policyRecorder();
    readOnly.add(P1);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await assert.rejects(() => guarded.replaceTextUtf16Range(T1, 0, 0, "x"), isRefusal);
    assert.equal(seen.length, 0);
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");
    await guarded.replaceTextUtf16Range(T2, 5, 0, "!");
    assert.equal(inner.getText(T2)?.visibleText, "Bravo!");
    assert.deepEqual(seen, [{ kind: "editText", blockId: P2, field: "text" }]);
  });

  test("every mutating method asks the policy with the documented intent and nothing is written when refused", async () => {
    const inner = makeDocument();
    const { policy, seen } = policyRecorder(() => false);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    const content = slotTarget(SECTION, "content");
    const editP2: ArcaBlockCommandIntent = { kind: "editText", blockId: P2, field: "text" };
    const before = inner.getSlotChildren(SECTION, "content");
    const cases: ReadonlyArray<
      readonly [string, () => Promise<unknown>, ArcaBlockCommandIntent]
    > = [
      [
        "setBlockField",
        () => guarded.setBlockField(P1, "indent", null, Cbor.int(1)),
        { kind: "setField", blockId: P1, field: "indent" },
      ],
      ["replaceTextUtf16Range", () => guarded.replaceTextUtf16Range(T2, 0, 0, "x"), editP2],
      [
        "replaceTextUtf16RangeWithMarks",
        () => guarded.replaceTextUtf16RangeWithMarks(T2, 0, 0, "x", []),
        editP2,
      ],
      [
        "setTextMark",
        () => guarded.setTextMark(T2, 0, 1, "core.bold", true),
        { ...editP2, markKey: "core.bold", markKeys: ["core.bold"], markAction: "set" },
      ],
      [
        "clearTextMark",
        () => guarded.clearTextMark(T2, 0, 1, "core.bold"),
        { ...editP2, markKey: "core.bold", markKeys: ["core.bold"], markAction: "clear" },
      ],
      [
        "toggleTextMark",
        () => guarded.toggleTextMark(T2, 0, 1, "core.bold"),
        { ...editP2, markKey: "core.bold", markKeys: ["core.bold"], markAction: "toggle" },
      ],
      [
        "insertTextInline",
        () => guarded.insertTextInline(T2, 0, "core.mention", Cbor.text("x")),
        { ...editP2, inlineKind: "core.mention", inlineKinds: ["core.mention"] },
      ],
      [
        "createBlock",
        () => guarded.createBlock({ kind: "paragraph", text: "n" }, { afterBlockId: P1 }),
        {
          kind: "create",
          blockId: null,
          spec: { kind: "paragraph", text: "n" },
          typeId: "core.paragraph",
          target: content,
          targetBlockId: P1,
        },
      ],
      ["splitBlock", () => guarded.splitBlock(P2, 2), { kind: "split", blockId: P2 }],
      [
        "convertBlock",
        () => guarded.convertBlock(P2, { kind: "heading", level: 2 }),
        {
          kind: "convert",
          blockId: P2,
          spec: { kind: "heading", level: 2 },
          typeId: "core.heading",
        },
      ],
      [
        "moveBlock",
        () => guarded.moveBlock(P3, { kind: "scopeRoot" }, { kind: "start" }, { kind: "end" }),
        { kind: "move", blockId: P3, target: { kind: "scopeRoot" } },
      ],
      [
        "moveBlockByDelta",
        () => guarded.moveBlockByDelta(P2, 1),
        { kind: "move", blockId: P2, target: content },
      ],
      ["deleteBlock", () => guarded.deleteBlock(P2), { kind: "delete", blockId: P2 }],
      ["indentBlock", () => guarded.indentBlock(P2, 1), { kind: "indent", blockId: P2 }],
      [
        "duplicateBlock",
        () => (guarded.duplicateBlock ? guarded.duplicateBlock(P2) : Promise.resolve(null)),
        { kind: "duplicate", blockId: P2, typeId: "core.paragraph", target: content },
      ],
      [
        "addTableRow",
        () => guarded.addTableRow(P1),
        { kind: "setField", blockId: P1, field: "rows" },
      ],
      [
        "deleteTableRow",
        () => guarded.deleteTableRow(P1, P2),
        { kind: "setField", blockId: P1, field: "rows", targetBlockId: P2 },
      ],
      [
        "addTableColumn",
        () => guarded.addTableColumn(P1),
        { kind: "setField", blockId: P1, field: "columns" },
      ],
      [
        "deleteTableColumn",
        () => guarded.deleteTableColumn(P1, P2),
        { kind: "setField", blockId: P1, field: "columns", targetBlockId: P2 },
      ],
      [
        "toggleTableHeaderRow",
        () => guarded.toggleTableHeaderRow(P1, P2),
        { kind: "setField", blockId: P1, field: "cell_attributes", targetBlockId: P2 },
      ],
      [
        "addColumn",
        () => guarded.addColumn(P1),
        { kind: "setField", blockId: P1, field: "columns" },
      ],
      [
        "deleteColumn",
        () => guarded.deleteColumn(P1, P2),
        { kind: "setField", blockId: P1, field: "columns", targetBlockId: P2 },
      ],
    ];
    assert.equal(cases.length, 22);
    for (const [label, call, expected] of cases) {
      seen.length = 0;
      await assert.rejects(call, isRefusal, `${label} must be refused`);
      assert.deepEqual(seen, [expected], label);
    }
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), before);
    assert.equal(inner.getText(T2)?.visibleText, "Bravo");
  });

  test("undo, redo and closeUndoGroup are not guarded", async () => {
    const inner = makeDocument();
    const { policy, seen } = policyRecorder(() => false);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await guarded.closeUndoGroup();
    await guarded.undo();
    await guarded.redo();
    assert.equal(seen.length, 0);
  });

  test("mergeWithPreviousBlock asks merge for the block and editText for the previous sibling", async () => {
    const inner = makeDocument();
    const { policy, seen } = policyRecorder((intent) => intent.kind !== "editText");
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await assert.rejects(
      () => guarded.mergeWithPreviousBlock(P2),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "editText");
        assert.equal(error.intent.blockId, P1);
        return true;
      },
    );
    assert.deepEqual(seen, [
      { kind: "merge", blockId: P2, targetBlockId: P1 },
      { kind: "editText", blockId: P1 },
    ]);
    assert.notEqual(inner.getBlock(P2), null);
  });

  test("a read-only previous sibling refuses the merge without consulting canExecute for it", async () => {
    const inner = makeDocument();
    const { policy, seen, readOnly } = policyRecorder();
    readOnly.add(P1);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await assert.rejects(() => guarded.mergeWithPreviousBlock(P2), isRefusal);
    assert.deepEqual(seen.map((intent) => intent.kind), ["merge"]);
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");
    assert.notEqual(inner.getBlock(P2), null);
  });

  test("an indented block asks indent, not merge, when Backspace would only outdent it", async () => {
    const inner = makeDocument();
    await inner.setBlockField(P2, "indent", null, Cbor.int(1));
    const { policy, seen } = policyRecorder(() => false);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await assert.rejects(() => guarded.mergeWithPreviousBlock(P2), isRefusal);
    assert.deepEqual(seen, [{ kind: "indent", blockId: P2 }]);
  });

  test("isBlockReadOnly and subscribeBlockReadOnly follow the policy and its notifications", () => {
    const inner = makeDocument();
    const { policy, readOnly, notify } = policyRecorder();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    assert.equal(guarded.isBlockReadOnly?.(P1), false);
    readOnly.add(P1);
    assert.equal(guarded.isBlockReadOnly?.(P1), true);
    let p1Calls = 0;
    let p2Calls = 0;
    const off1 = guarded.subscribeBlockReadOnly?.(P1, () => {
      p1Calls += 1;
    });
    guarded.subscribeBlockReadOnly?.(P2, () => {
      p2Calls += 1;
    });
    notify([P1]);
    assert.deepEqual([p1Calls, p2Calls], [1, 0]);
    notify();
    assert.deepEqual([p1Calls, p2Calls], [2, 1]);
    off1?.();
    notify([P1]);
    assert.equal(p1Calls, 2);
    guarded.dispose();
    notify();
    assert.equal(p2Calls, 1);
  });

  test("the text owner is resolved, also for blocks created after the guard", async () => {
    const inner = makeDocument();
    const { policy, readOnly } = policyRecorder();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    const created = await inner.createBlock({ kind: "paragraph", text: "new" }, { afterBlockId: P3 });
    assert.ok(created.textId !== null);
    readOnly.add(created.blockId);
    await assert.rejects(
      () => guarded.replaceTextUtf16Range(created.textId as string, 0, 0, "x"),
      isRefusal,
    );
    assert.equal(inner.getText(created.textId as string)?.visibleText, "new");
  });

  test("an exception of the policy rejects with that exception, not with a refusal", async () => {
    const inner = makeDocument();
    const guarded = createArcaGuardedBlockDataSource(inner, {
      canExecute: () => {
        throw new Error("policy bug");
      },
    });
    await assert.rejects(
      () => guarded.deleteBlock(P2),
      (error: unknown) => error instanceof Error && error.message === "policy bug",
    );
    assert.notEqual(inner.getBlock(P2), null);
  });

  test("duplicateBlock and the checkpoint methods exist on the guard only when the inner source has them", () => {
    const inner = makeDocument();
    const { policy } = policyRecorder();
    const full = createArcaGuardedBlockDataSource(inner, policy);
    assert.equal(typeof full.duplicateBlock, "function");
    assert.equal(typeof full.createUndoCheckpoint, "function");
    assert.equal(typeof full.undoToCheckpoint, "function");
    assert.equal(typeof full.applyBlockShortcut, "function");
    assert.equal(typeof full.replaceTextTriggerWithBlock, "function");
    assert.equal(typeof full.canExecuteCommand, "function");
    const bare = new Proxy(inner, {
      get(target, property) {
        if (
          property === "duplicateBlock" ||
          property === "createUndoCheckpoint" ||
          property === "undoToCheckpoint" ||
          property === "applyBlockShortcut" ||
          property === "replaceTextTriggerWithBlock"
        ) {
          return undefined;
        }
        const value = Reflect.get(target, property, target) as unknown;
        return typeof value === "function" ? value.bind(target) : value;
      },
    }) as ArcaBlockDataSource;
    const guardedBare = createArcaGuardedBlockDataSource(bare, policy);
    assert.equal(guardedBare.duplicateBlock, undefined);
    assert.equal(guardedBare.createUndoCheckpoint, undefined);
    assert.equal(guardedBare.undoToCheckpoint, undefined);
    assert.equal(guardedBare.applyBlockShortcut, undefined);
    assert.equal(guardedBare.replaceTextTriggerWithBlock, undefined);
    assert.equal(typeof guardedBare.canExecuteCommand, "function");
  });

  test("isArcaBlockCommandRefusedError is structural and reportArcaCommandError routes refusals away from onError", () => {
    const refused: ArcaBlockCommandIntent[] = [];
    const errors: unknown[] = [];
    const actions: ArcaBlockActions = {
      onCommandRefused: (intent) => {
        refused.push(intent);
      },
      onError: (error) => {
        errors.push(error);
      },
    };
    const intent: ArcaBlockCommandIntent = { kind: "delete", blockId: P1 };
    assert.equal(isArcaBlockCommandRefusedError({ code: "CommandRefused", intent }), true);
    assert.equal(isArcaBlockCommandRefusedError({ code: "CommandRefused" }), false);
    assert.equal(isArcaBlockCommandRefusedError(new Error("x")), false);
    reportArcaCommandError(actions, new ArcaBlockCommandRefusedError(intent));
    reportArcaCommandError(actions, { code: "CommandRefused", intent });
    const other = new Error("boom");
    reportArcaCommandError(actions, other);
    reportArcaCommandError(undefined, other);
    assert.deepEqual(refused, [intent, intent]);
    assert.deepEqual(errors, [other]);
  });
});

describe("G2 guarded range edit (replaceDocumentRange through the guard)", () => {
  /** P1 "Alpha" from utf16 2, P2 "Bravo" between, P3 "Charlie" to utf16 3: the range joins "Al" and "rlie". */
  const range = () => ({
    start: { blockId: P1, textId: T1, utf16: 2 },
    end: { blockId: P3, textId: T3, utf16: 3 },
    between: [{ blockId: P2, textId: T2 }],
  });

  test("a refused delete keeps the whole middle block with its text and the rest is applied", async () => {
    const inner = makeDocument();
    const { policy } = policyRecorder(
      (intent) => !(intent.kind === "delete" && intent.blockId === P2),
    );
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await guarded.replaceDocumentRange!(range(), null);
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.equal(inner.getText(T2)?.visibleText, "Bravo");
    assert.equal(inner.getText(T1)?.visibleText, "Al");
    assert.equal(inner.getText(T3)?.visibleText, "rlie");
  });

  test("a refused end edit keeps the end text and does not merge", async () => {
    const inner = makeDocument();
    const { policy } = policyRecorder(
      (intent) => !(intent.kind === "editText" && intent.blockId === P3),
    );
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await guarded.replaceDocumentRange!(range(), null);
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P3]);
    assert.equal(inner.getText(T3)?.visibleText, "Charlie");
    assert.equal(inner.getText(T1)?.visibleText, "Al");
  });

  test("a refused start edit with a replacement rejects and changes nothing", async () => {
    const inner = makeDocument();
    const { policy } = policyRecorder(
      (intent) => !(intent.kind === "editText" && intent.blockId === P1),
    );
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await assert.rejects(
      () => guarded.replaceDocumentRange!(range(), { kind: "text", text: "X" }),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "editText");
        assert.equal(error.intent.blockId, P1);
        return true;
      },
    );
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");
    assert.equal(inner.getText(T2)?.visibleText, "Bravo");
    assert.equal(inner.getText(T3)?.visibleText, "Charlie");
  });

  test("a refused pasted block rejects with the create intent and changes nothing", async () => {
    const inner = makeDocument();
    const { policy } = policyRecorder((intent) => intent.kind !== "create");
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    const replacement = {
      kind: "blocks" as const,
      blocks: clipboardBlocksFromPlainText("first\nsecond"),
    };
    await assert.rejects(
      () => guarded.replaceDocumentRange!(range(), replacement),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "create");
        return true;
      },
    );
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");
  });

  test("a read-only start block refuses the replacement without consulting the policy for it", async () => {
    const inner = makeDocument();
    const { policy, seen, readOnly } = policyRecorder();
    readOnly.add(P1);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await assert.rejects(
      () => guarded.replaceDocumentRange!(range(), { kind: "text", text: "X" }),
      isRefusal,
    );
    assert.equal(seen.some((intent) => intent.blockId === P1), false);
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");
  });

  test("a read-only end block keeps its text and is not merged, without consulting the policy for it", async () => {
    const inner = makeDocument();
    const { policy, seen, readOnly } = policyRecorder();
    readOnly.add(P3);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    await guarded.replaceDocumentRange!(range(), null);
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P3]);
    assert.equal(inner.getText(T3)?.visibleText, "Charlie");
    assert.equal(inner.getText(T1)?.visibleText, "Al");
    assert.equal(seen.some((intent) => intent.blockId === P3), false);
  });
});

describe("G2 merge classification", () => {
  test("classifyMergeWithPrevious mirrors what mergeWithPreviousBlock really does", async () => {
    type Case = {
      readonly label: string;
      readonly prepare: (ds: ArcaInMemoryBlockDataSource) => Promise<string>;
      readonly expected: string;
    };
    const cases: readonly Case[] = [
      { label: "merge into the previous sibling", prepare: async () => P2, expected: "merge" },
      { label: "first child", prepare: async () => P1, expected: "noop" },
      {
        label: "outdent",
        prepare: async (ds) => {
          await ds.setBlockField(P2, "indent", null, Cbor.int(1));
          return P2;
        },
        expected: "outdent",
      },
      {
        label: "clear list",
        prepare: async (ds) => {
          await ds.setBlockField(P2, "list_type", null, Cbor.text("bulleted"));
          return P2;
        },
        expected: "clear-list",
      },
      {
        label: "convert heading",
        prepare: async (ds) => (await ds.convertBlock(P2, { kind: "heading", level: 2 })).blockId,
        expected: "convert-heading",
      },
    ];
    for (const entry of cases) {
      const ds = makeDocument();
      const blockId = await entry.prepare(ds);
      assert.equal(classifyMergeWithPrevious(ds, blockId).action, entry.expected, entry.label);
      const real = await ds.mergeWithPreviousBlock(blockId);
      assert.equal(
        real.action === "merged" ? "merge" : real.action,
        entry.expected,
        `${entry.label}: real action`,
      );
    }
  });
});

describe("G2 duplicate plan", () => {
  test("a paragraph keeps its fields, its marks and its inline atoms", () => {
    const content = slotTarget(SECTION, "content");
    const mention = Cbor.map([
      [Cbor.text("ref"), Cbor.text("user:ana")],
      [Cbor.text("label"), Cbor.text("Ana")],
    ]);
    const block = makeBlock(P2, "core.paragraph", {
      lifecycle: attachedAt(content, 1),
      fields: [
        ["text", ownedTextField(T2)],
        ["list_type", valField(Cbor.text("bulleted"))],
      ],
    });
    const text = makeText(T2, "Br￼vo", {
      marks: [{ key: "core.bold", start: 0, end: 2, value: Cbor.bool(true) }],
      inlines: [{ index: 2, kind: "core.mention", value: mention }],
    });
    const { getBlock, getText } = lookups([block], [text]);
    const plan = planBlockDuplicate(P2, getBlock, getText);
    assert.equal(plan.nodes.length, 1);
    const node = plan.nodes[0];
    assert.deepEqual(node?.initialFields, [["list_type", Cbor.text("bulleted")]]);
    assert.equal(node?.text?.fieldName, "text");
    const created = new Map<string, ArcaDuplicateCreated>([
      [P2, { componentId: idHex(901), textId: idHex(902) }],
    ]);
    const rootPlacement: ResolvedArcaPlacement = {
      target: content,
      before: { kind: "component", componentIdHex: P2 },
      after: { kind: "component", componentIdHex: P3 },
    };
    const steps = buildArcaDuplicatePostSteps(plan, created, rootPlacement);
    assert.deepEqual(steps.map((step) => step.kind), [
      "attachComponent",
      "insertText",
      "insertInline",
      "insertText",
      "setMark",
    ]);
    assert.deepEqual(steps[0], {
      kind: "attachComponent",
      componentIdHex: idHex(901),
      target: content,
      before: { kind: "component", componentIdHex: P2 },
      after: { kind: "component", componentIdHex: P3 },
    });
    assert.deepEqual(steps[4], {
      kind: "setMark",
      textIdHex: idHex(902),
      startScalar: 0,
      endScalar: 2,
      key: "core.bold",
      value: Cbor.bool(true),
      boundaryMode: "Expanding",
    });
  });

  test("a container is copied parents first and its child lands in the slot of the copy", () => {
    const CALLOUT = idHex(31);
    const CHILD = idHex(32);
    const CHILD_TEXT = idHex(33);
    const blocks = [
      makeBlock(CALLOUT, "core.callout", {
        fields: [["icon", valField(Cbor.text("i"))]],
        slots: [["content", [CHILD]]],
      }),
      makeBlock(CHILD, "core.paragraph", {
        lifecycle: attachedAt(slotTarget(CALLOUT, "content"), 0),
        fields: [["text", ownedTextField(CHILD_TEXT)]],
      }),
    ];
    const { getBlock, getText } = lookups(blocks, [makeText(CHILD_TEXT, "inside")]);
    const plan = planBlockDuplicate(CALLOUT, getBlock, getText);
    assert.deepEqual(plan.nodes.map((node) => node.sourceId), [CALLOUT, CHILD]);
    const created = new Map<string, ArcaDuplicateCreated>([
      [CALLOUT, { componentId: idHex(41), textId: null }],
      [CHILD, { componentId: idHex(42), textId: idHex(43) }],
    ]);
    const attachments = buildArcaDuplicateAttachments(plan, created, {
      target: { kind: "scopeRoot" },
      before: { kind: "component", componentIdHex: CALLOUT },
      after: { kind: "end" },
    });
    assert.deepEqual(attachments[1], {
      sourceId: CHILD,
      target: slotTarget(idHex(41), "content"),
      before: { kind: "start" },
      after: { kind: "end" },
    });
  });

  test("a table renames the cell slots and the cell_attributes keys to the new column ids", () => {
    const { blocks, texts } = tableFixture();
    const { getBlock, getText } = lookups(blocks, texts);
    const plan = planBlockDuplicate(TABLE, getBlock, getText);
    assert.deepEqual(plan.nodes.map((node) => node.sourceId), [
      TABLE,
      COL_A,
      COL_B,
      ROW,
      CELL_A,
      CELL_B,
    ]);
    const copy = {
      table: idHex(200),
      colA: idHex(201),
      colB: idHex(202),
      row: idHex(203),
      cellA: idHex(204),
      cellB: idHex(205),
    };
    const created = new Map<string, ArcaDuplicateCreated>([
      [TABLE, { componentId: copy.table, textId: null }],
      [COL_A, { componentId: copy.colA, textId: null }],
      [COL_B, { componentId: copy.colB, textId: null }],
      [ROW, { componentId: copy.row, textId: null }],
      [CELL_A, { componentId: copy.cellA, textId: idHex(214) }],
      [CELL_B, { componentId: copy.cellB, textId: idHex(215) }],
    ]);
    const rootPlacement: ResolvedArcaPlacement = {
      target: { kind: "scopeRoot" },
      before: { kind: "component", componentIdHex: TABLE },
      after: { kind: "end" },
    };
    const attachments = buildArcaDuplicateAttachments(plan, created, rootPlacement);
    assert.deepEqual(attachments.map((attachment) => attachment.target), [
      { kind: "scopeRoot" },
      slotTarget(copy.table, "columns"),
      slotTarget(copy.table, "columns"),
      slotTarget(copy.table, "rows"),
      slotTarget(copy.row, `cell:${copy.colA}`),
      slotTarget(copy.row, `cell:${copy.colB}`),
    ]);
    assert.deepEqual(attachments[1]?.before, { kind: "start" });
    assert.deepEqual(attachments[2]?.before, { kind: "component", componentIdHex: copy.colA });
    const steps = buildArcaDuplicatePostSteps(plan, created, rootPlacement);
    assert.deepEqual(
      steps.filter((step) => step.kind === "setField"),
      [
        {
          kind: "setField",
          componentIdHex: copy.row,
          field: "cell_attributes",
          key: copy.colA,
          value: { kind: "set", value: Cbor.map([[Cbor.text("header"), Cbor.bool(true)]]) },
        },
      ],
    );
    assert.deepEqual(
      steps
        .filter((step) => step.kind === "insertText")
        .map((step) => (step as { textIdHex: string }).textIdHex),
      [idHex(214), idHex(215)],
    );
  });

  test("a custom section copies immutable fields, references and map entries verbatim, sorted by name", () => {
    const block = makeBlock(SECTION, "com.test.section", {
      fields: [
        ["title", valField(Cbor.text("T"))],
        ["section_key", valField(Cbor.text("alpha"))],
        [
          "source",
          {
            kind: "reference",
            reference: { targetScopeIdHex: idHex(7), targetComponentIdHex: idHex(8) },
          },
        ],
        ["meta", mapField([["b", Cbor.int(2)], ["a", Cbor.int(1)]])],
      ],
    });
    const { getBlock, getText } = lookups([block], []);
    const node = planBlockDuplicate(SECTION, getBlock, getText).nodes[0];
    assert.deepEqual(node?.initialFields.map(([name]) => name), ["section_key", "title"]);
    assert.deepEqual(node?.references, [
      ["source", { targetScopeIdHex: idHex(7), targetComponentIdHex: idHex(8) }],
    ]);
    assert.deepEqual(node?.mapEntries.map((entry) => [entry.field, entry.key]), [
      ["meta", "a"],
      ["meta", "b"],
    ]);
    assert.equal(node?.text, null);
  });

  test("tombstoned children are skipped", () => {
    const CALLOUT = idHex(31);
    const LIVE = idHex(32);
    const DEAD = idHex(33);
    const blocks = [
      makeBlock(CALLOUT, "core.callout", { slots: [["content", [LIVE, DEAD]]] }),
      makeBlock(LIVE, "core.paragraph", {
        lifecycle: attachedAt(slotTarget(CALLOUT, "content"), 0),
      }),
      makeBlock(DEAD, "core.paragraph", { lifecycle: { state: "tombstoned" } }),
    ];
    const { getBlock, getText } = lookups(blocks, []);
    const plan = planBlockDuplicate(CALLOUT, getBlock, getText);
    assert.deepEqual(plan.nodes.map((node) => node.sourceId), [CALLOUT, LIVE]);
  });

  test("a block with several owned texts, and a root that is not attached, are refused loudly", () => {
    const two = makeBlock(P1, "x.two", {
      fields: [
        ["a", ownedTextField(T1)],
        ["b", ownedTextField(T2)],
      ],
    });
    const twoLookups = lookups([two], []);
    assert.throws(
      () => planBlockDuplicate(P1, twoLookups.getBlock, twoLookups.getText),
      (error: unknown) => codeOf(error) === "Structural",
    );
    const detached = makeBlock(P2, "core.paragraph", { lifecycle: { state: "detached" } });
    const detachedLookups = lookups([detached], []);
    assert.throws(
      () => planBlockDuplicate(P2, detachedLookups.getBlock, detachedLookups.getText),
      (error: unknown) => codeOf(error) === "InvalidRange",
    );
    assert.throws(
      () => planBlockDuplicate(P3, () => null, () => null),
      (error: unknown) => codeOf(error) === "InvalidRange",
    );
  });

  test("remap helpers rename only ids of the copied subtree", () => {
    const idMap = new Map<string, string>([[COL_A, idHex(201)]]);
    assert.equal(remapDuplicateSlotName(`cell:${COL_A}`, idMap), `cell:${idHex(201)}`);
    assert.equal(remapDuplicateSlotName(`cell:${COL_B}`, idMap), `cell:${COL_B}`);
    assert.equal(remapDuplicateSlotName("content", idMap), "content");
    assert.equal(remapDuplicateSlotName("cell:not-an-id", idMap), "cell:not-an-id");
    assert.equal(remapDuplicateMapKey(COL_A, idMap), idHex(201));
    assert.equal(remapDuplicateMapKey("other", idMap), "other");
  });
});

describe("G2 duplicateBlock and G6 checkpoint on the in-memory source", () => {
  test("a duplicated paragraph sits right after the original with its marks, and one undo removes it", async () => {
    const inner = makeDocument();
    await inner.setTextMark(T2, 0, 3, "core.bold", true);
    const copy = await inner.duplicateBlock(P2);
    assert.notEqual(copy.blockId, P2);
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, copy.blockId, P3]);
    const copyText = inner.getText(copy.textId as string);
    assert.equal(copyText?.visibleText, "Bravo");
    assert.deepEqual(
      copyText?.marks.map((mark) => [mark.key, mark.start, mark.end]),
      [["core.bold", 0, 3]],
    );
    assert.equal(inner.getText(T2)?.visibleText, "Bravo");
    await inner.undo();
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.equal(inner.getBlock(copy.blockId), null);
    assert.equal(inner.getText(T2)?.marks.length, 1);
  });

  test("a duplicated container copies its child into the slot of the copy", async () => {
    const CALLOUT = idHex(31);
    const CHILD = idHex(32);
    const CHILD_TEXT = idHex(33);
    const inner = new ArcaInMemoryBlockDataSource({
      rootChildren: [CALLOUT],
      blocks: [
        makeBlock(CALLOUT, "core.callout", {
          fields: [["icon", valField(Cbor.text("i"))]],
          slots: [["content", [CHILD]]],
        }),
        makeBlock(CHILD, "core.paragraph", {
          lifecycle: attachedAt(slotTarget(CALLOUT, "content"), 0),
          fields: [["text", ownedTextField(CHILD_TEXT)]],
        }),
      ],
      texts: [makeText(CHILD_TEXT, "inside")],
    });
    const copy = await inner.duplicateBlock(CALLOUT);
    assert.deepEqual(inner.getRootChildren(), [CALLOUT, copy.blockId]);
    const copyBlock = inner.getBlock(copy.blockId);
    assert.ok(copyBlock !== null);
    assert.equal(readBlockStringField(copyBlock, "icon"), "i");
    const childIds = inner.getSlotChildren(copy.blockId, "content");
    assert.equal(childIds.length, 1);
    assert.notEqual(childIds[0], CHILD);
    const childCopy = inner.getBlock(childIds[0] as string);
    assert.ok(childCopy !== null);
    assert.deepEqual(childCopy.lifecycle, {
      state: "attached",
      target: slotTarget(copy.blockId, "content"),
      index: 0,
    });
    const copiedTextId = readBlockPrimaryOwnedTextId(childCopy);
    assert.equal(inner.getText(copiedTextId as string)?.visibleText, "inside");
  });

  test("a duplicated table gets its own column ids in the cell slots and in cell_attributes", async () => {
    const { blocks, texts } = tableFixture();
    const inner = new ArcaInMemoryBlockDataSource({ rootChildren: [TABLE], blocks, texts });
    const copy = await inner.duplicateBlock(TABLE);
    const columns = inner.getSlotChildren(copy.blockId, "columns");
    const rows = inner.getSlotChildren(copy.blockId, "rows");
    assert.equal(columns.length, 2);
    assert.equal(rows.length, 1);
    assert.ok(!columns.includes(COL_A) && !columns.includes(COL_B));
    const row = inner.getBlock(rows[0] as string);
    assert.ok(row !== null);
    assert.deepEqual(
      Array.from(row.slots.keys()).sort(),
      [`cell:${columns[0]}`, `cell:${columns[1]}`].sort(),
    );
    assert.deepEqual(Array.from(readBlockMapField(row, "cell_attributes").keys()), [columns[0]]);
    const cellIds = inner.getSlotChildren(row.id, `cell:${columns[0]}`);
    assert.equal(cellIds.length, 1);
    const cell = inner.getBlock(cellIds[0] as string);
    assert.ok(cell !== null);
    assert.equal(inner.getText(readBlockPrimaryOwnedTextId(cell) as string)?.visibleText, "A1");
  });

  test("duplicateBlock refuses a block that is not attached", async () => {
    const inner = makeDocument();
    await assert.rejects(
      () => inner.duplicateBlock(idHex(999)),
      (error: unknown) => codeOf(error) === "InvalidRange",
    );
  });

  test("undoToCheckpoint restores the checkpoint state, counts the undo points and can be repeated", async () => {
    const inner = makeDocument();
    const checkpoint = inner.createUndoCheckpoint();
    await inner.replaceTextUtf16Range(T1, 5, 0, "!");
    await inner.createBlock({ kind: "paragraph", text: "new" }, { afterBlockId: P3 });
    await inner.deleteBlock(P2);
    assert.equal(await inner.undoToCheckpoint(checkpoint), 3);
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");
    assert.equal(await inner.undoToCheckpoint(checkpoint), 0);
    await inner.replaceTextUtf16Range(T3, 7, 0, "?");
    assert.equal(await inner.undoToCheckpoint(checkpoint), 1);
    assert.equal(inner.getText(T3)?.visibleText, "Charlie");
  });

  test("a checkpoint of another source or of a copied token is refused", async () => {
    const inner = makeDocument();
    const other = makeDocument();
    const checkpoint = inner.createUndoCheckpoint();
    await assert.rejects(
      () => other.undoToCheckpoint(checkpoint),
      (error: unknown) =>
        error instanceof ArcaUndoCheckpointInvalidError && error.reason === "foreign-source",
    );
    await assert.rejects(
      () => inner.undoToCheckpoint({ ...checkpoint }),
      (error: unknown) =>
        error instanceof ArcaUndoCheckpointInvalidError && error.reason === "unknown-token",
    );
    inner.dispose();
    await assert.rejects(
      () => inner.undoToCheckpoint(checkpoint),
      (error: unknown) =>
        error instanceof ArcaUndoCheckpointInvalidError && error.reason === "disposed",
    );
  });

  test("the guard forwards duplicateBlock and the checkpoint methods through the policy", async () => {
    const inner = makeDocument();
    const { policy, seen } = policyRecorder();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    const checkpoint = guarded.createUndoCheckpoint?.();
    assert.ok(checkpoint !== undefined);
    const copy = await guarded.duplicateBlock?.(P2);
    assert.ok(copy !== undefined);
    assert.deepEqual(seen, [
      {
        kind: "duplicate",
        blockId: P2,
        typeId: "core.paragraph",
        target: slotTarget(SECTION, "content"),
      },
    ]);
    assert.equal(inner.getSlotChildren(SECTION, "content").length, 4);
    assert.equal(await guarded.undoToCheckpoint?.(checkpoint), 1);
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
  });
});

describe("Item 15: guarded atomic block shortcuts, trigger replacement, and canExecuteCommand", () => {
  test("canExecuteCommand reflects policy and read-only blocks synchronously without mutating", () => {
    const inner = makeDocument();
    const { policy, seen, readOnly } = policyRecorder((intent) => intent.kind !== "convert");
    readOnly.add(P1);
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    assert.equal(guarded.canExecuteCommand?.({ kind: "editText", blockId: P1 }), false);
    assert.equal(seen.length, 0, "read-only block must not consult canExecute");
    assert.equal(
      guarded.canExecuteCommand?.({
        kind: "convert",
        blockId: P2,
        spec: { kind: "heading", level: 2 },
        typeId: "core.heading",
      }),
      false,
    );
    assert.equal(guarded.canExecuteCommand?.({ kind: "editText", blockId: P2 }), true);
  });

  test("applyBlockShortcut refuses upfront when convert or trailing create is blocked, preserving typed prefix", async () => {
    const inner = makeDocument();
    await inner.replaceTextUtf16Range(T2, 0, 5, "## Title");
    const { policy, seen } = policyRecorder((intent) => intent.kind !== "convert");
    const guarded = createArcaGuardedBlockDataSource(inner, policy);

    await assert.rejects(
      () =>
        guarded.applyBlockShortcut!(P2, {
          prefixLengthUtf16: 2,
          spec: { kind: "heading", level: 2 },
        }),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "convert");
        assert.equal(error.intent.blockId, P2);
        assert.equal(error.intent.typeId, "core.heading");
        return true;
      },
    );
    assert.equal(inner.getText(T2)?.visibleText, "## Title");
    assert.equal(inner.getBlock(P2)?.typeId, "core.paragraph");
    assert.deepEqual(seen.map((i) => i.kind), ["editText", "convert"]);

    // Trailing paragraph refusal on `---` leaves `---` intact with zero writes
    await inner.replaceTextUtf16Range(T3, 0, 7, "---");
    const createBlocked = policyRecorder((intent) => intent.kind !== "create");
    const guardedHr = createArcaGuardedBlockDataSource(inner, createBlocked.policy);
    await assert.rejects(
      () =>
        guardedHr.applyBlockShortcut!(P3, {
          prefixLengthUtf16: 3,
          spec: { kind: "horizontal-rule" },
          createTrailingParagraph: true,
        }),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "create");
        assert.equal(error.intent.typeId, "core.paragraph");
        return true;
      },
    );
    assert.equal(inner.getText(T3)?.visibleText, "---");
    assert.equal(inner.getBlock(P3)?.typeId, "core.paragraph");
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.deepEqual(createBlocked.seen.map((i) => i.kind), ["editText", "convert", "create"]);
  });

  test("replaceTextTriggerWithBlock refuses upfront on both convert and createAfter modes, preserving /query", async () => {
    const inner = makeDocument();
    await inner.replaceTextUtf16Range(T2, 0, 5, "/callout");
    const convertBlocked = policyRecorder((intent) => intent.kind !== "convert");
    const guardedConvert = createArcaGuardedBlockDataSource(inner, convertBlocked.policy);
    await assert.rejects(
      () =>
        guardedConvert.replaceTextTriggerWithBlock!(
          P2,
          T2,
          { start: 0, end: 8 },
          { kind: "callout" },
          "convert",
        ),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "convert");
        assert.equal(error.intent.typeId, "core.callout");
        return true;
      },
    );
    assert.equal(inner.getText(T2)?.visibleText, "/callout");
    assert.equal(inner.getBlock(P2)?.typeId, "core.paragraph");
    assert.deepEqual(convertBlocked.seen.map((i) => i.kind), ["editText", "convert"]);

    await inner.replaceTextUtf16Range(T3, 0, 7, "Hello /table");
    const createBlocked = policyRecorder((intent) => intent.kind !== "create");
    const guardedCreate = createArcaGuardedBlockDataSource(inner, createBlocked.policy);
    await assert.rejects(
      () =>
        guardedCreate.replaceTextTriggerWithBlock!(
          P3,
          T3,
          { start: 6, end: 12 },
          { kind: "table" },
          "createAfter",
        ),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "create");
        assert.equal(error.intent.typeId, "core.table");
        return true;
      },
    );
    assert.equal(inner.getText(T3)?.visibleText, "Hello /table");
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);
    assert.deepEqual(createBlocked.seen.map((i) => i.kind), ["editText", "create"]);
  });
});

describe("Item 16: editText intent carries normalized markKey/markKeys/markAction & inlineKind/inlineKinds", () => {
  const ALLOWED_MARKS = new Set(["core.bold", "core.italic"]);
  const ALLOWED_INLINES = new Set(["core.date"]);

  function formattingPolicy() {
    return policyRecorder((intent) => {
      if (intent.kind !== "editText") {
        return true;
      }
      if (intent.markKeys !== undefined) {
        for (const key of intent.markKeys) {
          if (!ALLOWED_MARKS.has(key)) {
            return false;
          }
        }
      }
      if (intent.inlineKinds !== undefined) {
        for (const inlineKind of intent.inlineKinds) {
          if (!ALLOWED_INLINES.has(inlineKind)) {
            return false;
          }
        }
      }
      return true;
    });
  }

  test("distinguishes core.bold vs core.link vs core.color vs core.mention across mark and inline methods", async () => {
    const inner = makeDocument();
    const { policy, seen } = formattingPolicy();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);

    // Alias "bold" normalizes to "core.bold" and succeeds
    await guarded.setTextMark(T1, 0, 5, "bold", true);
    assert.deepEqual(seen[seen.length - 1], {
      kind: "editText",
      blockId: P1,
      field: "text",
      markKey: "core.bold",
      markKeys: ["core.bold"],
      markAction: "set",
    });
    assert.equal(inner.getText(T1)?.marks.length, 1);

    // Alias "link" normalizes to "core.link" and is refused
    await assert.rejects(
      () => guarded.setTextMark(T1, 0, 5, "link", "https://example.com"),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.markKey, "core.link");
        assert.deepEqual(error.intent.markKeys, ["core.link"]);
        assert.equal(error.intent.markAction, "set");
        return true;
      },
    );
    assert.equal(inner.getText(T1)?.marks.length, 1);

    // "color" normalizes to "core.color" and is refused on clearTextMark and toggleTextMark
    await assert.rejects(
      () => guarded.clearTextMark(T1, 0, 5, "color"),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.markKey, "core.color");
        assert.deepEqual(error.intent.markKeys, ["core.color"]);
        assert.equal(error.intent.markAction, "clear");
        return true;
      },
    );
    await assert.rejects(
      () => guarded.toggleTextMark(T1, 0, 5, "core.color", "#ff0000"),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.markKey, "core.color");
        assert.deepEqual(error.intent.markKeys, ["core.color"]);
        assert.equal(error.intent.markAction, "toggle");
        return true;
      },
    );

    // clearTextMark / toggleTextMark for allowed marks succeed
    await guarded.clearTextMark(T1, 0, 5, "bold");
    assert.equal(inner.getText(T1)?.marks.length, 0);
    assert.equal(await guarded.toggleTextMark(T1, 0, 5, "italic"), true);
    assert.equal(inner.getText(T1)?.marks[0]?.key, "core.italic");

    // replaceTextUtf16RangeWithMarks: multi-mark sorted deduplicated markKeys + polarity
    await guarded.replaceTextUtf16RangeWithMarks(T2, 5, 0, "!", [
      { key: "bold", value: true },
      { key: "italic", value: null },
    ]);
    assert.deepEqual(seen[seen.length - 1], {
      kind: "editText",
      blockId: P2,
      field: "text",
      markKeys: ["core.bold", "core.italic"],
    });
    await assert.rejects(
      () =>
        guarded.replaceTextUtf16RangeWithMarks(T2, 0, 0, "X", [
          { key: "link", value: "https://example.com" },
          { key: "bold", value: true },
        ]),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.markKey, undefined);
        assert.deepEqual(error.intent.markKeys, ["core.bold", "core.link"]);
        assert.equal(error.intent.markAction, "set");
        return true;
      },
    );
    assert.equal(inner.getText(T2)?.visibleText, "Bravo!");

    // insertTextInline: core.mention refused, core.date allowed
    await assert.rejects(
      () => guarded.insertTextInline(T3, 0, "core.mention", mentionValue("user:a", "A")),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.inlineKind, "core.mention");
        assert.deepEqual(error.intent.inlineKinds, ["core.mention"]);
        return true;
      },
    );
    assert.equal(inner.getText(T3)?.inlines.length, 0);

    await guarded.insertTextInline(T3, 0, "core.date", dateValue("2026-12-05"));
    assert.deepEqual(seen[seen.length - 1], {
      kind: "editText",
      blockId: P3,
      field: "text",
      inlineKind: "core.date",
      inlineKinds: ["core.date"],
    });
    assert.equal(inner.getText(T3)?.inlines.length, 1);
  });

  test("applyDocumentRangeMark populates field and normalized markKey/markKeys/markAction", async () => {
    const inner = makeDocument();
    const { policy, seen } = formattingPolicy();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    const range = {
      start: { blockId: P1, textId: T1, utf16: 0 },
      end: { blockId: P2, textId: T2, utf16: 5 },
      between: [],
    };

    assert.equal(
      await guarded.applyDocumentRangeMark!(range, { key: "bold", mode: "set", value: true }),
      true,
    );
    assert.deepEqual(seen, [
      {
        kind: "editText",
        blockId: P1,
        field: "text",
        markKey: "core.bold",
        markKeys: ["core.bold"],
        markAction: "set",
      },
      {
        kind: "editText",
        blockId: P2,
        field: "text",
        markKey: "core.bold",
        markKeys: ["core.bold"],
        markAction: "set",
      },
    ]);

    seen.length = 0;
    await assert.rejects(
      () =>
        guarded.applyDocumentRangeMark!(range, {
          key: "color",
          mode: "set",
          value: "#cc0000",
        }),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.deepEqual(error.intent, {
          kind: "editText",
          blockId: P1,
          field: "text",
          markKey: "core.color",
          markKeys: ["core.color"],
          markAction: "set",
        });
        return true;
      },
    );
    assert.equal(
      inner.getText(T1)?.marks.some((m) => m.key === "core.color"),
      false,
    );
    assert.equal(
      inner.getText(T2)?.marks.some((m) => m.key === "core.color"),
      false,
    );
  });

  test("replaceDocumentRange prevents rich paste from smuggling disallowed marks or inline atoms", async () => {
    const inner = makeDocument();
    const { policy } = formattingPolicy();
    const guarded = createArcaGuardedBlockDataSource(inner, policy);
    const range = {
      start: { blockId: P1, textId: T1, utf16: 0 },
      end: { blockId: P1, textId: T1, utf16: 5 },
      between: [],
    };

    const makeClipboardBlock = (overrides: Partial<ArcaClipboardBlock>): ArcaClipboardBlock => ({
      type: "core.paragraph",
      fields: {},
      text: "Hello",
      marks: [],
      inlines: [],
      slots: {},
      ...overrides,
    });

    // Disallowed mark in single-block rich paste is refused with zero writes
    await assert.rejects(
      () =>
        guarded.replaceDocumentRange!(range, {
          kind: "blocks",
          blocks: [
            makeClipboardBlock({
              marks: [
                {
                  key: "color",
                  start: 0,
                  end: 5,
                  value: cborToClipboardJson(Cbor.text("#ff0000")),
                },
              ],
            }),
          ],
        }),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.kind, "editText");
        assert.equal(error.intent.blockId, P1);
        assert.equal(error.intent.field, "text");
        assert.equal(error.intent.markKey, "core.color");
        assert.deepEqual(error.intent.markKeys, ["core.color"]);
        assert.equal(error.intent.markAction, "set");
        return true;
      },
    );
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");

    // Disallowed mark hidden in SECOND pasted block is also refused with zero writes
    await assert.rejects(
      () =>
        guarded.replaceDocumentRange!(range, {
          kind: "blocks",
          blocks: [
            makeClipboardBlock({ text: "Plain first" }),
            makeClipboardBlock({
              text: "Second link",
              marks: [
                {
                  key: "core.link",
                  start: 0,
                  end: 6,
                  value: cborToClipboardJson(
                    Cbor.map([[Cbor.text("url"), Cbor.text("https://example.com")]]),
                  ),
                },
              ],
            }),
          ],
        }),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.deepEqual(error.intent.markKeys, ["core.link"]);
        return true;
      },
    );
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");
    assert.deepEqual(inner.getSlotChildren(SECTION, "content"), [P1, P2, P3]);

    // Disallowed inline atom in rich paste is refused with zero writes
    await assert.rejects(
      () =>
        guarded.replaceDocumentRange!(range, {
          kind: "blocks",
          blocks: [
            makeClipboardBlock({
              text: "Hi \uFFFC",
              inlines: [
                {
                  offset: 3,
                  kind: "core.mention",
                  value: cborToClipboardJson(mentionValue("user:ada", "Ada")),
                },
              ],
            }),
          ],
        }),
      (error: unknown) => {
        assert.ok(error instanceof ArcaBlockCommandRefusedError);
        assert.equal(error.intent.inlineKind, "core.mention");
        assert.deepEqual(error.intent.inlineKinds, ["core.mention"]);
        return true;
      },
    );
    assert.equal(inner.getText(T1)?.visibleText, "Alpha");

    // Allowed mark in rich paste succeeds cleanly
    const res = await guarded.replaceDocumentRange!(range, {
      kind: "blocks",
      blocks: [
        makeClipboardBlock({
          text: "Bolded",
          marks: [
            {
              key: "bold",
              start: 0,
              end: 6,
              value: cborToClipboardJson(Cbor.bool(true)),
            },
          ],
        }),
      ],
    });
    assert.equal(res.applied, true);
    assert.equal(inner.getText(T1)?.visibleText, "Bolded");
    assert.equal(inner.getText(T1)?.marks[0]?.key, "core.bold");

    // Rich paste into a plain-policy code block flattens marks/inlines and is allowed
    const code = await inner.createBlock(
      { kind: "code-block", code: "old" },
      { afterBlockId: P3 },
    );
    const codeRes = await guarded.replaceDocumentRange!(
      {
        start: { blockId: code.blockId, textId: code.textId!, utf16: 0 },
        end: { blockId: code.blockId, textId: code.textId!, utf16: 3 },
        between: [],
      },
      {
        kind: "blocks",
        blocks: [
          makeClipboardBlock({
            text: "plain code",
            marks: [
              {
                key: "core.color",
                start: 0,
                end: 5,
                value: cborToClipboardJson(Cbor.text("#ff0000")),
              },
            ],
          }),
        ],
      },
    );
    assert.equal(codeRes.applied, true);
    assert.equal(inner.getText(code.textId!)?.visibleText, "plain code");
    assert.equal(inner.getText(code.textId!)?.marks.length, 0);
  });
});
