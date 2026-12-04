import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test, { after, describe } from "node:test";

import { JSDOM } from "jsdom";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";

import {
  ArcaWireFrameType,
  Cbor,
  DEFAULT_MAX_FRAME_BYTES,
  WIRE_PROTOCOL_VERSION,
  decodeWireFrame,
  encodeHostStep,
  encodeHostTransaction,
  encodeWireFrame,
  mentionValue,
  dateValue,
  inlineEquationValue,
  footnoteReferenceValue,
  type ArcaRetryScheduler,
  type ArcaWireFrame,
  type HostStepCommand,
  type Patch,
  type WebSocketLike,
} from "@arca9/collab/client";
import { ArcaRuntime } from "@arca9/collab";

import { ArcaReactStore } from "./index";
import { ArcaThinReactStore } from "./thin_client";
import {
  ArcaBlockRendererRegistry,
  ArcaDocumentView,
  ArcaEditorController,
  ArcaInMemoryBlockDataSource,
  createArcaEmbeddedBlockDataSource,
  createArcaThinBlockDataSource,
  domPointToUtf16Offset,
  extractCanonicalTextFromDom,
  isArcaMarkActiveAcrossRange,
  utf16OffsetToDomPoint,
  type ArcaBlockActions,
  type ArcaEditorSelectionState,
  type ArcaEmbeddedStoreLike,
  type ArcaMentionTriggerEvent,
  type ArcaSlashTriggerEvent,
  type ArcaThinCommandOptionsLike,
  type ArcaThinPatchEventLike,
  type ArcaThinSnapshotLike,
  type ArcaThinStoreLike,
} from "./blocks";

(
  globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const dom = new JSDOM("<!doctype html><html><body></body></html>");
const globals = globalThis as typeof globalThis & {
  window: Window & typeof globalThis;
  document: Document;
  Node: typeof Node;
  Element: typeof Element;
  HTMLElement: typeof HTMLElement;
  HTMLInputElement: typeof HTMLInputElement;
  Range: typeof Range;
  Selection: typeof Selection;
  Event: typeof Event;
  InputEvent: typeof InputEvent;
  KeyboardEvent: typeof KeyboardEvent;
  MouseEvent: typeof MouseEvent;
  CompositionEvent: typeof CompositionEvent;
  DOMParser: typeof DOMParser;
  File: typeof File;
  getSelection: Window["getSelection"];
};
globals.window = dom.window as unknown as Window & typeof globalThis;
globals.document = dom.window.document;
globals.Node = dom.window.Node;
globals.Element = dom.window.Element;
globals.HTMLElement = dom.window.HTMLElement;
globals.HTMLInputElement = dom.window.HTMLInputElement;
globals.Range = dom.window.Range;
globals.Selection = dom.window.Selection;
globals.Event = dom.window.Event;
globals.InputEvent = dom.window.InputEvent;
globals.KeyboardEvent = dom.window.KeyboardEvent;
globals.MouseEvent = dom.window.MouseEvent;
globals.CompositionEvent = dom.window.CompositionEvent;
globals.DOMParser = dom.window.DOMParser;
globals.File = dom.window.File;
globals.getSelection = dom.window.getSelection.bind(dom.window);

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

function mount(): {
  container: HTMLDivElement;
  root: Root;
  unmount: () => Promise<void>;
} {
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

/**
 * Wraps a real WASM `ArcaRuntime` in an `ArcaEmbeddedStoreLike` that exposes
 * `beginTransaction` / `executeHostCommand` / `commitTransaction` / `abortTransaction`
 * so tests prove single-`ChangeBody` atomicity independently of `ArcaReactStore` merge order.
 */
function createAtomicEmbeddedRuntimeStore(
  ids: ReturnType<typeof runtimeIds>,
): {
  readonly store: ArcaEmbeddedStoreLike;
  readonly runtime: ArcaRuntime;
  readonly committedChanges: Uint8Array[];
  free(): void;
} {
  const runtime = ArcaRuntime.create(ids);
  const listeners = new Set<() => void>();
  const patchListeners = new Set<(event: { revision: number; source: string; patches: readonly Patch[] }) => void>();
  const committedChanges: Uint8Array[] = [];
  let revision = 0;

  const emit = (source: string, patches: readonly Patch[], outbound?: Uint8Array) => {
    if (outbound) {
      committedChanges.push(outbound);
    }
    revision += 1;
    const event = { revision, source, patches };
    for (const pl of patchListeners) {
      pl(event);
    }
    for (const l of listeners) {
      l();
    }
  };

  const store: ArcaEmbeddedStoreLike = {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    subscribePatches(listener) {
      patchListeners.add(listener);
      return () => {
        patchListeners.delete(listener);
      };
    },
    getSnapshot() {
      return { revision };
    },
    rootChildren() {
      return runtime.readChildren({ kind: "scopeRoot" });
    },
    readComponent(cid) {
      return runtime.readComponent(cid);
    },
    readChildren(target) {
      return runtime.readChildren(target);
    },
    readText(tid) {
      return runtime.readText(tid);
    },
    readCommentIds() {
      return runtime.readCommentIds();
    },
    readComment(cid) {
      return runtime.readComment(cid);
    },
    registryKeys() {
      return runtime.registryKeys();
    },
    beginTransaction(undoable = true) {
      return runtime.beginTransaction(undoable);
    },
    executeHostCommand(txHandle, command) {
      return runtime.executeHostCommand(txHandle, command);
    },
    commitTransaction(txHandle) {
      const res = runtime.commitTransaction(txHandle);
      emit("local", res.patches, res.outboundChange);
      return res;
    },
    abortTransaction(txHandle) {
      runtime.abortTransaction(txHandle);
    },
    transactHostCommand(undoable, command) {
      const res = runtime.transactHostCommand(undoable, command);
      emit("local", res.patches, res.outboundChange);
      return res;
    },
    replaceUtf16Range(textIdHex, startUtf16, deleteLenUtf16, insertStr) {
      const cur = runtime.readText(textIdHex).visible;
      const startScalar = Array.from(cur.slice(0, startUtf16)).length;
      const endScalar = Array.from(cur.slice(0, startUtf16 + deleteLenUtf16)).length;
      const steps: HostStepCommand[] = [];
      if (endScalar > startScalar) {
        steps.push({ kind: "deleteText", textIdHex, startScalar, endScalar });
      }
      if (insertStr.length > 0) {
        steps.push({ kind: "insertText", textIdHex, scalarIndex: startScalar, text: insertStr });
      }
      if (steps.length === 0) return null;
      const bytes =
        steps.length === 1 ? encodeHostStep(steps[0]!) : encodeHostTransaction(steps);
      const res = runtime.transactHostCommand(true, bytes);
      emit("local", res.patches, res.outboundChange);
      return res;
    },
    canUndo() {
      return runtime.canUndo();
    },
    canRedo() {
      return runtime.canRedo();
    },
    undoSession() {
      const res = runtime.undoSession();
      if (res) {
        emit("undo", res.patches, res.outboundChange);
      }
      return res;
    },
    redoSession() {
      const res = runtime.redoSession();
      if (res) {
        emit("redo", res.patches, res.outboundChange);
      }
      return res;
    },
    closeUndoGroup() {
      runtime.closeUndoGroup();
    },
  };

  return {
    store,
    runtime,
    committedChanges,
    free() {
      runtime.free();
    },
  };
}

/**
 * Fake thin store backed by a real WASM `ArcaRuntime` so thin-client atomic commands,
 * shared `undoGroup`, and `reconnectCount` auto-rehydration are proven against real runtime semantics.
 */
function createRuntimeBackedThinStore(ids: ReturnType<typeof runtimeIds>): {
  readonly store: ArcaThinStoreLike;
  readonly runtime: ArcaRuntime;
  readonly recordedUndoGroups: Array<string | null | undefined>;
  readonly rootChildrenCalls: () => number;
  simulateReconnect(remoteEdit?: () => void): void;
  free(): void;
} {
  const runtime = ArcaRuntime.create(ids);
  const listeners = new Set<() => void>();
  const patchListeners = new Set<(event: ArcaThinPatchEventLike) => void>();
  const recordedUndoGroups: Array<string | null | undefined> = [];
  let rootChildrenCount = 0;
  let reconnectCount = 0;
  let snapshot: ArcaThinSnapshotLike = {
    status: "connected",
    canUndo: false,
    canRedo: false,
    reconnectCount: 0,
    registryKeys: runtime.registryKeys(),
  };

  const publish = () => {
    snapshot = {
      status: "connected",
      canUndo: runtime.canUndo(),
      canRedo: runtime.canRedo(),
      reconnectCount,
      registryKeys: runtime.registryKeys(),
    };
    for (const l of listeners) {
      l();
    }
  };

  const emitPatches = (patches: readonly Patch[]) => {
    publish();
    const evt: ArcaThinPatchEventLike = { patches };
    for (const pl of patchListeners) {
      pl(evt);
    }
  };

  const store: ArcaThinStoreLike = {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    subscribePatches(listener) {
      patchListeners.add(listener);
      return () => {
        patchListeners.delete(listener);
      };
    },
    getSnapshot() {
      return snapshot;
    },
    async rootChildren() {
      rootChildrenCount += 1;
      return runtime.readChildren({ kind: "scopeRoot" });
    },
    async readComponent(cid) {
      return runtime.readComponent(cid);
    },
    async readChildren(target) {
      return runtime.readChildren(target);
    },
    async readText(tid) {
      return runtime.readText(tid);
    },
    async readCommentIds() {
      return runtime.readCommentIds();
    },
    async readComment(cid) {
      return runtime.readComment(cid);
    },
    async readRegistryKeys() {
      return runtime.registryKeys();
    },
    async executeStep(step: HostStepCommand, options?: ArcaThinCommandOptionsLike) {
      recordedUndoGroups.push(options?.undoGroup);
      const res = runtime.transactHostCommand(options?.undoable ?? true, encodeHostStep(step));
      emitPatches(res.patches);
      return { created: res.created };
    },
    async executeTransaction(
      steps: readonly HostStepCommand[],
      options?: ArcaThinCommandOptionsLike,
    ) {
      recordedUndoGroups.push(options?.undoGroup);
      const res = runtime.transactHostCommand(
        options?.undoable ?? true,
        encodeHostTransaction(steps),
      );
      emitPatches(res.patches);
      return { created: res.created };
    },
    async undo() {
      const res = runtime.undoSession();
      if (res) {
        emitPatches(res.patches);
      }
      return res;
    },
    async redo() {
      const res = runtime.redoSession();
      if (res) {
        emitPatches(res.patches);
      }
      return res;
    },
    async closeUndoGroup() {
      runtime.closeUndoGroup();
    },
  };

  return {
    store,
    runtime,
    recordedUndoGroups,
    rootChildrenCalls: () => rootChildrenCount,
    simulateReconnect(remoteEdit?: () => void) {
      remoteEdit?.();
      reconnectCount += 1;
      publish();
    },
    free() {
      runtime.free();
    },
  };
}

function setDomSelection(
  editorEl: HTMLElement,
  startUtf16: number,
  endUtf16: number,
): void {
  const startPt = utf16OffsetToDomPoint(editorEl, startUtf16);
  const endPt = utf16OffsetToDomPoint(editorEl, endUtf16);
  const range = document.createRange();
  range.setStart(startPt.node, startPt.offset);
  range.setEnd(endPt.node, endPt.offset);
  const sel = window.getSelection()!;
  sel.removeAllRanges();
  sel.addRange(range);
  document.dispatchEvent(new Event("selectionchange"));
}

describe("E2 Atomic Block & Rich-Text Commands on ArcaBlockDataSource", () => {
  test("ArcaEmbeddedBlockDataSource with executeHostCommand runs splitBlock, mergeWithPreviousBlock, convertBlock, and createBlock in ONE canonical ChangeBody & ONE atomic undo step", async () => {
    const env = createAtomicEmbeddedRuntimeStore(runtimeIds(7001, 7002, 7003));
    const ds = createArcaEmbeddedBlockDataSource(env.store);
    try {
      // 1. Create a paragraph with text + marks + inline mention
      const created = await ds.createBlock({ kind: "paragraph", text: "Hello 🚀 world" });
      assert.ok(created.blockId);
      assert.ok(created.textId);
      const textId = created.textId!;

      // Insert mention at scalar 13 first, then mark "world" bold [8, 13)
      // (scalars: H0 e1 l2 l3 o4 ' '5 🚀6 ' '7 w8 o9 r10 l11 d12 \uFFFC13)
      await ds.insertTextInline(textId, 13, "core.mention", mentionValue("user:ada", "Ada"));
      await ds.setTextMark(textId, 8, 13, "core.bold", Cbor.bool(true));
      await ds.closeUndoGroup();

      assert.equal(ds.getText(textId)?.visibleText, "Hello 🚀 world\uFFFC");
      assert.equal(ds.getText(textId)?.inlines.length, 1);

      // 2. Toggle mark off & on across [8, 13)
      const toggledOff = await ds.toggleTextMark(textId, 8, 13, "core.bold");
      assert.equal(toggledOff, false);
      assert.equal(
        isArcaMarkActiveAcrossRange(ds.getText(textId)!.marks, 8, 13, "core.bold"),
        false,
      );
      const toggledOn = await ds.toggleTextMark(textId, 8, 13, "core.bold");
      assert.equal(toggledOn, true);
      assert.equal(
        isArcaMarkActiveAcrossRange(ds.getText(textId)!.marks, 8, 13, "core.bold"),
        true,
      );
      await ds.closeUndoGroup();

      // 3. Split mid-block BEFORE emoji (UTF-16 offset 6 -> right after "Hello ")
      const changesBeforeSplit = env.committedChanges.length;
      const splitRes = await ds.splitBlock(created.blockId, 6);
      assert.equal(
        env.committedChanges.length,
        changesBeforeSplit + 1,
        "splitBlock MUST emit ONE single canonical ChangeBody when executeHostCommand is present",
      );
      assert.ok(splitRes.newBlockId);
      assert.ok(splitRes.newTextId);
      assert.equal(ds.getText(textId)?.visibleText, "Hello ");
      assert.equal(ds.getText(splitRes.newTextId!)?.visibleText, "🚀 world\uFFFC");
      // Tail bold mark re-offset from [8, 13) by -6 -> [2, 7)
      const tailBold = ds.getText(splitRes.newTextId!)?.marks.find((m) => m.key === "core.bold");
      assert.ok(tailBold, "Tail bold mark must be preserved on split");
      assert.equal(tailBold.start, 2);
      assert.equal(tailBold.end, 7);
      // Tail mention inline re-offset from 13 by -6 -> 7
      const tailMention = ds.getText(splitRes.newTextId!)?.inlines[0];
      assert.ok(tailMention, "Tail inline mention must be preserved on split");
      assert.equal(tailMention.index, 7);
      assert.equal(tailMention.kind, "core.mention");

      // Single Undo reverts ENTIRE split atomically!
      await ds.undo();
      assert.equal(ds.getRootChildren().length, 1);
      assert.equal(ds.getText(textId)?.visibleText, "Hello 🚀 world\uFFFC");
      assert.equal(ds.getText(textId)?.inlines.length, 1);
      assert.equal(ds.getText(textId)?.marks.some((m) => m.key === "core.bold"), true);

      // Single Redo restores split cleanly, then mergeWithPreviousBlock merges back in ONE ChangeBody & ONE undo!
      await ds.redo();
      assert.equal(ds.getRootChildren().length, 2);
      const secondBlockId = ds.getRootChildren()[1]!;
      const changesBeforeMerge = env.committedChanges.length;
      const mergeRes = await ds.mergeWithPreviousBlock(secondBlockId);
      assert.equal(mergeRes.action, "merged");
      assert.equal(mergeRes.targetBlockId, created.blockId);
      assert.equal(mergeRes.joinUtf16Offset, 6);
      assert.equal(
        env.committedChanges.length,
        changesBeforeMerge + 1,
        "mergeWithPreviousBlock MUST emit ONE single canonical ChangeBody",
      );
      assert.equal(ds.getRootChildren().length, 1);
      assert.equal(ds.getText(textId)?.visibleText, "Hello 🚀 world\uFFFC");
      assert.equal(ds.getText(textId)?.inlines[0]?.index, 13);
      assert.equal(ds.getText(textId)?.marks.find((m) => m.key === "core.bold")?.start, 8);

      // Single Undo reverts merge atomically!
      await ds.undo();
      assert.equal(ds.getRootChildren().length, 2);
      assert.equal(ds.getText(textId)?.visibleText, "Hello ");
      assert.equal(ds.getText(splitRes.newTextId!)?.visibleText, "🚀 world\uFFFC");

      // 4. convertBlock paragraph -> heading -> code-block (strips marks/inlines cleanly for plain policy)
      const hRes = await ds.convertBlock(created.blockId, { kind: "heading", level: 2 });
      assert.equal(hRes.replaced, true);
      assert.equal(ds.getBlock(hRes.blockId)?.typeId, "core.heading");
      assert.equal(ds.getText(hRes.textId!)?.visibleText, "Hello ");

      // Heading in-place level update
      const h3Res = await ds.convertBlock(hRes.blockId, { kind: "heading", level: 3 });
      assert.equal(h3Res.replaced, false);
      assert.equal(h3Res.blockId, hRes.blockId);

      // Convert rich block with marks & mention into code-block (plain text policy must not throw!)
      const codeRes = await ds.convertBlock(secondBlockId, { kind: "code-block", language: "ts" });
      assert.equal(ds.getBlock(codeRes.blockId)?.typeId, "core.code-block");
      assert.equal(ds.getText(codeRes.textId!)?.marks.length, 0);
      assert.equal(ds.getText(codeRes.textId!)?.inlines.length, 0);

      // 5. Table & Column CRUD + Move & Indent & Delete
      const table = await ds.createBlock({ kind: "table", rows: 2, columns: 2, headerRow: true });
      assert.equal(ds.getBlock(table.blockId)?.typeId, "core.table");
      assert.equal(ds.getSlotChildren(table.blockId, "rows").length, 2);
      assert.equal(ds.getSlotChildren(table.blockId, "columns").length, 2);

      const addedRow = await ds.addTableRow(table.blockId);
      assert.equal(ds.getSlotChildren(table.blockId, "rows").length, 3);
      assert.equal(addedRow.cellBlockIds.length, 2);

      const addedCol = await ds.addTableColumn(table.blockId);
      assert.equal(ds.getSlotChildren(table.blockId, "columns").length, 3);
      assert.equal(addedCol.cellBlockIds.length, 3);

      await ds.toggleTableHeaderRow(table.blockId, addedRow.rowId);
      await ds.deleteTableRow(table.blockId, addedRow.rowId);
      assert.equal(ds.getSlotChildren(table.blockId, "rows").length, 2);

      await ds.deleteTableColumn(table.blockId, addedCol.columnId);
      assert.equal(ds.getSlotChildren(table.blockId, "columns").length, 2);

      const colGroup = await ds.createBlock({ kind: "column-group", columnCount: 2 });
      assert.equal(ds.getSlotChildren(colGroup.blockId, "columns").length, 2);
      const extraCol = await ds.addColumn(colGroup.blockId);
      assert.equal(ds.getSlotChildren(colGroup.blockId, "columns").length, 3);
      await ds.deleteColumn(colGroup.blockId, extraCol.columnId);
      assert.equal(ds.getSlotChildren(colGroup.blockId, "columns").length, 2);

      // Create all remaining official block kinds cleanly
      const callout = await ds.createBlock({ kind: "callout", icon: "💡", variant: "info", text: "Note" });
      assert.equal(ds.getBlock(callout.blockId)?.typeId, "core.callout");
      assert.equal(ds.getText(callout.textId!)?.visibleText, "Note");

      const details = await ds.createBlock({ kind: "details", summaryText: "Summary", contentText: "Body" });
      assert.equal(ds.getBlock(details.blockId)?.typeId, "core.details");
      assert.equal(ds.getText(details.textId!)?.visibleText, "Summary");
      assert.equal(ds.getText(details.secondaryTextId!)?.visibleText, "Body");

      const quote = await ds.createBlock({ kind: "blockquote", text: "Quoted" });
      assert.equal(ds.getBlock(quote.blockId)?.typeId, "core.blockquote");

      const hr = await ds.createBlock({ kind: "horizontal-rule" });
      assert.equal(ds.getBlock(hr.blockId)?.typeId, "core.horizontal-rule");

      const eq = await ds.createBlock({ kind: "equation", tex: "E=mc^2" });
      assert.equal(ds.getText(eq.textId!)?.visibleText, "E=mc^2");

      const toc = await ds.createBlock({ kind: "toc" });
      assert.equal(ds.getBlock(toc.blockId)?.typeId, "core.toc");

      const fn = await ds.createBlock({ kind: "footnote-definition", identifier: "fn1", text: "Footnote" });
      assert.equal(ds.getBlock(fn.blockId)?.typeId, "core.footnote-definition");

      // Move & Delete & Indent
      const rootsBefore = [...ds.getRootChildren()];
      const lastId = rootsBefore[rootsBefore.length - 1]!;
      await ds.moveBlockByDelta(lastId, -1);
      const rootsAfterMove = ds.getRootChildren();
      assert.equal(rootsAfterMove[rootsAfterMove.length - 2], lastId);

      const listPara = await ds.createBlock({ kind: "bulleted-list", text: "Item" });
      assert.equal(await ds.indentBlock(listPara.blockId, 1), 1);
      assert.equal(await ds.indentBlock(listPara.blockId, -1), 0);
      assert.equal(await ds.indentBlock(listPara.blockId, -1), 0);

      const delRes = await ds.deleteBlock(listPara.blockId);
      assert.equal(delRes.deleted, true);
      assert.equal(ds.getRootChildren().includes(listPara.blockId), false);
    } finally {
      ds.dispose();
      env.free();
    }
  });

  test("ArcaThinBlockDataSource auto-rehydrates on reconnectCount increment and groups multi-step ops with shared undoGroup", async () => {
    const thin = createRuntimeBackedThinStore(runtimeIds(7101, 7102, 7103));
    const ds = createArcaThinBlockDataSource(thin.store);
    try {
      await ds.hydrate();
      const callsBefore = thin.rootChildrenCalls();

      // Simulate reconnect with remote edit missed while disconnected
      thin.simulateReconnect(() => {
        const res = thin.runtime.createParagraph(0);
        const tid = res.created.find((c) => c.kind === "text")!.idHex;
        thin.runtime.insertText(tid, 0, "Remote while offline");
      });

      // Allow async hydrate queue to drain
      await new Promise((r) => setTimeout(r, 25));
      assert.ok(
        thin.rootChildrenCalls() > callsBefore,
        "reconnectCount increment must trigger automatic re-hydration",
      );
      assert.equal(ds.getRootChildren().length, 1);
      const rootBlock = ds.getBlock(ds.getRootChildren()[0]!)!;
      const tid = (rootBlock.fields.get("text") as { kind: "ownedText"; textIdHex: string }).textIdHex;
      assert.equal(ds.getText(tid)?.visibleText, "Remote while offline");

      // Multi-step splitBlock on thin client passes a shared non-empty undoGroup
      thin.recordedUndoGroups.length = 0;
      const split = await ds.splitBlock(rootBlock.id, 6);
      assert.ok(split.newBlockId);
      assert.equal(ds.getRootChildren().length, 2);
      const usedGroups = thin.recordedUndoGroups.filter(
        (g): g is string => typeof g === "string" && g.length > 0,
      );
      assert.ok(usedGroups.length >= 2, "Thin multi-step split must tag steps with undoGroup");
      assert.equal(
        new Set(usedGroups).size,
        1,
        "All steps of thin splitBlock must share ONE undoGroup",
      );
    } finally {
      ds.dispose();
      thin.free();
    }
  });

  test("ArcaInMemoryBlockDataSource implements all atomic rich-text and block commands", async () => {
    const ds = new ArcaInMemoryBlockDataSource();
    try {
      const p1 = await ds.createBlock({ kind: "paragraph", text: "Alpha Beta" });
      assert.ok(p1.textId);
      await ds.setTextMark(p1.textId!, 6, 10, "core.italic", Cbor.bool(true));
      await ds.insertTextInline(p1.textId!, 10, "core.date", dateValue("2026-12-04"));
      await ds.insertTextInline(p1.textId!, 11, "core.inline-equation", inlineEquationValue("x^2"));
      await ds.insertTextInline(p1.textId!, 12, "core.footnote-reference", footnoteReferenceValue("n1"));

      const split = await ds.splitBlock(p1.blockId, 6);
      assert.equal(ds.getText(p1.textId!)?.visibleText, "Alpha ");
      assert.equal(ds.getText(split.newTextId!)?.visibleText, "Beta\uFFFC\uFFFC\uFFFC");
      assert.equal(ds.getText(split.newTextId!)?.marks[0]?.start, 0);
      assert.equal(ds.getText(split.newTextId!)?.marks[0]?.end, 4);
      assert.equal(ds.getText(split.newTextId!)?.inlines.length, 3);

      const merged = await ds.mergeWithPreviousBlock(split.newBlockId!);
      assert.equal(merged.action, "merged");
      assert.equal(ds.getText(p1.textId!)?.visibleText, "Alpha Beta\uFFFC\uFFFC\uFFFC");
      assert.equal(ds.getText(p1.textId!)?.inlines.length, 3);
    } finally {
      ds.dispose();
    }
  });
});

describe("E3 DOM <-> UTF-16 <-> Scalar Engine & Headless contenteditable Editor", () => {
  test("maps DOM selection accurately across nested marks, emoji surrogate pairs, inline U+FFFC atoms, and empty sentinel", () => {
    const root = document.createElement("span");
    root.setAttribute("contenteditable", "true");
    root.innerHTML =
      '<strong>Hi 🚀</strong> <span contenteditable="false" data-arca-inline-atom="true" data-arca-inline-scalar="6">@Ada</span><em>!</em>';
    document.body.appendChild(root);
    try {
      // Canonical text: "Hi 🚀 \uFFFC!" -> UTF-16 length: H(1) i(1) ' '(1) 🚀(2) ' '(1) \uFFFC(1) !(1) = 8
      assert.equal(extractCanonicalTextFromDom(root), "Hi 🚀 \uFFFC!");
      for (let off = 0; off <= 8; off += 1) {
        // Skip middle of surrogate pair (offset 4)
        if (off === 4) continue;
        const pt = utf16OffsetToDomPoint(root, off);
        const back = domPointToUtf16Offset(root, pt.node, pt.offset);
        assert.equal(back, off, `Round-trip failed for UTF-16 offset ${off}`);
      }

      // Empty sentinel <br> maps to empty string and offset 0
      const emptyRoot = document.createElement("span");
      emptyRoot.innerHTML = '<br data-arca-empty-sentinel="true" />';
      assert.equal(extractCanonicalTextFromDom(emptyRoot), "");
      const pt0 = utf16OffsetToDomPoint(emptyRoot, 0);
      assert.equal(domPointToUtf16Offset(emptyRoot, pt0.node, pt0.offset), 0);
    } finally {
      root.remove();
    }
  });

  test("renders ZERO <textarea> in editable ArcaDocumentView, preserves 0 sibling re-renders, and supports shortcuts, pending marks, triggers, paste, and lock guard", async () => {
    const env = createAtomicEmbeddedRuntimeStore(runtimeIds(7201, 7202, 7203));
    const ds = createArcaEmbeddedBlockDataSource(env.store);
    const pA = await ds.createBlock({ kind: "paragraph", text: "Alpha" });
    const pB = await ds.createBlock({ kind: "paragraph", text: "Beta" });

    let blockBRenders = 0;
    const baseRegistry = ArcaBlockRendererRegistry.standard.clone();
    const origPara = baseRegistry.resolve("core.paragraph", 1);
    baseRegistry.register(
      "core.paragraph",
      (ctx) => {
        if (ctx.blockId === pB.blockId) {
          blockBRenders += 1;
        }
        return origPara(ctx);
      },
      1,
    );

    const selectionEvents: Array<ArcaEditorSelectionState | null> = [];
    let latestSlash: ArcaSlashTriggerEvent | null = null;
    let latestMention: ArcaMentionTriggerEvent | null = null;
    let pastedFiles: readonly File[] = [];
    let pastedUrls: string[] = [];
    const lockedBlocks = new Set<string>([pB.blockId]);

    const actions: ArcaBlockActions = {
      onSelectionChange: (sel) => selectionEvents.push(sel),
      onSlashTrigger: (t) => {
        latestSlash = t;
      },
      onMentionTrigger: (t) => {
        latestMention = t;
      },
      onPasteFiles: (files) => {
        pastedFiles = files;
        return true;
      },
      onPasteUrl: (url) => {
        pastedUrls.push(url);
        return false; // Let default auto-link run!
      },
      onBeforeBlockDelete: (blockId) => !lockedBlocks.has(blockId),
    };

    const controller = new ArcaEditorController();
    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          createElement(ArcaDocumentView, {
            dataSource: ds,
            registry: baseRegistry,
            isEditable: true,
            actions,
            controller,
          }),
        );
      });

      assert.equal(
        mounted.container.querySelectorAll("textarea").length,
        0,
        "Editable ArcaDocumentView MUST render ZERO <textarea> elements",
      );
      const editors = mounted.container.querySelectorAll<HTMLElement>(
        '[data-arca-rich-editor="true"]',
      );
      assert.equal(editors.length, 2);
      assert.equal(editors[0]!.getAttribute("contenteditable"), "true");
      assert.equal(editors[0]!.getAttribute("role"), "textbox");
      assert.equal(blockBRenders, 1);

      // 1. Mod+B on range [0, 5) toggles bold with 0 re-renders of block B!
      const editorA = editors[0]!;
      await act(async () => {
        editorA.focus();
        setDomSelection(editorA, 0, 5);
        editorA.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "b",
            ctrlKey: true,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.equal(ds.getText(pA.textId!)?.marks.some((m) => m.key === "core.bold"), true);
      assert.ok(editorA.querySelector("strong"), "Bold mark must render <strong> inside contenteditable");
      assert.equal(blockBRenders, 1, "Sibling block B must have 0 re-renders when formatting block A");

      // 2. Collapsed pendingMarks: Mod+I at end then beforeinput insertText applies italic!
      await act(async () => {
        setDomSelection(editorA, 5, 5);
        editorA.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "i",
            ctrlKey: true,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.equal(
        selectionEvents[selectionEvents.length - 1]?.activeMarks.italic,
        true,
        "Pending italic mark must reflect immediately in onSelectionChange",
      );
      await act(async () => {
        editorA.dispatchEvent(
          new InputEvent("beforeinput", {
            inputType: "insertText",
            data: "!",
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.equal(ds.getText(pA.textId!)?.visibleText, "Alpha!");
      assert.equal(ds.getText(pA.textId!)?.marks.some((m) => m.key === "core.italic"), true);
      assert.equal(blockBRenders, 1, "Sibling block B must still have 0 re-renders");

      // 3. @ mention trigger + insertMention
      await act(async () => {
        setDomSelection(editorA, 6, 6);
        editorA.dispatchEvent(
          new InputEvent("beforeinput", {
            inputType: "insertText",
            data: " @ad",
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.ok(latestMention, "Typing ' @ad' must invoke onMentionTrigger");
      assert.equal((latestMention as ArcaMentionTriggerEvent).query, "ad");
      await act(async () => {
        await (latestMention as ArcaMentionTriggerEvent).insertMention("user:ada", "Ada");
      });
      assert.equal(ds.getText(pA.textId!)?.inlines.length, 1);
      assert.equal(latestMention, null, "Mention trigger must dismiss after insertion");

      // 4. / slash trigger + replaceTriggerWithBlock
      let pSlash!: Awaited<ReturnType<typeof ds.createBlock>>;
      await act(async () => {
        pSlash = await ds.createBlock({ kind: "paragraph", text: "" });
      });
      const slashEditor = mounted.container.querySelector<HTMLElement>(
        `[data-arca-text-id="${pSlash.textId}"]`,
      )!;
      await act(async () => {
        slashEditor.focus();
        setDomSelection(slashEditor, 0, 0);
        slashEditor.dispatchEvent(
          new InputEvent("beforeinput", {
            inputType: "insertText",
            data: "/call",
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.ok(latestSlash, "Typing '/call' must invoke onSlashTrigger");
      assert.equal((latestSlash as ArcaSlashTriggerEvent).query, "call");
      await act(async () => {
        await (latestSlash as ArcaSlashTriggerEvent).replaceTriggerWithBlock({
          kind: "callout",
          icon: "🔥",
          variant: "warning",
        });
      });
      assert.ok(
        mounted.container.querySelector('[data-arca-callout="true"]'),
        "Slash command must create a callout block",
      );

      // 5. Locked block B cannot be deleted via Backspace at offset 0!
      const editorB = mounted.container.querySelector<HTMLElement>(
        `[data-arca-text-id="${pB.textId}"]`,
      )!;
      await act(async () => {
        editorB.focus();
        setDomSelection(editorB, 0, 0);
        editorB.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Backspace",
            bubbles: true,
            cancelable: true,
          }),
        );
      });
      assert.ok(
        ds.getBlock(pB.blockId),
        "onBeforeBlockDelete returning false MUST protect locked block B from Backspace merge/delete",
      );
      assert.equal(ds.getText(pB.textId!)?.visibleText, "Beta");

      // 6. Paste URL over selection auto-links; paste File invokes onPasteFiles
      await act(async () => {
        editorB.focus();
        setDomSelection(editorB, 0, 4);
        const pasteEvt = new Event("paste", { bubbles: true, cancelable: true }) as Event & {
          clipboardData: unknown;
        };
        pasteEvt.clipboardData = {
          files: [],
          items: [],
          getData(type: string) {
            return type === "text/plain" ? "https://arca9.dev/docs" : "";
          },
        };
        editorB.dispatchEvent(pasteEvt);
      });
      assert.deepEqual(pastedUrls, ["https://arca9.dev/docs"]);
      assert.equal(
        ds.getText(pB.textId!)?.marks.some((m) => m.key === "core.link"),
        true,
        "Pasting https URL over selected text must auto-link",
      );

      await act(async () => {
        const fakeFile = new File(["png"], "shot.png", { type: "image/png" });
        const filePasteEvt = new Event("paste", { bubbles: true, cancelable: true }) as Event & {
          clipboardData: unknown;
        };
        filePasteEvt.clipboardData = {
          files: [fakeFile],
          items: [],
          getData: () => "",
        };
        editorB.dispatchEvent(filePasteEvt);
      });
      assert.equal(pastedFiles.length, 1);
      assert.equal(pastedFiles[0]!.name, "shot.png");

      // 7. Fixed pending mark (Mod+E -> core.code) stays active across consecutive typed chars until toggled off
      let pCode!: Awaited<ReturnType<typeof ds.createBlock>>;
      await act(async () => {
        pCode = await ds.createBlock({ kind: "paragraph", text: "Hi " });
      });
      const editorCode = mounted.container.querySelector<HTMLElement>(
        `[data-arca-text-id="${pCode.textId}"]`,
      )!;
      await act(async () => {
        editorCode.focus();
        setDomSelection(editorCode, 3, 3);
        editorCode.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "e",
            ctrlKey: true,
            bubbles: true,
            cancelable: true,
          }),
        );
        for (const ch of ["f", "o", "o"]) {
          const bi = new Event("beforeinput", {
            bubbles: true,
            cancelable: true,
          }) as Event & { inputType: string; data: string };
          bi.inputType = "insertText";
          bi.data = ch;
          editorCode.dispatchEvent(bi);
        }
        // Toggle core.code off and type "!"
        editorCode.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "e",
            ctrlKey: true,
            bubbles: true,
            cancelable: true,
          }),
        );
        const biTail = new Event("beforeinput", {
          bubbles: true,
          cancelable: true,
        }) as Event & { inputType: string; data: string };
        biTail.inputType = "insertText";
        biTail.data = "!";
        editorCode.dispatchEvent(biTail);
      });
      const codeSnap = ds.getText(pCode.textId!)!;
      assert.equal(codeSnap.visibleText, "Hi foo!");
      assert.equal(
        isArcaMarkActiveAcrossRange(codeSnap.marks, 3, 6, "core.code"),
        true,
        "All 3 consecutively typed chars after Mod+E must receive core.code",
      );
      assert.equal(
        isArcaMarkActiveAcrossRange(codeSnap.marks, 6, 7, "core.code"),
        false,
        "Char typed after toggling Mod+E off must not receive core.code",
      );

      // 8. Local sync edit followed by remote prefix insert must remap caret accurately (no stuck isLocalEditPendingRef)
      let pRemote!: Awaited<ReturnType<typeof ds.createBlock>>;
      await act(async () => {
        pRemote = await ds.createBlock({ kind: "paragraph", text: "Hello" });
      });
      const editorRemote = mounted.container.querySelector<HTMLElement>(
        `[data-arca-text-id="${pRemote.textId}"]`,
      )!;
      await act(async () => {
        editorRemote.focus();
        setDomSelection(editorRemote, 5, 5);
        const bi = new Event("beforeinput", {
          bubbles: true,
          cancelable: true,
        }) as Event & { inputType: string; data: string };
        bi.inputType = "insertText";
        bi.data = "!";
        editorRemote.dispatchEvent(bi);
      });
      assert.equal(ds.getText(pRemote.textId!)?.visibleText, "Hello!");
      await act(async () => {
        await new Promise((r) => setTimeout(r, 20));
      });
      // Remote peer inserts "PRE-" at offset 0 -> caret must remap from 6 -> 10 ("PRE-Hello!|")
      await act(async () => {
        env.store.replaceUtf16Range(pRemote.textId!, 0, 0, "PRE-");
      });
      assert.equal(ds.getText(pRemote.textId!)?.visibleText, "PRE-Hello!");
      const remappedDomSel = window.getSelection()!;
      assert.ok(remappedDomSel.anchorNode, "DOM selection must remain anchored after remote prefix insert");
      assert.equal(
        domPointToUtf16Offset(
          editorRemote,
          remappedDomSel.anchorNode,
          remappedDomSel.anchorOffset,
        ),
        10,
        "Caret at offset 6 after local sync edit must remap to offset 10 after remote prefix insert 'PRE-'",
      );
    } finally {
      await mounted.unmount();
      ds.dispose();
      env.free();
    }
  });

  test("serializes sync mutations with open executeHostCommand transactions, pending-mark edits, and thin undoGroups (0 StaleTransaction)", async () => {
    // 1. Embedded with executeHostCommand: splitBlock + mid-flight replaceTextUtf16Range + undo MUST NOT throw StaleTransaction
    const env = createAtomicEmbeddedRuntimeStore(runtimeIds(7401, 7402, 7403));
    const ds = createArcaEmbeddedBlockDataSource(env.store);
    try {
      const p = await ds.createBlock({ kind: "paragraph", text: "Hello world" });
      await ds.closeUndoGroup();

      const splitPromise = ds.splitBlock(p.blockId, 5);
      // Fire sync-path edits across multiple microtasks right while splitBlock's executeHostCommand tx is open
      const editPromise = Promise.resolve()
        .then(() => Promise.resolve())
        .then(() => ds.replaceTextUtf16Range(p.textId!, 0, 0, "X"));
      const undoPromise = Promise.resolve()
        .then(() => Promise.resolve())
        .then(() => ds.undo());

      const [splitRes] = await Promise.all([splitPromise, editPromise, undoPromise]);
      assert.ok(splitRes.newBlockId);
      assert.ok(splitRes.newTextId);
      // splitBlock committed ("Hello" / " world"), then "X" inserted at 0 -> "XHello", then undo reverted "X" -> "Hello"!
      assert.equal(ds.getRootChildren().length, 2);
      assert.equal(ds.getText(p.textId!)?.visibleText, "Hello");
      assert.equal(ds.getText(splitRes.newTextId!)?.visibleText, " world");

      // 2. Pending-mark FIFO ordering: replaceTextUtf16RangeWithMarks(" ", [bold]) immediately followed by replaceTextUtf16Range("P")
      const p2 = await ds.createBlock({ kind: "paragraph", text: "Hello" });
      await ds.closeUndoGroup();
      const markEdit = ds.replaceTextUtf16RangeWithMarks(
        p2.textId!,
        5,
        0,
        " ",
        [{ key: "core.bold", value: Cbor.bool(true) }],
      );
      const plainEdit = ds.replaceTextUtf16Range(p2.textId!, 6, 0, "P");
      await Promise.all([markEdit, plainEdit]);

      const snap2 = ds.getText(p2.textId!)!;
      assert.equal(
        snap2.visibleText,
        "Hello P",
        "replaceTextUtf16Range must serialize behind replaceTextUtf16RangeWithMarks in strict FIFO order",
      );
      assert.equal(
        isArcaMarkActiveAcrossRange(snap2.marks, 5, 7, "core.bold"),
        true,
        "Expanding bold mark from first op must cover ' P' ([5, 7))",
      );

      // 3. Empty-step atomic tx guard: toggling/clearing a no-op or 0-step op never throws EmptyOperations
      await ds.clearTextMark(p2.textId!, 0, 0, "core.bold");
      await ds.setTextMark(p2.textId!, 2, 2, "core.bold", Cbor.bool(true));
      assert.equal(ds.getText(p2.textId!)?.visibleText, "Hello P");
    } finally {
      ds.dispose();
      env.free();
    }

    // 4. Thin data source: replaceTextUtf16Range / setBlockField serialize strictly after splitBlock's undoGroup
    const thin = createRuntimeBackedThinStore(runtimeIds(7501, 7502, 7503));
    const thinDs = createArcaThinBlockDataSource(thin.store);
    try {
      await thinDs.hydrate();
      const created = await thinDs.createBlock({ kind: "paragraph", text: "AlphaBeta" });
      thin.recordedUndoGroups.length = 0;

      const thinSplit = thinDs.splitBlock(created.blockId, 5);
      const thinField = thinDs.setBlockField(
        created.blockId,
        "text_align",
        null,
        Cbor.text("center"),
      );
      const thinText = thinDs.replaceTextUtf16Range(created.textId!, 0, 0, "!");
      const [thinSplitRes] = await Promise.all([thinSplit, thinField, thinText]);

      assert.equal(thinDs.getText(created.textId!)?.visibleText, "!Alpha");
      assert.equal(thinDs.getText(thinSplitRes.newTextId!)?.visibleText, "Beta");
      // All non-undefined undoGroup entries from splitBlock must appear contiguously BEFORE the ungrouped setField/insertText ops!
      const groups = thin.recordedUndoGroups;
      const firstGroup = groups.find((g) => g !== undefined);
      assert.ok(firstGroup, "splitBlock must tag its commands with a shared undoGroup");
      const lastIndexOfGroup = groups.lastIndexOf(firstGroup);
      for (let i = 0; i <= lastIndexOfGroup; i += 1) {
        assert.equal(
          groups[i],
          firstGroup,
          "Ungrouped setBlockField / replaceTextUtf16Range must not interleave mid-way through splitBlock undoGroup",
        );
      }
    } finally {
      thinDs.dispose();
      thin.free();
    }
  });

  test("dist/blocks.bundle.mjs and dist/blocks/*.mjs stay 100% WASM-free, Node-free, and test-artifact-free", () => {
    const distDir = join(__dirname, "..", "dist");
    const blocksDistDir = join(distDir, "blocks");
    const distEntries = readdirSync(distDir);
    assert.equal(
      distEntries.some((f) => f.includes(".test.")),
      false,
      "dist/ must contain zero *.test.* files",
    );
    const blocksFiles = [
      join(distDir, "blocks.bundle.mjs"),
      ...readdirSync(blocksDistDir)
        .filter((f) => f.endsWith(".mjs"))
        .map((f) => join(blocksDistDir, f)),
    ];
    assert.ok(blocksFiles.length > 0);
    for (const filePath of blocksFiles) {
      const code = readFileSync(filePath, "utf8");
      assert.doesNotMatch(
        code,
        /\brequire\s*\(|['"]node:|WebAssembly|collab_wasm|WasmRuntime|\.wasm\b/,
        `${filePath} must remain 100% WASM-free and Node-free`,
      );
    }
  });
});

describe("Combined E1+E2+E3 Integration: live ArcaReactStore & ArcaThinReactStore", () => {
  test("live ArcaReactStore.executeHostCommand + ArcaEmbeddedBlockDataSource commits single-ChangeBody atomic split/merge/convert/undo with two-replica convergence", async () => {
    const storeA = ArcaReactStore.create(runtimeIds(7601, 7602, 7603));
    const storeB = ArcaReactStore.create(runtimeIds(7601, 7602, 7604));
    const outbound: Uint8Array[] = [];
    const unsubOutbound = storeA.subscribeOutboundChanges((changeBytes) => {
      outbound.push(changeBytes);
    });
    const ds = createArcaEmbeddedBlockDataSource(storeA);

    const syncToB = () => {
      const pending = storeA.drainOutboundChanges();
      for (const bytes of pending) {
        storeB.applyChange(bytes);
      }
      assert.equal(
        storeB.stateHashHex(),
        storeA.stateHashHex(),
        "Replica B must converge bit-for-bit with live ArcaReactStore A",
      );
    };

    try {
      // 1. Create a rich paragraph (text + inline mention + bold mark)
      const created = await ds.createBlock({ kind: "paragraph", text: "Hello 🚀 world" });
      assert.ok(created.textId);
      const textId = created.textId!;
      await ds.insertTextInline(textId, 13, "core.mention", mentionValue("user:ada", "Ada"));
      await ds.setTextMark(textId, 8, 13, "core.bold", Cbor.bool(true));
      await ds.closeUndoGroup();
      syncToB();

      // 2. Atomic splitBlock via live ArcaReactStore.executeHostCommand -> EXACTLY 1 ChangeBody & 1 undo step
      const countBeforeSplit = outbound.length;
      const split = await ds.splitBlock(created.blockId, 6);
      assert.equal(
        outbound.length,
        countBeforeSplit + 1,
        "live ArcaReactStore splitBlock must emit ONE canonical ChangeBody",
      );
      assert.ok(split.newBlockId && split.newTextId);
      assert.equal(ds.getText(textId)?.visibleText, "Hello ");
      assert.equal(ds.getText(split.newTextId!)?.visibleText, "🚀 world\uFFFC");
      assert.equal(ds.getText(split.newTextId!)?.inlines[0]?.index, 7);
      assert.equal(
        ds.getText(split.newTextId!)?.marks.find((m) => m.key === "core.bold")?.start,
        2,
      );
      syncToB();

      await ds.undo();
      assert.equal(ds.getRootChildren().length, 1);
      assert.equal(ds.getText(textId)?.visibleText, "Hello 🚀 world\uFFFC");
      assert.equal(ds.getText(textId)?.inlines.length, 1);
      syncToB();

      // 3. Redo split -> atomic mergeWithPreviousBlock -> EXACTLY 1 ChangeBody & 1 undo step
      await ds.redo();
      assert.equal(ds.getRootChildren().length, 2);
      const secondBlockId = ds.getRootChildren()[1]!;
      syncToB();

      const countBeforeMerge = outbound.length;
      const merge = await ds.mergeWithPreviousBlock(secondBlockId);
      assert.equal(merge.action, "merged");
      assert.equal(
        outbound.length,
        countBeforeMerge + 1,
        "live ArcaReactStore mergeWithPreviousBlock must emit ONE canonical ChangeBody",
      );
      assert.equal(ds.getRootChildren().length, 1);
      assert.equal(ds.getText(textId)?.visibleText, "Hello 🚀 world\uFFFC");
      syncToB();

      await ds.undo();
      assert.equal(ds.getRootChildren().length, 2);
      assert.equal(ds.getText(textId)?.visibleText, "Hello ");
      assert.equal(ds.getText(split.newTextId!)?.visibleText, "🚀 world\uFFFC");
      syncToB();

      // 4. Atomic convertBlock (paragraph -> heading level 2) -> EXACTLY 1 ChangeBody & 1 undo step
      const countBeforeConvert = outbound.length;
      const converted = await ds.convertBlock(created.blockId, { kind: "heading", level: 2 });
      assert.equal(converted.replaced, true);
      assert.equal(
        outbound.length,
        countBeforeConvert + 1,
        "live ArcaReactStore convertBlock must emit ONE canonical ChangeBody",
      );
      assert.equal(ds.getBlock(converted.blockId)?.typeId, "core.heading");
      assert.equal(ds.getText(converted.textId!)?.visibleText, "Hello ");
      syncToB();

      await ds.undo();
      assert.equal(ds.getBlock(created.blockId)?.typeId, "core.paragraph");
      assert.equal(ds.getText(textId)?.visibleText, "Hello ");
      syncToB();
    } finally {
      unsubOutbound();
      ds.dispose();
      storeA.free();
      storeB.free();
    }
  });

  test("live ArcaThinReactStore reconnectCount increment auto-rehydrates ArcaThinBlockDataSource across socket drop and proactive refreshAndReconnect", async () => {
    type Listener = (event: unknown) => void;
    class RuntimeBackedMockWs implements WebSocketLike {
      binaryType = "arraybuffer";
      readyState = 0;
      private readonly listeners = {
        open: new Set<Listener>(),
        message: new Set<Listener>(),
        error: new Set<Listener>(),
        close: new Set<Listener>(),
      };

      constructor(
        private readonly onSend: (frame: ArcaWireFrame, sock: RuntimeBackedMockWs) => void,
      ) {}

      addEventListener(type: "open" | "message" | "error" | "close", fn: Listener): void {
        this.listeners[type].add(fn);
      }

      removeEventListener(type: "open" | "message" | "error" | "close", fn: Listener): void {
        this.listeners[type].delete(fn);
      }

      send(data: Uint8Array | ArrayBuffer): void {
        const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
        this.onSend(decodeWireFrame(bytes), this);
      }

      open(): void {
        this.readyState = 1;
        for (const fn of [...this.listeners.open]) {
          fn({});
        }
      }

      close(): void {
        if (this.readyState === 3) {
          return;
        }
        this.readyState = 3;
        for (const fn of [...this.listeners.close]) {
          fn({});
        }
      }

      deliver(frame: ArcaWireFrame): void {
        const encoded = encodeWireFrame(frame);
        for (const fn of [...this.listeners.message]) {
          fn({ data: encoded });
        }
      }
    }

    const waitUntil = async (predicate: () => boolean, label: string, timeoutMs = 2000) => {
      const start = Date.now();
      while (!predicate()) {
        if (Date.now() - start > timeoutMs) {
          throw new Error(`Timed out waiting for: ${label}`);
        }
        await new Promise((r) => setTimeout(r, 10));
      }
    };

    const documentIdHex = idHex(0x7701);
    const scopeIdHex = idHex(0x7702);
    const backingRuntime = ArcaRuntime.create({
      documentIdHex,
      scopeIdHex,
      actorIdHex: idHex(0x7703),
    });

    const addServerParagraph = (text: string) => {
      const idx = backingRuntime.readChildren({ kind: "scopeRoot" }).length;
      const res = backingRuntime.createParagraph(idx);
      const tid = res.created.find((c) => c.kind === "text")!.idHex;
      backingRuntime.insertText(tid, 0, text);
    };
    addServerParagraph("Before disconnect");

    const scheduled: Array<{ readonly fn: () => void; cancelled: boolean }> = [];
    const retryScheduler: ArcaRetryScheduler = (retry) => {
      const entry = { fn: retry, cancelled: false };
      scheduled.push(entry);
      return () => {
        entry.cancelled = true;
      };
    };

    let socketIndex = 0;
    let ticketCalls = 0;
    const sockets: RuntimeBackedMockWs[] = [];

    const thinStore = ArcaThinReactStore.create({
      documentIdHex,
      scopeIdHex,
      autoReconnect: true,
      reconnectBaseDelayMs: 20,
      reconnectMaxDelayMs: 100,
      maxReconnectAttempts: 5,
      retryScheduler,
      ticket: async () => {
        ticketCalls += 1;
        return `thin.blocks.v${ticketCalls}`;
      },
      webSocketFactory: () => {
        const idx = (socketIndex += 1);
        const actorHex = idHex(0x7800 + idx);
        const sock = new RuntimeBackedMockWs((frame, s) => {
          if (frame.payload.kind === "clientOpen") {
            queueMicrotask(() =>
              s.deliver({
                protocolVersion: WIRE_PROTOCOL_VERSION,
                frameType: ArcaWireFrameType.ServerOpen,
                sessionIdHex: actorHex,
                documentIdHex,
                scopeIdHex,
                requestId: frame.requestId,
                payload: {
                  kind: "serverOpen",
                  maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
                  presence: true,
                  stateHashHex: backingRuntime.stateHashHex(),
                  registryKeysBytes: backingRuntime.registryKeysBytes(),
                },
                checksum: null,
              }),
            );
          } else if (frame.payload.kind === "readRequest") {
            const req = frame.payload.request;
            const viewBytes =
              req.kind === "query"
                ? backingRuntime.readBytes(req.queryBytes)
                : backingRuntime.registryKeysBytes();
            queueMicrotask(() =>
              s.deliver({
                protocolVersion: WIRE_PROTOCOL_VERSION,
                frameType: ArcaWireFrameType.ReadResponse,
                sessionIdHex: actorHex,
                documentIdHex,
                scopeIdHex,
                requestId: frame.requestId,
                payload: {
                  kind: "readResponse",
                  stateHashHex: backingRuntime.stateHashHex(),
                  viewBytes,
                },
                checksum: null,
              }),
            );
          }
        });
        sockets.push(sock);
        queueMicrotask(() => sock.open());
        return sock;
      },
    });

    const ds = createArcaThinBlockDataSource(thinStore, { autoHydrateOnConnect: true });
    const readAllTexts = () =>
      ds.getRootChildren().map((bid) => {
        const blk = ds.getBlock(bid);
        const tf = blk?.fields.get("text");
        return tf?.kind === "ownedText" ? (ds.getText(tf.textIdHex)?.visibleText ?? "") : "";
      });

    try {
      ds.attach();
      await thinStore.connect("ws://mock.thin-blocks-reconnect");
      await waitUntil(
        () => ds.getRootChildren().length === 1 && readAllTexts()[0] === "Before disconnect",
        "initial auto-hydrate on connect",
      );
      assert.equal(thinStore.getSnapshot().reconnectCount, 0);

      // Simulate unexpected socket drop + offline server-side edit
      sockets[0]!.close();
      addServerParagraph("Added while offline");

      assert.equal(scheduled.length, 1);
      const nextRetry = scheduled.shift()!;
      nextRetry.cancelled = true;
      nextRetry.fn();

      await waitUntil(
        () =>
          thinStore.getSnapshot().status === "connected" &&
          thinStore.getSnapshot().reconnectCount === 1 &&
          ds.getRootChildren().length === 2,
        "auto-rehydrate after unexpected socket drop reconnect (reconnectCount === 1)",
      );
      assert.deepEqual(readAllTexts(), ["Before disconnect", "Added while offline"]);

      // Proactive refreshAndReconnect with another offline edit -> reconnectCount === 2 auto-rehydrates
      addServerParagraph("After proactive refresh");
      await thinStore.refreshAndReconnect();
      await waitUntil(
        () =>
          thinStore.getSnapshot().reconnectCount === 2 &&
          ds.getRootChildren().length === 3,
        "auto-rehydrate after proactive refreshAndReconnect (reconnectCount === 2)",
      );
      assert.deepEqual(readAllTexts(), [
        "Before disconnect",
        "Added while offline",
        "After proactive refresh",
      ]);
      assert.equal(ticketCalls, 3);
    } finally {
      ds.dispose();
      thinStore.dispose();
      backingRuntime.free();
    }
  });
});
