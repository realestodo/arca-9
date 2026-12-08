import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHmac } from "node:crypto";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import test, { describe } from "node:test";
import { pathToFileURL } from "node:url";

import { JSDOM } from "jsdom";
import React, { act } from "react";
import { createRoot, type Root } from "react-dom/client";

import {
  decodeCborRoot,
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeEffectiveRegistryView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeScopePolicyView,
  decodeTextView,
  preconditionSubtreeHashEquals,
  resolveDefinition,
} from "@arca9/collab";
import {
  ArcaUndoCheckpointInvalidError,
  createArcaEmbeddedBlockDataSource,
  createArcaThinBlockDataSource,
} from "./blocks";
import {
  ArcaCollaborativeEditor,
  ArcaDocumentSession,
  ArcaReactStore,
  ArcaRelaySyncSession,
  ArcaRuntime,
  ArcaRuntimeProvider,
  ArcaTableView,
  ArcaText,
  computeChangeIdHex,
  computeUtf16ReplacementDiff,
  isArcaError,
  mentionValue,
  runReactConnectorConformanceSuite,
  useArcaChartProjection,
  useArcaCommentRange,
  useArcaPatchStream,
  useArcaRelaySync,
  useArcaRootChildren,
  useArcaSelectionAnchors,
  useArcaSnapshot,
  useArcaTableProjection,
  useArcaText,
  useArcaTextBlockOrder,
  ArcaThinDocumentProvider,
  ArcaThinReactStore,
  ArcaWireFrameType,
  ARCANINE_ROOM_TICKET_PERMISSIONS,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  Cbor,
  DEFAULT_MAX_FRAME_BYTES,
  WIRE_PROTOCOL_VERSION,
  attachToScopeRootStep,
  blockNeighbors,
  buildArcaWebSocketProtocols,
  createParagraphStep,
  decodeWireFrame,
  encodeCborValue,
  encodeHostStep,
  encodeWireFrame,
  hexToFixedBytes,
  useArcaThinChildren,
  useArcaThinComponent,
  useArcaThinSnapshot,
  useArcaThinStore,
  useArcaThinText,
  exportThinClientToPlateDocument,
  flattenClassicPlateLists,
  importPlateDocumentToThinClient,
  manifestJsonToCborValue,
  nestClassicPlateLists,
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  decodeSuccessorReapplyPlan,
  encodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  type ArcaPatchStreamEvent,
  type ArcaRelaySyncSnapshot,
  type ArcaRetryScheduler,
  type ArcaSelectionAnchorsHookResult,
  type ArcaSnapshot,
  type ArcaThinReactStoreSnapshot,
  type ArcaWireFrame,
  type CborValue,
  type ChartProjectionSnapshot,
  type ConformanceVectorBundle,
  type ConnectorVectorDigest,
  type PlateElement,
  type ScalarRange,
  type WebSocketLike,
} from "./index";

(
  globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const dom = new JSDOM("<!doctype html><html><body></body></html>");
const globals = globalThis as typeof globalThis & {
  document: Document;
  HTMLElement: typeof HTMLElement;
  HTMLTextAreaElement: typeof HTMLTextAreaElement;
  window: Window & typeof globalThis;
};
globals.window = dom.window as unknown as Window & typeof globalThis;
globals.document = dom.window.document;
globals.HTMLElement = dom.window.HTMLElement;
globals.HTMLTextAreaElement = dom.window.HTMLTextAreaElement;

test("renders local text edits from the shared runtime", async () => {
  const store = ArcaReactStore.create(runtimeIds(1, 2, 3));
  // A text exists only after a host command created it (ADR-0022 decision 2.3, RT1).
  const textIdHex = store.createRootText().created[0]!.idHex;
  const mounted = mount();

  try {
    await act(async () => {
      mounted.root.render(
        <ArcaRuntimeProvider store={store}>
          <ArcaText textIdHex={textIdHex} />
        </ArcaRuntimeProvider>,
      );
    });

    assert.equal(mounted.container.textContent, "");

    await act(async () => {
      store.insertText(textIdHex, 0, "hello react");
    });

    assert.equal(mounted.container.textContent, "hello react");
  } finally {
    await act(async () => {
      mounted.root.unmount();
    });
    store.free();
  }
});

test("RM7a: ArcaReactStore session undo/redo (native-abi 1.2) re-renders deletions and redo", async () => {
  const store = ArcaReactStore.create(runtimeIds(0x31, 0x32, 0x33));
  const textIdHex = store.createRootText().created[0]!.idHex;
  const mounted = mount();

  try {
    await act(async () => {
      mounted.root.render(
        <ArcaRuntimeProvider store={store}>
          <ArcaText textIdHex={textIdHex} />
        </ArcaRuntimeProvider>,
      );
    });
    assert.equal(store.canUndo(), false);
    assert.equal(store.canRedo(), false);

    await act(async () => {
      store.closeUndoGroup();
      store.insertText(textIdHex, 0, "hello react");
      store.closeUndoGroup();
      store.deleteText(textIdHex, 0, 6);
    });
    assert.equal(store.canUndo(), true);
    assert.equal(mounted.container.textContent, "react");

    await act(async () => {
      assert.ok(store.undoSession() !== null);
    });
    assert.equal(mounted.container.textContent, "hello react");
    assert.equal(store.canRedo(), true);

    await act(async () => {
      assert.ok(store.redoSession() !== null);
    });
    assert.equal(mounted.container.textContent, "react");
    assert.equal(store.canRedo(), false);
    assert.equal(store.redoSession(), null);
  } finally {
    await act(async () => {
      mounted.root.unmount();
    });
    store.free();
  }
});

test("renders canonical changes replicated from another runtime", async () => {
  const source = ArcaReactStore.create(runtimeIds(10, 11, 13));
  const target = ArcaReactStore.create(runtimeIds(10, 11, 14));
  // The target learns the root text by applying the change that created it.
  const creation = source.createRootText();
  const textIdHex = creation.created[0]!.idHex;
  target.applyChange(creation.outboundChange);
  const mounted = mount();

  try {
    await act(async () => {
      mounted.root.render(
        <ArcaRuntimeProvider store={target}>
          <ArcaText textIdHex={textIdHex} as="p" />
        </ArcaRuntimeProvider>,
      );
    });

    const commit = source.insertText(textIdHex, 0, "replicated react");

    await act(async () => {
      const apply = target.applyChange(commit.outboundChange);
      assert.equal(apply.acceptedChanges, 1);
    });

    assert.equal(mounted.container.textContent, "replicated react");
    assert.equal(target.stateHashHex(), source.stateHashHex());
  } finally {
    await act(async () => {
      mounted.root.unmount();
    });
    source.free();
    target.free();
  }
});

test("renders restored snapshot state and exposes subscription snapshots", async () => {
  const source = ArcaReactStore.create(runtimeIds(21, 22, 23));
  const textIdHex = source.createRootText().created[0]!.idHex;
  source.insertText(textIdHex, 0, "snapshot react");
  const snapshot = source.snapshot();
  assert.equal(snapshot.snapshotFormatVersion, 4);
  assert.equal(snapshot.canonicalStateEpoch, 4);
  const restored = ArcaReactStore.fromSnapshot(
    snapshot.snapshotBlobBytes,
    idHex(25),
  );
  let latestHash: string | null = "";
  let latestRevision = -1;
  const mounted = mount();

  function HashProbe(): React.ReactElement {
    const snap = useArcaSnapshot();
    latestHash = snap.stateHashHex;
    latestRevision = snap.revision;
    return <ArcaText textIdHex={textIdHex} />;
  }

  try {
    await act(async () => {
      mounted.root.render(
        <ArcaRuntimeProvider store={restored}>
          <HashProbe />
        </ArcaRuntimeProvider>,
      );
    });

    assert.equal(mounted.container.textContent, "snapshot react");
    assert.equal(latestHash, null);
    const snapBefore = restored.getSnapshot();
    assert.equal(restored.stateHashHex(), source.stateHashHex());
    assert.equal(Object.is(restored.getSnapshot(), snapBefore), true);
    assert.equal(restored.getSnapshot().stateHashHex, null);
    assert.equal(latestRevision, 0);
  } finally {
    await act(async () => {
      mounted.root.unmount();
    });
    source.free();
    restored.free();
  }
});

test("invalid fixed-width IDs surface as React connector errors", () => {
  try {
    ArcaReactStore.create({
      documentIdHex: "not-hex",
      scopeIdHex: idHex(2),
      actorIdHex: idHex(3),
    });
    assert.fail("invalid fixed-width IDs must fail");
  } catch (error) {
    assert.ok(isArcaError(error));
    assert.equal(error.code, "InvalidHexLength");
    assert.match(error.message, /invalid hex length/);
  }
});

test("RM4.5 R5 the React store builds host commands for blocks, datasets, views, and comments and reads created identities", () => {
  const store = ArcaReactStore.create(runtimeIds(0x51, 0x52, 0x53));
  try {
    // A paragraph, then a heading before it: the sugar reads the block order for the neighbors.
    const paragraph = store.createParagraph(0);
    assert.deepEqual(paragraph.created.map((identity) => identity.kind), ["component", "text"]);
    const heading = store.createHeading(2, 0);
    assert.deepEqual(heading.created.map((identity) => identity.kind), ["component", "text"]);
    assert.deepEqual(store.textBlockOrder(), [
      heading.created[0]!.idHex,
      paragraph.created[0]!.idHex,
    ]);

    // A dataset, its views, and cells: each identity comes from the created list of the result.
    const dataset = store.createDataset([
      { fieldId: "region", fieldType: "Text" },
      { fieldId: "latency", fieldType: "Int" },
    ]);
    const datasetIdHex = dataset.created[0]!.idHex;
    const table = store.createTableView(datasetIdHex);
    const chart = store.createChartView(datasetIdHex, "region", "latency");
    store.setDatasetCell(datasetIdHex, "r1", "region", "eu-west");
    store.setDatasetCell(datasetIdHex, "r1", "latency", 21);
    assert.deepEqual(store.tableProjection(table.created[0]!.idHex).rows[0]!.cells, [
      { fieldId: "region", kind: "Text", value: "eu-west" },
      { fieldId: "latency", kind: "Int", value: 21 },
    ]);
    assert.deepEqual(store.chartProjection(chart.created[0]!.idHex).points, [
      { rowId: "r1", label: "eu-west", value: 21 },
    ]);

    // A comment thread through the CreateComment host command reports its derived identity.
    store.insertText(paragraph.created[1]!.idHex, 0, "hello world");
    const comment = store.createComment(
      paragraph.created[1]!.idHex,
      0,
      5,
      "greeting",
      "alice",
      "hello",
    );
    assert.deepEqual(comment.created.map((identity) => identity.kind), ["comment"]);
    assert.deepEqual(store.resolveCommentRange(comment.created[0]!.idHex), {
      startScalar: 0,
      endScalar: 5,
    });
    // A reply and a resolution of the thread: each is one change with one CommentChanged patch.
    const threadIdHex = comment.created[0]!.idHex;
    const reply = store.appendComment(threadIdHex, "second", "bob");
    assert.deepEqual(
      reply.patches.map((patch) => [patch.kind, patch.commentIdHex]),
      [["CommentChanged", threadIdHex]],
    );
    const resolved = store.resolveComment(threadIdHex);
    assert.deepEqual(
      resolved.patches.map((patch) => [patch.kind, patch.commentIdHex]),
      [["CommentChanged", threadIdHex]],
    );
    // The executed state-profile set comes from the runtime.
    assert.deepEqual(store.stateProfiles(), [
      "core.dataset.v3",
      "core.derived-view.v1",
      "core.generic.v1",
    ]);
  } finally {
    store.free();
  }
});

test("RM4.7 T2 the React store inserts the four inline kinds through the sugar and the text component shows U+FFFC", async () => {
  const store = ArcaReactStore.create(runtimeIds(0x61, 0x62, 0x63));
  const textIdHex = store.createRootText().created[0]!.idHex;
  store.insertText(textIdHex, 0, "ab");
  const mounted = mount();
  const inlineChanged = (start: number) => ({
    kind: "InlineChanged",
    kindTag: 4,
    textIdHex,
    range: { start, len: 1 },
  });
  const textInserted = (start: number) => ({
    kind: "TextInserted",
    kindTag: 0,
    textIdHex,
    range: { start, len: 1 },
    text: "\uFFFC",
  });
  try {
    await act(async () => {
      mounted.root.render(
        <ArcaRuntimeProvider store={store}>
          <ArcaText textIdHex={textIdHex} />
        </ArcaRuntimeProvider>,
      );
    });
    assert.equal(mounted.container.textContent, "ab");

    // The mention: the two patches in order, and one U+FFFC in the rendered text.
    let mention: ReturnType<ArcaReactStore["insertMention"]> | undefined;
    await act(async () => {
      mention = store.insertMention(textIdHex, 1, "user:1", "Ada");
    });
    assert.deepEqual(mention!.patches, [textInserted(1), inlineChanged(1)]);
    assert.equal(store.visibleText(textIdHex), "a\uFFFCb");
    assert.equal(mounted.container.textContent, "a\uFFFCb");

    // The other three kinds, and the generic call.
    await act(async () => {
      assert.deepEqual(store.insertDate(textIdHex, 0, "2026-11-13").patches, [
        textInserted(0),
        inlineChanged(0),
      ]);
      assert.deepEqual(store.insertInlineEquation(textIdHex, 4, "E = mc^2").patches, [
        textInserted(4),
        inlineChanged(4),
      ]);
      assert.deepEqual(store.insertFootnoteReference(textIdHex, 2, "fn-1").patches, [
        textInserted(2),
        inlineChanged(2),
      ]);
      assert.deepEqual(
        store.insertInline(textIdHex, 5, "core.mention", mentionValue("user:2")).patches,
        [textInserted(5), inlineChanged(5)],
      );
    });
    assert.equal(mounted.container.textContent, "\uFFFCa\uFFFC\uFFFCb\uFFFC\uFFFC");

    // The kind and the value are checked with the one class of the text catalogs.
    assert.throws(
      () => store.insertMention(textIdHex, 1, ""),
      (error: unknown) => isArcaError(error) && error.code === "InvalidRange",
    );
    assert.equal(mounted.container.textContent, "\uFFFCa\uFFFC\uFFFCb\uFFFC\uFFFC");
  } finally {
    await act(async () => {
      mounted.root.unmount();
    });
    store.free();
  }
});

test("RM4.5 F2 the React store places the blocks that one transaction creates in the requested order", () => {
  const store = ArcaReactStore.create(runtimeIds(0x71, 0x72, 0x73));
  try {
    const components = (commit: {
      readonly created: readonly { readonly kind: string; readonly idHex: string }[];
    }): string[] =>
      commit.created
        .filter((identity) => identity.kind === "component")
        .map((identity) => identity.idHex);
    // Two blocks at indices 0 and 1 of one transaction on an empty document, through the store.
    const two = store.transact(true, [
      { kind: "createParagraph", blockIndex: 0 },
      { kind: "createHeading", level: 2, blockIndex: 1 },
    ]);
    const [a, b] = components(two);
    assert.deepEqual(store.textBlockOrder(), [a, b]);
    // Three more on the non-empty document: at 1, at the end, and at 1 again.
    const three = store.transact(true, [
      { kind: "createParagraph", blockIndex: 1 },
      { kind: "createParagraph", blockIndex: 3 },
      { kind: "createParagraph", blockIndex: 1 },
    ]);
    const [x, y, z] = components(three);
    assert.deepEqual(store.textBlockOrder(), [a, z, x, b, y]);
    // The step form of the store: one transaction, two blocks.
    const tx = store.beginTransaction(true);
    const first = components(store.executeCommand(tx, { kind: "createParagraph", blockIndex: 5 }));
    const second = components(store.executeCommand(tx, { kind: "createParagraph", blockIndex: 6 }));
    store.commitTransaction(tx);
    assert.deepEqual(store.textBlockOrder(), [a, z, x, b, y, first[0], second[0]]);
  } finally {
    store.free();
  }
});

test("F4 React hooks (useArcaPatchStream, useArcaSelectionAnchors, useArcaTextBlockOrder, useArcaCommentRange, useArcaTableProjection, useArcaChartProjection) and ArcaTableView renderer", async () => {
  const storeA = ArcaReactStore.create(runtimeIds(0x31, 0x32, 0x33));
  const storeB = ArcaReactStore.create(runtimeIds(0x31, 0x32, 0x34));

  // RM4.5 R2c and R5: the runtime derives the identity of a created dataset, of a created view, and
  // of a created comment thread (ADR-0022 decision 2.1), and the result reports it in `created`.
  // The dataset must exist before the views and the cells name it, so the transaction is executed
  // step by step and each identity is read from the result of the command that created it.
  const createdIdentity = (
    result: { readonly created: readonly { readonly kind: string; readonly idHex: string }[] },
    kind: "component" | "comment" | "rootText",
  ): string => {
    const created = result.created.filter((identity) => identity.kind === kind);
    assert.equal(created.length, 1, `one ${kind} identity is reported as created`);
    return created[0]!.idHex;
  };

  // Author initial document structure in storeA and replicate to storeB
  const tx = storeA.session.beginTransaction(true);
  const headingIdHex = createdIdentity(
    storeA.session.executeCommand(tx, {
      kind: "createHeading",
      level: 2,
      blockIndex: 0,
    }),
    "component",
  );
  // The text is one root text that the transaction creates (ADR-0022 decision 2.3, RT1): the
  // created list reports its identity.
  const textIdHex = createdIdentity(
    storeA.session.executeCommand(tx, { kind: "createRootText" }),
    "rootText",
  );
  storeA.session.executeCommand(tx, {
    kind: "insertText",
    textIdHex,
    scalarIndex: 0,
    text: "Hello 👋 React",
  });
  // The thread identity is derived (ADR-0022 decision 2.1); the host passes none, and the identity is
  // read from the created list of the creating command.
  const commentIdHex = createdIdentity(
    storeA.session.executeCommand(tx, {
      kind: "createTextComment",
      textIdHex,
      startScalar: 8,
      endScalar: 13,
      body: "greeting target",
      createdBy: "alice",
      quotedContext: "React",
    }),
    "comment",
  );
  const datasetIdHex = createdIdentity(
    storeA.session.executeCommand(tx, {
      kind: "createDataset",
      fields: [
        { fieldId: "region", fieldType: "Text" },
        { fieldId: "latency", fieldType: "Int" },
      ],
    }),
    "component",
  );
  const tableViewIdHex = createdIdentity(
    storeA.session.executeCommand(tx, {
      kind: "createTableView",
      datasetIdHex,
    }),
    "component",
  );
  const chartViewIdHex = createdIdentity(
    storeA.session.executeCommand(tx, {
      kind: "createChartView",
      datasetIdHex,
      labelFieldId: "region",
      valueFieldId: "latency",
    }),
    "component",
  );
  storeA.session.executeCommand(tx, {
    kind: "setDatasetCell",
    datasetIdHex,
    rowId: "r1",
    fieldId: "region",
    value: "us-east",
  });
  storeA.session.executeCommand(tx, {
    kind: "setDatasetCell",
    datasetIdHex,
    rowId: "r1",
    fieldId: "latency",
    value: 14,
  });
  const initCommit = storeA.session.commitTransaction(tx);
  storeB.applyChange(initCommit.outboundChange);

  const patchEvents: ArcaPatchStreamEvent[] = [];
  let latestSelection: ArcaSelectionAnchorsHookResult | null = null;
  let latestBlocks: readonly string[] = [];
  let latestCommentRange: ScalarRange | null = null;
  let latestChart: ChartProjectionSnapshot | null = null;

  function Inspector(): React.ReactElement {
    useArcaPatchStream((ev) => {
      patchEvents.push(ev);
    });
    latestSelection = useArcaSelectionAnchors(textIdHex);
    latestBlocks = useArcaTextBlockOrder();
    latestCommentRange = useArcaCommentRange(commentIdHex);
    latestChart = useArcaChartProjection(chartViewIdHex);
    return (
      <div>
        <ArcaText textIdHex={textIdHex} />
        <ArcaTableView viewIdHex={tableViewIdHex} />
      </div>
    );
  }

  const mounted = mount();
  try {
    await act(async () => {
      mounted.root.render(
        <ArcaRuntimeProvider store={storeA}>
          <Inspector />
        </ArcaRuntimeProvider>,
      );
    });

    // RM4.5 R2b (J8, R5): the runtime derives the identity of the created heading (ADR-0022
    // decision 2.1), the result reports it, and the block order holds that one entry, which the
    // replica agrees with.
    assert.equal(latestBlocks.length, 1);
    assert.equal(latestBlocks[0], headingIdHex);
    assert.deepEqual(latestBlocks, storeA.textBlockOrder());
    assert.deepEqual(latestCommentRange, { startScalar: 8, endScalar: 13 });
    assert.ok(latestChart);
    const initialChart = latestChart as ChartProjectionSnapshot;
    assert.deepEqual(initialChart.points, [
      { rowId: "r1", label: "us-east", value: 14 },
    ]);

    const tableEl = mounted.container.querySelector("table");
    assert.ok(tableEl);
    const cells = Array.from(tableEl.querySelectorAll("tbody td")).map(
      (td) => td.textContent,
    );
    assert.deepEqual(cells, ["us-east", "14"]);

    // Select "React" (scalars 8..13, UTF-16 9..14 because 👋 is 2 UTF-16 code units)
    await act(async () => {
      latestSelection!.setUtf16Selection(9, 14);
    });
    assert.deepEqual(latestSelection!.scalarSelection, {
      startScalar: 8,
      endScalar: 13,
    });

    // Concurrent edit in storeB inserts "✨" at scalar 0
    const peerCommit = storeB.insertText(textIdHex, 0, "✨");
    await act(async () => {
      storeA.applyChange(peerCommit.outboundChange);
    });

    // Verify patch stream fired and selection + comment range remapped by +1 scalar
    assert.equal(patchEvents.length, 1);
    assert.equal(patchEvents[0]!.source, "remote");
    assert.equal(patchEvents[0]!.patches[0]!.kind, "TextInserted");
    assert.deepEqual(latestSelection!.scalarSelection, {
      startScalar: 9,
      endScalar: 14,
    });
    assert.deepEqual(latestSelection!.utf16Selection, {
      start: 10,
      len: 5,
    });
    assert.deepEqual(latestCommentRange, { startScalar: 9, endScalar: 14 });
  } finally {
    await act(async () => {
      mounted.root.unmount();
    });
    storeA.free();
    storeB.free();
  }
});

test("F4 ArcaCollaborativeEditor buffers uncommitted IME composition and remaps DOM selection across remote edits", async () => {
  assert.deepEqual(computeUtf16ReplacementDiff("Hello world", "Hello 👋 world"), {
    startUtf16: 6,
    deleteLenUtf16: 0,
    insertedText: "👋 ",
  });

  const storeA = ArcaReactStore.create(runtimeIds(0x41, 0x42, 0x43));
  const storeB = ArcaReactStore.create(runtimeIds(0x41, 0x42, 0x44));
  const creation = storeA.createRootText();
  const textIdHex = creation.created[0]!.idHex;
  storeB.applyChange(creation.outboundChange);

  const c0 = storeA.insertText(textIdHex, 0, "Hello world");
  storeB.applyChange(c0.outboundChange);

  const patchEvents: ArcaPatchStreamEvent[] = [];
  const mounted = mount();

  try {
    await act(async () => {
      mounted.root.render(
        <ArcaRuntimeProvider store={storeA}>
          <ArcaCollaborativeEditor
            textIdHex={textIdHex}
            data-testid="collab-editor"
            onPatch={(ev) => patchEvents.push(ev)}
          />
        </ArcaRuntimeProvider>,
      );
    });

    const textarea = mounted.container.querySelector("textarea");
    assert.ok(textarea);
    assert.equal(textarea.value, "Hello world");
    assert.equal(textarea.getAttribute("data-arca-composing"), "false");

    // Place selection over "world" (UTF-16 6..11) and notify onSelect
    await act(async () => {
      textarea.setSelectionRange(6, 11);
      textarea.dispatchEvent(new dom.window.Event("select", { bubbles: true }));
    });
    assert.deepEqual(storeA.trackedSelectionUtf16(textIdHex), {
      start: 6,
      len: 5,
    });

    // Simulate IME composition at caret 6: compositionstart -> compositionupdate -> compositionend
    await act(async () => {
      textarea.setSelectionRange(6, 6);
      const startEv = new dom.window.CompositionEvent("compositionstart", {
        bubbles: true,
        data: "n",
      });
      textarea.dispatchEvent(startEv);
    });
    assert.equal(textarea.getAttribute("data-arca-composing"), "true");
    // Zero CRDT commits during composition!
    assert.equal(patchEvents.length, 0);
    assert.equal(storeA.visibleText(textIdHex), "Hello world");

    await act(async () => {
      textarea.value = "Hello 👋 world";
      const endEv = new dom.window.CompositionEvent("compositionend", {
        bubbles: true,
        data: "👋 ",
      });
      textarea.dispatchEvent(endEv);
    });

    assert.equal(textarea.getAttribute("data-arca-composing"), "false");
    assert.equal(storeA.visibleText(textIdHex), "Hello 👋 world");
    assert.equal(patchEvents.length, 1);

    // Select "world" (now at UTF-16 9..14) and apply a concurrent remote prefix from storeB
    await act(async () => {
      textarea.setSelectionRange(9, 14);
      textarea.dispatchEvent(new dom.window.Event("select", { bubbles: true }));
    });
    // Sync storeA's latest change to storeB first, then insert "[peer] " at 0 in storeB
    for (const change of storeA.drainOutboundChanges()) {
      storeB.applyChange(change);
    }
    const remotePrefix = storeB.insertText(textIdHex, 0, "[peer] ");

    await act(async () => {
      storeA.applyChange(remotePrefix.outboundChange);
    });

    assert.equal(textarea.value, "[peer] Hello 👋 world");
    // DOM selection on textarea was automatically remapped by +7 UTF-16 code units (9..14 -> 16..21)
    assert.equal(textarea.selectionStart, 16);
    assert.equal(textarea.selectionEnd, 21);
  } finally {
    await act(async () => {
      mounted.root.unmount();
    });
    storeA.free();
    storeB.free();
  }
});

test("F4 useArcaRelaySync synchronizes two mounted React component trees live over WebSocket through arcanine-relay", async () => {
  const documentIdHex = idHex(0x51);
  const scopeIdHex = idHex(0x52);

  const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);
  const storeA = ArcaReactStore.create({
    documentIdHex,
    scopeIdHex,
    actorIdHex: idHex(0x54),
  });
  // Store A creates the root text before it connects (ADR-0022 decision 2.3, RT1); the creating
  // change is the first one that the relay delivers to store B.
  const textIdHex = storeA.createRootText().created[0]!.idHex;
  const storeB = ArcaReactStore.create({
    documentIdHex,
    scopeIdHex,
    actorIdHex: idHex(0x55),
  });
  const syncA = new ArcaRelaySyncSession({
    sessionIdHex: idHex(0x61),
    document: storeA.session,
  });
  const syncB = new ArcaRelaySyncSession({
    sessionIdHex: idHex(0x62),
    document: storeB.session,
  });

  let latestSyncA: ArcaRelaySyncSnapshot | null = null;
  let latestSyncB: ArcaRelaySyncSnapshot | null = null;

  function ReplicaView({
    sync,
    onSyncState,
  }: {
    readonly sync: ArcaRelaySyncSession;
    readonly onSyncState: (s: ArcaRelaySyncSnapshot) => void;
  }): React.ReactElement {
    const syncSnap = useArcaRelaySync(sync);
    onSyncState(syncSnap);
    return (
      <div data-status={syncSnap.status}>
        <ArcaText textIdHex={textIdHex} />
      </div>
    );
  }

  const mountedA = mount();
  const mountedB = mount();

  try {
    await act(async () => {
      mountedA.root.render(
        <ArcaRuntimeProvider store={storeA}>
          <ReplicaView sync={syncA} onSyncState={(s) => (latestSyncA = s)} />
        </ArcaRuntimeProvider>,
      );
      mountedB.root.render(
        <ArcaRuntimeProvider store={storeB}>
          <ReplicaView sync={syncB} onSyncState={(s) => (latestSyncB = s)} />
        </ArcaRuntimeProvider>,
      );
    });

    await act(async () => {
      await Promise.all([syncA.connect(relay.url), syncB.connect(relay.url)]);
    });

    assert.equal(latestSyncA!.status, "connected");
    assert.equal(latestSyncB!.status, "connected");

    await act(async () => {
      storeA.insertText(textIdHex, 0, "React Relay A");
    });
    assert.equal(mountedA.container.textContent, "React Relay A");

    await waitForCondition(
      () => mountedB.container.textContent === "React Relay A",
      5000,
      "React tree B renders change from A",
    );

    await act(async () => {
      storeB.insertText(textIdHex, 13, " + B");
    });

    await waitForCondition(
      () =>
        mountedA.container.textContent === "React Relay A + B" &&
        mountedB.container.textContent === "React Relay A + B" &&
        storeA.stateHashHex() === storeB.stateHashHex(),
      5000,
      "Both React trees converge on React Relay A + B",
    );

    assert.equal(mountedA.container.textContent, "React Relay A + B");
    assert.equal(mountedB.container.textContent, "React Relay A + B");
    assert.equal(storeA.stateHashHex(), storeB.stateHashHex());
  } finally {
    syncA.dispose();
    syncB.dispose();
    await act(async () => {
      mountedA.root.unmount();
      mountedB.root.unmount();
    });
    storeA.free();
    storeB.free();
    await relay.close();
  }
});

test("C3 the React store replays a host-defined block from the recorded host command bytes", () => {
  const goldens = JSON.parse(
    readFileSync(
      join(__dirname, "../../../tests/conformance/vectors/host-command-goldens.json"),
      "utf8",
    ),
  ) as {
    scenarios: Array<{
      id: string;
      actor_id_hex: string;
      replica_actor_id_hex: string;
      definition_type_id: string;
      definition_hash_hex: string;
      steps: Array<{
        id: string;
        host_command_cbor_hex: string;
        created_identities_cbor_hex: string;
        outbound_change_cbor_hex: string;
        kernel_state_hash: string;
      }>;
      texts: Array<{ text_id_hex: string; visible_text: string }>;
      reads: Array<{ id: string; query_cbor_hex: string; view_cbor_hex: string }>;
      snapshot_blob_hex: string;
      kernel_state_hash: string;
    }>;
  };
  assert.equal(goldens.scenarios.length, 1);
  const fromHex = (hex: string): Uint8Array => Uint8Array.from(Buffer.from(hex, "hex"));
  const toHex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");
  const zero = "00".repeat(16);
  for (const scenario of goldens.scenarios) {
    const author = ArcaReactStore.create({
      documentIdHex: zero,
      scopeIdHex: zero,
      actorIdHex: scenario.actor_id_hex,
    });
    const idsOf = (actorIdHex: string) => ({ documentIdHex: zero, scopeIdHex: zero, actorIdHex });
    const ordered = ArcaReactStore.create(idsOf(scenario.replica_actor_id_hex));
    const reversed = ArcaReactStore.create(idsOf(scenario.replica_actor_id_hex));
    const restored = ArcaReactStore.fromSnapshot(
      fromHex(scenario.snapshot_blob_hex),
      scenario.replica_actor_id_hex,
    );
    try {
      const changes: Uint8Array[] = [];
      for (const step of scenario.steps) {
        const what = `${scenario.id}/${step.id}`;
        const commit = author.transactHostCommand(true, fromHex(step.host_command_cbor_hex));
        assert.equal(toHex(commit.createdBytes), step.created_identities_cbor_hex, `${what} created`);
        assert.equal(toHex(commit.outboundChange), step.outbound_change_cbor_hex, `${what} change`);
        assert.equal(commit.stateHashHex, null, `${what} deferred commit hash`);
        assert.equal(author.stateHashHex(), step.kernel_state_hash, `${what} state`);
        changes.push(commit.outboundChange);
      }
      assert.equal(toHex(author.snapshot().snapshotBlobBytes), scenario.snapshot_blob_hex);
      // A replica in delivery order, and a replica in reverse order that holds each change until
      // its causes arrive.
      for (const change of changes) {
        ordered.applyChange(change);
      }
      let pending = -1;
      for (const change of [...changes].reverse()) {
        pending = reversed.applyChange(change).pendingChanges;
      }
      assert.equal(pending, 0, `${scenario.id} nothing stays pending`);
      const stores = [
        { who: "author", store: author },
        { who: "ordered replica", store: ordered },
        { who: "reversed replica", store: reversed },
        { who: "restored", store: restored },
      ];
      for (const { who, store } of stores) {
        assert.equal(store.stateHashHex(), scenario.kernel_state_hash, `${scenario.id} ${who} state`);
        for (const text of scenario.texts) {
          assert.equal(store.visibleText(text.text_id_hex), text.visible_text, `${scenario.id} ${who} text`);
        }
        // Step 2: every recorded read returns the recorded view bytes through the store.
        for (const read of scenario.reads) {
          assert.equal(
            toHex(store.readBytes(fromHex(read.query_cbor_hex))),
            read.view_cbor_hex,
            `${scenario.id} ${who} read ${read.id}`,
          );
        }
        const rootChildren = store.readChildren({ kind: "scopeRoot" });
        assert.equal(rootChildren.length, 1);
        assert.equal(
          store.readComponent(rootChildren[0]!).definition.typeId,
          scenario.definition_type_id,
        );
        assert.equal(store.readText(scenario.texts[0]!.text_id_hex).visible, scenario.texts[0]!.visible_text);
        assert.equal(store.readCommentIds().length, 1);
        assert.equal(store.readComment(store.readCommentIds()[0]!).status, "open");
        assert.deepEqual(store.readRootTexts(), []);
        // Every store lists the same registry keys, and the host definition with the recorded hash.
        assert.deepEqual(store.registryKeys(), author.registryKeys(), `${scenario.id} ${who} registry keys`);
        const listed = store
          .registryKeys()
          .filter((key) => key.typeId === scenario.definition_type_id);
        assert.deepEqual(
          listed.map((key) => [key.schemaVersion, key.definitionHashHex]),
          [[1, scenario.definition_hash_hex]],
        );
      }
    } finally {
      author.free();
      ordered.free();
      reversed.free();
      restored.free();
    }
  }
});

test("Step 2 the React store returns the recorded views of the read coverage scenario", () => {
  const goldens = JSON.parse(
    readFileSync(
      join(__dirname, "../../../tests/conformance/vectors/host-command-goldens.json"),
      "utf8",
    ),
  ) as {
    read_scenarios: Array<{
      id: string;
      actor_id_hex: string;
      replica_actor_id_hex: string;
      steps: Array<{ id: string; host_command_cbor_hex?: string; remote_change_cbor_hex?: string }>;
      reads: Array<{ id: string; query_cbor_hex: string; view_cbor_hex: string }>;
      snapshot_blob_hex: string;
      kernel_state_hash: string;
    }>;
  };
  const fromHex = (hex: string): Uint8Array => Uint8Array.from(Buffer.from(hex, "hex"));
  const toHex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");
  const zero = "00".repeat(16);
  assert.equal(goldens.read_scenarios.length, 2);
  for (const scenario of goldens.read_scenarios) {
    const author = ArcaReactStore.create({
      documentIdHex: zero,
      scopeIdHex: zero,
      actorIdHex: scenario.actor_id_hex,
    });
    const restored = ArcaReactStore.fromSnapshot(
      fromHex(scenario.snapshot_blob_hex),
      scenario.replica_actor_id_hex,
    );
    try {
      for (const step of scenario.steps) {
        if (step.remote_change_cbor_hex !== undefined) {
          // A change of the remote actor of the scenario: the author applies it.
          author.applyChange(fromHex(step.remote_change_cbor_hex));
        } else {
          author.transactHostCommand(true, fromHex(step.host_command_cbor_hex!));
        }
      }
      assert.equal(author.stateHashHex(), scenario.kernel_state_hash);
      for (const read of scenario.reads) {
        for (const [who, store] of [["author", author], ["restored", restored]] as const) {
          assert.equal(
            toHex(store.readBytes(fromHex(read.query_cbor_hex))),
            read.view_cbor_hex,
            `${scenario.id} ${who} read ${read.id}`,
          );
        }
      }
      const rootTexts = author.readRootTexts();
      const commentIds = author.readCommentIds();
      if (scenario.id === "read-coverage") {
        assert.equal(rootTexts.length, 1);
        assert.equal(author.readText(rootTexts[0]!).inlines.length, 1);
        assert.equal(author.readComment(commentIds[0]!).status, "resolved");
      } else {
        assert.equal(scenario.id, "read-concurrency");
        assert.equal(rootTexts.length, 3);
        assert.equal(commentIds.length, 2);
        const statuses = commentIds.map((id) => author.readComment(id).status);
        assert.deepEqual(statuses, ["open", "open"]);
      }
    } finally {
      author.free();
      restored.free();
    }
  }
});

test("F1 cross-language conformance vector runner passes all 29 canonical vectors through ArcaReactStore", () => {
  const browserBundleSource = readFileSync(
    join(__dirname, "../dist/browser.mjs"),
    "utf8",
  );
  assert.doesNotMatch(browserBundleSource, /\brequire\s*\(/);
  assert.doesNotMatch(browserBundleSource, /['"]node:[^'"]+['"]/);
  assert.match(browserBundleSource, /@arca9\/collab\/browser/);

  const bundle = loadConformanceVectorBundle();
  const digests = runReactConnectorConformanceSuite(bundle);
  assert.equal(digests.length, 29);
  assert.deepEqual(digests, loadConnectorDigestPin());

  if (process.env.ARCANINE_PRINT_CONNECTOR_DIGESTS) {
    console.log(
      `ARCANINE_CONNECTOR_DIGESTS_JSON=${JSON.stringify(digests)}`,
    );
  }
});

describe("Step 4 React thin store and hooks", () => {
  test("dist/thin_client.mjs and dist/thin_client.js contain zero WASM or @arca9/collab/browser references", async () => {
    const esmSource = readFileSync(join(__dirname, "../dist/thin_client.mjs"), "utf8");
    const cjsSource = readFileSync(join(__dirname, "../dist/thin_client.js"), "utf8");
    const browserSource = readFileSync(join(__dirname, "../dist/browser.mjs"), "utf8");

    const forbidden =
      /@arca9\/collab\/browser|@arcanine\/collab\/browser|collab_wasm|WebAssembly|WasmRuntime|__arca_web_wasm/;
    assert.doesNotMatch(esmSource, forbidden);
    assert.doesNotMatch(cjsSource, forbidden);
    assert.doesNotMatch(esmSource, /\brequire\s*\(/);
    assert.doesNotMatch(esmSource, /['"]node:[^'"]+['"]/);
    assert.match(esmSource, /@arca9\/collab\/client/);
    assert.match(cjsSource, /@arca9\/collab\/client/);
    // Ensure all imports in thin_client.mjs are strictly "react" or "@arca9/collab/client"
    const importMatches = [...esmSource.matchAll(/from\s+["']([^"']+)["']/g)].map(
      (m) => m[1]!,
    );
    assert.ok(importMatches.length >= 2);
    for (const spec of importMatches) {
      assert.ok(
        spec === "react" || spec === "@arca9/collab/client",
        `unexpected import specifier in thin_client.mjs: ${spec}`,
      );
    }
    // Ensure browser.mjs rewrites relative ./thin_client to ./thin_client.mjs
    assert.doesNotMatch(browserSource, /from\s+["']\.\/thin_client["']/);
    assert.match(browserSource, /from\s+["']\.\/thin_client\.mjs["']/);

    // Verify live CJS and ESM resolution of @arca9/collab/client and dist/thin_client.{js,mjs}
    // eslint-disable-next-line @typescript-eslint/no-require-imports
    const collabClientCjs = require("@arca9/collab/client") as {
      ArcaThinClient: unknown;
    };
    assert.equal(typeof collabClientCjs.ArcaThinClient, "function");
    // eslint-disable-next-line @typescript-eslint/no-require-imports
    const reactClientCjs = require(join(__dirname, "../dist/thin_client.js")) as {
      ArcaThinReactStore: typeof ArcaThinReactStore;
    };
    const cjsStore = reactClientCjs.ArcaThinReactStore.create({
      documentIdHex: idHex(1),
      scopeIdHex: idHex(2),
    });
    assert.equal(cjsStore.getSnapshot().status, "disconnected");
    cjsStore.dispose();

    const importEsm = new Function(
      "moduleUrl",
      "return import(moduleUrl);",
    ) as (moduleUrl: string) => Promise<{
      ArcaThinReactStore: typeof ArcaThinReactStore;
    }>;
    const reactClientEsm = await importEsm(
      pathToFileURL(join(__dirname, "../dist/thin_client.mjs")).href,
    );
    const esmStore = reactClientEsm.ArcaThinReactStore.create({
      documentIdHex: idHex(3),
      scopeIdHex: idHex(4),
    });
    assert.equal(esmStore.getSnapshot().status, "disconnected");
    esmStore.dispose();
  });

  test("ArcaThinReactStore and hooks synchronize live paragraph creation, edits, and isolated undo/redo across two React trees", async () => {
    const documentIdHex = idHex(0x81);
    const scopeIdHex = idHex(0x82);
    const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);

    const storeA = ArcaThinReactStore.create({ documentIdHex, scopeIdHex });
    const storeB = ArcaThinReactStore.create({ documentIdHex, scopeIdHex });

    function ThinDocumentView({
      prefix,
    }: {
      readonly prefix: string;
    }): React.ReactElement {
      const storeFromCtx = useArcaThinStore();
      const snap = useArcaThinSnapshot();
      const { childrenIdsHex } = useArcaThinChildren({ kind: "scopeRoot" });
      const firstBlockId = childrenIdsHex?.[0] ?? null;
      const { component } = useArcaThinComponent(firstBlockId);
      const textField = component?.fields.get("text");
      const textIdHex =
        textField?.kind === "ownedText" ? textField.textIdHex : null;
      const { textView } = useArcaThinText(textIdHex);

      assert.ok(storeFromCtx);
      return (
        <div
          data-testid={`${prefix}-root`}
          data-status={snap.clientSnapshot.status}
          data-can-undo={String(snap.clientSnapshot.canUndo)}
          data-can-redo={String(snap.clientSnapshot.canRedo)}
          data-type-id={component?.definition.typeId ?? ""}
        >
          {textView?.visible ?? ""}
        </div>
      );
    }

    const mountedA = mount();
    const mountedB = mount();

    try {
      await act(async () => {
        mountedA.root.render(
          <ArcaThinDocumentProvider store={storeA}>
            <ThinDocumentView prefix="a" />
          </ArcaThinDocumentProvider>,
        );
        mountedB.root.render(
          <ArcaThinDocumentProvider store={storeB}>
            <ThinDocumentView prefix="b" />
          </ArcaThinDocumentProvider>,
        );
      });

      await act(async () => {
        await Promise.all([storeA.connect(relay.url), storeB.connect(relay.url)]);
      });

      const rootElA = () =>
        mountedA.container.querySelector('[data-testid="a-root"]')!;
      const rootElB = () =>
        mountedB.container.querySelector('[data-testid="b-root"]')!;

      assert.equal(rootElA().getAttribute("data-status"), "connected");
      assert.equal(rootElB().getAttribute("data-status"), "connected");

      // storeA creates and attaches a core.paragraph, closes undo group, and inserts "Hola Irrumpe".
      let textIdHex = "";
      await act(async () => {
        const created = await storeA.executeStep(
          createParagraphStep(storeA.getSnapshot().clientSnapshot.registryKeys),
        );
        const paraIdHex = created.created.find((c) => c.kind === "component")!.idHex;
        textIdHex = created.created.find((c) => c.kind === "text")!.idHex;
        const { before, after } = blockNeighbors([], 0);
        await storeA.executeStep(
          attachToScopeRootStep(paraIdHex, before, after),
        );
        await storeA.closeUndoGroup();
        await storeA.executeStep({
          kind: "insertText",
          textIdHex,
          scalarIndex: 0,
          text: "Hola Irrumpe",
        });
        await storeA.closeUndoGroup();
      });

      await waitForCondition(
        () =>
          mountedA.container.textContent === "Hola Irrumpe" &&
          mountedB.container.textContent === "Hola Irrumpe" &&
          rootElA().getAttribute("data-can-undo") === "true" &&
          rootElA().getAttribute("data-type-id") === "core.paragraph" &&
          rootElB().getAttribute("data-type-id") === "core.paragraph",
        5000,
        "Both React trees render Hola Irrumpe and storeA has canUndo === true",
      );

      // storeB inserts " desde Mac" -> both React trees update to "Hola Irrumpe desde Mac"
      await act(async () => {
        await storeB.executeStep({
          kind: "insertText",
          textIdHex,
          scalarIndex: 12,
          text: " desde Mac",
        });
      });

      await waitForCondition(
        () =>
          mountedA.container.textContent === "Hola Irrumpe desde Mac" &&
          mountedB.container.textContent === "Hola Irrumpe desde Mac" &&
          rootElB().getAttribute("data-can-undo") === "true",
        5000,
        "Both React trees update to Hola Irrumpe desde Mac",
      );

      // storeA.undo() reverts "Hola Irrumpe" while keeping " desde Mac"
      await act(async () => {
        await storeA.undo();
      });

      await waitForCondition(
        () =>
          mountedA.container.textContent === " desde Mac" &&
          mountedB.container.textContent === " desde Mac" &&
          rootElA().getAttribute("data-can-redo") === "true",
        5000,
        "storeA.undo() reverts Hola Irrumpe while preserving desde Mac",
      );

      // storeA.redo() restores "Hola Irrumpe desde Mac"
      await act(async () => {
        await storeA.redo();
      });

      await waitForCondition(
        () =>
          mountedA.container.textContent === "Hola Irrumpe desde Mac" &&
          mountedB.container.textContent === "Hola Irrumpe desde Mac",
        5000,
        "storeA.redo() restores Hola Irrumpe desde Mac",
      );
    } finally {
      storeA.dispose();
      storeB.dispose();
      await act(async () => {
        mountedA.root.unmount();
        mountedB.root.unmount();
      });
      await relay.close();
    }
  });

  test("useArcaThinChildren re-fetches scopeRoot when an Unrecognized patch names a 16-byte child targetIdHex", async () => {
    type Listener = (event: unknown) => void;
    class MockWs implements WebSocketLike {
      binaryType = "arraybuffer";
      readyState = 0;
      private readonly listeners = {
        open: new Set<Listener>(),
        message: new Set<Listener>(),
        error: new Set<Listener>(),
        close: new Set<Listener>(),
      };
      constructor(
        private readonly onSend: (frame: ArcaWireFrame, ws: MockWs) => void,
      ) {}
      addEventListener(
        type: "open" | "message" | "error" | "close",
        listener: Listener,
      ): void {
        this.listeners[type].add(listener);
      }
      removeEventListener(
        type: "open" | "message" | "error" | "close",
        listener: Listener,
      ): void {
        this.listeners[type].delete(listener);
      }
      send(data: Uint8Array | ArrayBuffer): void {
        const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
        this.onSend(decodeWireFrame(bytes), this);
      }
      close(): void {
        this.readyState = 3;
        for (const fn of [...this.listeners.close]) {
          fn({});
        }
      }
      open(): void {
        this.readyState = 1;
        for (const fn of [...this.listeners.open]) {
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

    const documentIdHex = idHex(0x91);
    const scopeIdHex = idHex(0x92);
    const actorHex = idHex(0x93);
    const childA = idHex(0xc1);
    const childB = idHex(0xc2);
    let currentChildren = [childA];
    let activeSocket!: MockWs;

    const store = ArcaThinReactStore.create({
      documentIdHex,
      scopeIdHex,
      webSocketFactory: () => {
        const ws = new MockWs((frame, sock) => {
          if (frame.payload.kind === "clientOpen") {
            queueMicrotask(() => {
              sock.deliver({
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
                  stateHashHex: "11".repeat(32),
                  registryKeysBytes: encodeCborValue(Cbor.array([])),
                },
                checksum: null,
              });
            });
          } else if (frame.payload.kind === "readRequest") {
            queueMicrotask(() => {
              sock.deliver({
                protocolVersion: WIRE_PROTOCOL_VERSION,
                frameType: ArcaWireFrameType.ReadResponse,
                sessionIdHex: actorHex,
                documentIdHex,
                scopeIdHex,
                requestId: frame.requestId,
                payload: {
                  kind: "readResponse",
                  stateHashHex: "22".repeat(32),
                  viewBytes: encodeCborValue(
                    Cbor.array(
                      currentChildren.map((id) =>
                        Cbor.bytes(hexToFixedBytes(id, 16, "child")),
                      ),
                    ),
                  ),
                },
                checksum: null,
              });
            });
          }
        });
        activeSocket = ws;
        queueMicrotask(() => ws.open());
        return ws;
      },
    });

    function ScopeChildrenView(): React.ReactElement {
      const { childrenIdsHex } = useArcaThinChildren({ kind: "scopeRoot" });
      return (
        <div data-testid="scope-children">
          {childrenIdsHex ? childrenIdsHex.join(",") : "null"}
        </div>
      );
    }

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          <ArcaThinDocumentProvider store={store}>
            <ScopeChildrenView />
          </ArcaThinDocumentProvider>,
        );
      });
      await act(async () => {
        await store.connect("ws://mock.local");
      });

      await waitForCondition(
        () => mounted.container.textContent === childA,
        1000,
        "initial scopeRoot children fetched",
      );

      // Update server children and push Unrecognized patch [99, [childIdBytes]] naming childA.
      currentChildren = [childA, childB];
      const unrecognizedPatchBytes = encodeCborValue(
        Cbor.array([
          Cbor.array([
            Cbor.uint(99),
            Cbor.array([Cbor.bytes(hexToFixedBytes(childA, 16, "childA"))]),
          ]),
        ]),
      );

      await act(async () => {
        activeSocket.deliver({
          protocolVersion: WIRE_PROTOCOL_VERSION,
          frameType: ArcaWireFrameType.PatchPush,
          sessionIdHex: idHex(0x99),
          documentIdHex,
          scopeIdHex,
          requestId: null,
          payload: {
            kind: "patchPush",
            changeIdsHex: ["33".repeat(32)],
            stateHashHex: "44".repeat(32),
            patchesBytes: unrecognizedPatchBytes,
          },
          checksum: null,
        });
      });

      await waitForCondition(
        () => mounted.container.textContent === `${childA},${childB}`,
        500,
        "scopeRoot children re-fetched on Unrecognized patch with child targetIdHex",
      );
    } finally {
      store.dispose();
      await act(async () => {
        mounted.root.unmount();
      });
    }
  });

  test("RM5d useArcaRelaySync and ArcaReactStore render diverged status and recover via resynchronizeFromRoom against live arcanine-relay", async () => {
    const documentIdHex = idHex(0xd1);
    const scopeIdHex = idHex(0xd2);
    const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);

    const peerStore = ArcaReactStore.create({
      documentIdHex,
      scopeIdHex,
      actorIdHex: idHex(0xd3),
    });
    const peerSync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xd4),
      document: peerStore.session,
    });

    type Listener = (event: unknown) => void;
    class DivergedMockWs implements WebSocketLike {
      binaryType = "arraybuffer";
      readyState = 0;
      private readonly listeners = {
        open: new Set<Listener>(),
        message: new Set<Listener>(),
        error: new Set<Listener>(),
        close: new Set<Listener>(),
      };
      constructor(
        private readonly onSend: (frame: ArcaWireFrame, ws: DivergedMockWs) => void,
      ) {}
      addEventListener(
        type: "open" | "message" | "error" | "close",
        listener: Listener,
      ): void {
        this.listeners[type].add(listener);
      }
      removeEventListener(
        type: "open" | "message" | "error" | "close",
        listener: Listener,
      ): void {
        this.listeners[type].delete(listener);
      }
      send(data: Uint8Array | ArrayBuffer): void {
        const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
        this.onSend(decodeWireFrame(bytes), this);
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
      open(): void {
        this.readyState = 1;
        for (const fn of [...this.listeners.open]) {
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

    await peerSync.connect(relay.url);
    const textIdHex = peerStore.createRootText().created[0]!.idHex;
    const baseCommit = peerStore.insertText(textIdHex, 0, "React Room State");
    await waitForCondition(
      () => peerSync.getSnapshot().ackedChangeIdsHex.includes(baseCommit.changeIdHex),
      5000,
      "peerStore committed React Room State",
    );

    const localStore = ArcaReactStore.fromSnapshot(
      peerStore.snapshot().snapshotBlobBytes,
      idHex(0xd5),
    );
    assert.deepEqual(localStore.versionSummary().headsHex, [baseCommit.changeIdHex]);

    const localSync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xd6),
      document: localStore.session,
      webSocketFactory: (url) => {
        if (url === "ws://mock-diverged") {
          const ws = new DivergedMockWs((frame, sock) => {
            if (frame.payload.kind === "clientHello") {
              queueMicrotask(() => {
                sock.deliver({
                  protocolVersion: WIRE_PROTOCOL_VERSION,
                  frameType: ArcaWireFrameType.ServerHello,
                  sessionIdHex: localSync.sessionIdHex,
                  documentIdHex,
                  scopeIdHex,
                  requestId: frame.requestId,
                  payload: {
                    kind: "serverHello",
                    maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
                    presence: true,
                    changeBodyVersion: 2,
                    canonicalStateEpoch: 4,
                    snapshotBlobVersion: 4,
                    stateHashHex: "aa".repeat(32),
                    officialRegistrySha256Hex: localStore.session.officialRegistrySha256Hex(),
                    stateProfiles: localStore.stateProfiles(),
                  },
                  checksum: null,
                });
              });
            } else if (frame.payload.kind === "versionSummary") {
              queueMicrotask(() => {
                sock.deliver({
                  protocolVersion: WIRE_PROTOCOL_VERSION,
                  frameType: ArcaWireFrameType.CatchUpBatch,
                  sessionIdHex: localSync.sessionIdHex,
                  documentIdHex,
                  scopeIdHex,
                  requestId: frame.requestId,
                  payload: {
                    kind: "catchUpBatch",
                    changes: [],
                    done: true,
                    stateHashHex: "aa".repeat(32),
                  },
                  checksum: null,
                });
              });
            }
          });
          queueMicrotask(() => ws.open());
          return ws;
        }
        return new WebSocket(url) as unknown as WebSocketLike;
      },
    });

    function SyncProbe(): React.ReactElement {
      const syncSnap = useArcaRelaySync(localSync);
      return (
        <div>
          <span data-testid="sync-status">{syncSnap.status}</span>
          <ArcaText textIdHex={textIdHex} />
        </div>
      );
    }

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          <ArcaRuntimeProvider store={localStore}>
            <SyncProbe />
          </ArcaRuntimeProvider>,
        );
      });

      await act(async () => {
        await assert.rejects(
          localSync.connect("ws://mock-diverged"),
          (err: unknown) => isArcaError(err) && err.code === "StateHashDiverged",
        );
      });
      assert.equal(
        mounted.container.querySelector("[data-testid='sync-status']")?.textContent,
        "diverged",
      );

      // Author an unaccepted local edit while diverged, place a tracked selection on those
      // unaccepted local atoms, plus a remote edit on peerStore
      const rejectedLocal = localStore.insertText(textIdHex, 16, " + LocalDiverged");
      localStore.setTrackedSelectionScalar(textIdHex, {
        startScalar: 19,
        endScalar: 32,
      });
      const remoteNext = peerStore.insertText(textIdHex, 16, " + CanonicalPeer");
      await waitForCondition(
        () => peerSync.getSnapshot().ackedChangeIdsHex.includes(remoteNext.changeIdHex),
        5000,
        "peerStore CanonicalPeer acked",
      );

      let resyncResult!: Awaited<ReturnType<ArcaRelaySyncSession["resynchronizeFromRoom"]>>;
      await act(async () => {
        resyncResult = await localSync.resynchronizeFromRoom(relay.url);
      });
      assert.equal(resyncResult.rejectedChanges.length, 1);
      assert.deepEqual(
        Array.from(resyncResult.rejectedChanges[0]!),
        Array.from(rejectedLocal.outboundChange),
      );
      assert.equal(
        mounted.container.querySelector("[data-testid='sync-status']")?.textContent,
        "connected",
      );
      assert.equal(localStore.visibleText(textIdHex), "React Room State + CanonicalPeer");
      assert.equal(localStore.stateHashHex(), peerStore.stateHashHex());
      // M2: tracked selection anchored on discarded local atoms must clamp cleanly across resynchronizeFromRoom!
      assert.deepEqual(localStore.trackedSelectionScalar(textIdHex), {
        startScalar: 19,
        endScalar: 32,
      });
    } finally {
      localSync.dispose();
      peerSync.dispose();
      localStore.free();
      peerStore.free();
      await act(async () => {
        mounted.root.unmount();
      });
      await relay.close();
    }
  });

  test("RM12c ArcaThinReactStore imports Plate v53 document over arcanine-relay --multi-room, renders via thin hooks, applies live peer edit, and exports back cleanly", async () => {
    // Verify @arca9/react/client CJS and ESM surfaces re-export Plate bridge functions with zero WASM
    const thinEsmSource = readFileSync(join(__dirname, "../dist/thin_client.mjs"), "utf8");
    assert.doesNotMatch(
      thinEsmSource,
      /collab_wasm|WebAssembly|WasmRuntime|__arca_web_wasm/,
    );
    assert.equal(typeof manifestJsonToCborValue, "function");
    assert.equal(typeof flattenClassicPlateLists, "function");
    assert.equal(typeof nestClassicPlateLists, "function");
    assert.equal(typeof importPlateDocumentToThinClient, "function");
    assert.equal(typeof exportThinClientToPlateDocument, "function");

    // eslint-disable-next-line @typescript-eslint/no-require-imports
    const reactThinCjs = require(join(__dirname, "../dist/thin_client.js")) as Record<string, unknown>;
    for (const fnName of [
      "manifestJsonToCborValue",
      "flattenClassicPlateLists",
      "nestClassicPlateLists",
      "importPlateDocumentToThinClient",
      "exportThinClientToPlateDocument",
    ]) {
      assert.equal(typeof reactThinCjs[fnName], "function", `thin_client.js exports ${fnName}`);
    }

    const relay = await startMultiRoomLiveRelayServer(["--max-rooms", "8"]);
    const doc1 = idHex(0xe1);
    const scope1 = idHex(0xf1);
    const doc2 = idHex(0xe2);
    const scope2 = idHex(0xf2);

    const storeA = ArcaThinReactStore.create({ documentIdHex: doc1, scopeIdHex: scope1 });
    const storeB = ArcaThinReactStore.create({ documentIdHex: doc1, scopeIdHex: scope1 });
    const isolatedStore = ArcaThinReactStore.create({ documentIdHex: doc2, scopeIdHex: scope2 });

    function BlockRow({
      blockIdHex,
    }: {
      readonly blockIdHex: string;
    }): React.ReactElement {
      const { component } = useArcaThinComponent(blockIdHex);
      const textField = component?.fields.get("text");
      const textIdHex =
        textField?.kind === "ownedText" ? textField.textIdHex : null;
      const { textView } = useArcaThinText(textIdHex);
      return (
        <div
          data-block-id={blockIdHex}
          data-type-id={component?.definition.typeId ?? ""}
        >
          {textView?.visible ?? ""}
        </div>
      );
    }

    function PlateThinDocumentTree(): React.ReactElement {
      const { childrenIdsHex } = useArcaThinChildren({ kind: "scopeRoot" });
      return (
        <section data-testid="plate-thin-tree">
          {(childrenIdsHex ?? []).map((id) => (
            <BlockRow key={id} blockIdHex={id} />
          ))}
        </section>
      );
    }

    const mountedA = mount();
    const mountedB = mount();

    const plateInput: PlateElement[] = [
      {
        type: "h2",
        children: [{ text: "Irrumpe React Client" }],
      },
      {
        type: "p",
        children: [
          { text: "🔥 " },
          { text: "Realtime", bold: true },
          { text: " with " },
          {
            type: "a",
            url: "https://irrumpe.app",
            children: [{ text: "Plate v53" }],
          },
          { text: " by " },
          {
            type: "mention",
            kind: "user",
            id: "7",
            title: "Ana",
            children: [{ text: "" }],
          },
        ],
      },
      {
        type: "ul",
        children: [
          {
            type: "li",
            checked: true,
            children: [{ type: "lic", children: [{ text: "Zero WASM bundle" }] }],
          },
        ],
      },
    ];

    try {
      await act(async () => {
        mountedA.root.render(
          <ArcaThinDocumentProvider store={storeA}>
            <PlateThinDocumentTree />
          </ArcaThinDocumentProvider>,
        );
        mountedB.root.render(
          <ArcaThinDocumentProvider store={storeB}>
            <PlateThinDocumentTree />
          </ArcaThinDocumentProvider>,
        );
      });

      await act(async () => {
        await Promise.all([
          storeA.connect(relay.url),
          storeB.connect(relay.url),
          isolatedStore.connect(relay.url),
        ]);
      });

      await act(async () => {
        await importPlateDocumentToThinClient(storeA.client, plateInput, {
          maxStepsPerTransaction: 4,
        });
      });

      const expectedInitialVisible = "🔥 Realtime with Plate v53 by \uFFFC";
      await waitForCondition(
        () => {
          const rowsB = mountedB.container.querySelectorAll("[data-block-id]");
          return (
            rowsB.length === 3 &&
            rowsB[0]?.getAttribute("data-type-id") === "core.heading" &&
            rowsB[0]?.textContent === "Irrumpe React Client" &&
            rowsB[1]?.getAttribute("data-type-id") === "core.paragraph" &&
            rowsB[1]?.textContent === expectedInitialVisible &&
            rowsB[2]?.getAttribute("data-type-id") === "core.paragraph" &&
            rowsB[2]?.textContent === "Zero WASM bundle"
          );
        },
        5000,
        "storeB React hooks render imported Plate heading, rich paragraph, and task item",
      );

      // Live peer edit on storeB: append "!" right after the inline mention atom (scalar length of expectedInitialVisible)
      const rootIdsOnB = await storeB.readChildren({ kind: "scopeRoot" });
      const paraCompOnB = await storeB.readComponent(rootIdsOnB[1]!);
      const paraTextField = paraCompOnB.fields.get("text");
      assert.ok(paraTextField?.kind === "ownedText");
      const scalarEnd = Array.from(expectedInitialVisible).length;

      await act(async () => {
        await storeB.executeStep({
          kind: "insertText",
          textIdHex: paraTextField.textIdHex,
          scalarIndex: scalarEnd,
          text: " + MacPeer",
        });
      });

      await waitForCondition(
        () => {
          const rowsA = mountedA.container.querySelectorAll("[data-block-id]");
          return rowsA[1]?.textContent === `${expectedInitialVisible} + MacPeer`;
        },
        5000,
        "storeA React tree renders live edit from storeB",
      );

      const exportedClassic = await exportThinClientToPlateDocument(storeA.client, {
        listFormat: "classic",
      });
      assert.deepEqual(exportedClassic, [
        {
          type: "h2",
          children: [{ text: "Irrumpe React Client" }],
        },
        {
          type: "p",
          children: [
            { text: "🔥 " },
            { text: "Realtime", bold: true },
            { text: " with " },
            {
              type: "a",
              url: "https://irrumpe.app",
              children: [{ text: "Plate v53" }],
            },
            { text: " by " },
            {
              type: "mention",
              ref: "user:7",
              label: "Ana",
              value: "Ana",
              kind: "user",
              id: "7",
              title: "Ana",
              children: [{ text: "" }],
            },
            { text: " + MacPeer" },
          ],
        },
        plateInput[2]!,
      ]);

      // Room 2 remains completely isolated
      assert.deepEqual(
        await exportThinClientToPlateDocument(isolatedStore.client),
        [],
      );
    } finally {
      storeA.dispose();
      storeB.dispose();
      isolatedStore.dispose();
      await act(async () => {
        mountedA.root.unmount();
        mountedB.root.unmount();
      });
      await relay.close();
    }
  });
});

describe("RM10c React thin store sealed documents & successor continuation", () => {
  test("ArcaThinReactStore seals scope, receives live lineage push, retains refusedCommands, plans and executes re-application on successor store, renders converged React state, and keeps thin_client bundle WASM-free", async () => {
    const thinEsmSource = readFileSync(join(__dirname, "../dist/thin_client.mjs"), "utf8");
    const thinCjsSource = readFileSync(join(__dirname, "../dist/thin_client.js"), "utf8");
    assert.doesNotMatch(
      thinEsmSource,
      /WebAssembly|collab_wasm|WasmRuntime|@arcanine\/collab\/browser|\brequire\s*\(|['"]node:/,
    );
    assert.doesNotMatch(
      thinCjsSource,
      /WebAssembly|collab_wasm|WasmRuntime|@arcanine\/collab\/browser|['"]node:/,
    );
    assert.equal(SUCCESSOR_REAPPLY_PLAN_VERSION, 1);
    assert.equal(typeof decodeSuccessorReapplyPlan, "function");
    assert.equal(typeof encodeSuccessorReapplyPlan, "function");
    assert.equal(typeof parseDocumentSealedDiagnostic, "function");

    const doc1 = idHex(0x91);
    const scope1 = idHex(0x92);
    const doc2 = idHex(0x93);

    const relay = await startMultiRoomLiveRelayServer([
      "--seal-policy",
      "anytime",
      "--max-rooms",
      "8",
    ]);

    const storeA = ArcaThinReactStore.create({ documentIdHex: doc1, scopeIdHex: scope1 });
    const storeB = ArcaThinReactStore.create({ documentIdHex: doc1, scopeIdHex: scope1 });
    const succStore = ArcaThinReactStore.create({ documentIdHex: doc2, scopeIdHex: scope1 });
    const succPeerStore = ArcaThinReactStore.create({ documentIdHex: doc2, scopeIdHex: scope1 });

    function ThinParagraphView({ componentIdHex }: { readonly componentIdHex: string }) {
      const { component } = useArcaThinComponent(componentIdHex);
      const textField = component?.fields.get("text");
      const textIdHex =
        textField?.kind === "ownedText" ? textField.textIdHex : null;
      const { textView } = useArcaThinText(textIdHex);
      return <p data-comp-id={componentIdHex}>{textView?.visible ?? ""}</p>;
    }

    function ThinScopeView() {
      const snap = useArcaThinSnapshot();
      const { childrenIdsHex } = useArcaThinChildren({ kind: "scopeRoot" });
      return (
        <div>
          <span data-testid="successor-doc">
            {snap.lineage?.seal?.successorDocumentIdHex ?? "unsealed"}
          </span>
          <span data-testid="predecessor-doc">
            {snap.lineage?.predecessor?.predecessorDocumentIdHex ?? "none"}
          </span>
          <span data-testid="refused-count">{snap.refusedCommands.length}</span>
          <div data-testid="blocks">
            {(childrenIdsHex ?? []).map((id) => (
              <ThinParagraphView key={id} componentIdHex={id} />
            ))}
          </div>
        </div>
      );
    }

    const mountedA = mount();
    const mountedB = mount();

    try {
      await storeA.connect(relay.url);
      await storeB.connect(relay.url);

      await act(async () => {
        mountedA.root.render(
          <ArcaThinDocumentProvider store={storeA}>
            <ThinScopeView />
          </ArcaThinDocumentProvider>,
        );
        mountedB.root.render(
          <ArcaThinDocumentProvider store={storeB}>
            <ThinScopeView />
          </ArcaThinDocumentProvider>,
        );
      });

      // Create Paragraph 1 ("Chapter 1") via storeA
      const p1Created = await storeA.executeStep(
        createParagraphStep(storeA.getSnapshot().registryKeys),
      );
      const p1Id = p1Created.created.find((c) => c.kind === "component")!.idHex;
      const p1TextId = p1Created.created.find((c) => c.kind === "text")!.idHex;
      const { before: p1Before, after: p1After } = blockNeighbors([], 0);
      await storeA.executeTransaction([
        attachToScopeRootStep(p1Id, p1Before, p1After),
        { kind: "insertText", textIdHex: p1TextId, scalarIndex: 0, text: "Chapter 1" },
      ]);

      await waitForCondition(
        () =>
          mountedA.container.querySelector("[data-testid='blocks']")?.textContent ===
            "Chapter 1" &&
          mountedB.container.querySelector("[data-testid='blocks']")?.textContent ===
            "Chapter 1",
        5000,
        "initial paragraph rendered on both React trees",
      );

      // Seal (doc1, scope1) -> (doc2, scope1) from storeA
      const lineage = await storeA.sealDocument(doc2, scope1);
      assert.equal(lineage.seal?.successorDocumentIdHex, doc2);

      // Both storeA and storeB (via live unsolicited ScopeLineage push) render successor-doc!
      await waitForCondition(
        () =>
          mountedA.container.querySelector("[data-testid='successor-doc']")?.textContent ===
            doc2 &&
          mountedB.container.querySelector("[data-testid='successor-doc']")?.textContent ===
            doc2,
        5000,
        "both React trees render live seal lineage",
      );

      // storeB attempts local edits on sealed scope -> DocumentSealed Nacks retain refusedCommands
      await assert.rejects(
        () =>
          storeB.executeStep({
            kind: "insertText",
            textIdHex: p1TextId,
            scalarIndex: 9,
            text: " — Draft",
          }),
        (err: unknown) => isArcaError(err) && err.code === "DocumentSealed",
      );

      await waitForCondition(
        () =>
          mountedB.container.querySelector("[data-testid='refused-count']")?.textContent === "1",
        5000,
        "storeB renders refusedCommands count = 1",
      );
      // Archived text remains readable
      assert.equal(
        mountedB.container.querySelector("[data-testid='blocks']")?.textContent,
        "Chapter 1",
      );

      // Plan refused commands on storeB
      const planned = await storeB.planRefusedCommandsReapplication();
      assert.equal(planned.plan.successorDocumentIdHex, doc2);
      assert.equal(planned.plan.steps.length, 1);

      // Connect succStore and succPeerStore to successor (doc2, scope1)
      await succStore.connect(relay.url);
      await succPeerStore.connect(relay.url);
      const succLineage = await succStore.queryLineage();
      assert.equal(succLineage.predecessor?.predecessorDocumentIdHex, doc1);

      // Switch mountedB's provider to succStore!
      await act(async () => {
        mountedB.root.render(
          <ArcaThinDocumentProvider store={succStore}>
            <ThinScopeView />
          </ArcaThinDocumentProvider>,
        );
      });

      await waitForCondition(
        () =>
          mountedB.container.querySelector("[data-testid='predecessor-doc']")?.textContent ===
            doc1 &&
          mountedB.container.querySelector("[data-testid='blocks']")?.textContent ===
            "Chapter 1",
        5000,
        "mountedB renders seeded successor state",
      );

      // Concurrent peer edit in successor BEFORE re-application
      const succChildren = await succPeerStore.readChildren({ kind: "scopeRoot" });
      assert.equal(succChildren.length, 1);
      const succCompView = await succPeerStore.readComponent(succChildren[0]!);
      const succTextField = succCompView.fields.get("text")!;
      assert.equal(succTextField.kind, "ownedText");
      await succPeerStore.executeStep({
        kind: "insertText",
        textIdHex: succTextField.textIdHex,
        scalarIndex: 0,
        text: "[v2] ",
      });

      // Execute reapply plan on succStore and clear refused commands on storeB!
      const execOutcome = await succStore.executeReapplyPlan(planned.plan);
      assert.equal(execOutcome.canUndo, true);
      storeB.clearRefusedCommands();
      assert.equal(storeB.getSnapshot().refusedCommands.length, 0);

      await waitForCondition(
        () =>
          mountedB.container.querySelector("[data-testid='blocks']")?.textContent ===
          "[v2] Chapter 1 — Draft",
        5000,
        "successor React tree renders converged reapplied state without offset drift",
      );
    } finally {
      succPeerStore.dispose();
      succStore.dispose();
      storeA.dispose();
      storeB.dispose();
      await act(async () => {
        mountedA.root.unmount();
        mountedB.root.unmount();
      });
      await relay.close();
    }
  });
});

describe("RM6c Deliverable 2: React store & thin store read queries 7 & 8 and useArcaRootChildren", () => {
  test("ArcaReactStore, useArcaRootChildren, and ArcaThinReactStore expose resolveReference, effectiveRegistry, and rootChildren", async () => {
    const docId = idHex(0xa1);
    const scopeId = idHex(0xa2);
    const store = ArcaReactStore.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0xa3),
    });
    const mounted = mount();

    function RootChildrenProbe() {
      const ids = useArcaRootChildren();
      return <div data-testid="root-children">{ids.join(",")}</div>;
    }

    try {
      await act(async () => {
        mounted.root.render(
          <ArcaRuntimeProvider store={store}>
            <RootChildrenProbe />
          </ArcaRuntimeProvider>,
        );
      });
      assert.equal(
        mounted.container.querySelector("[data-testid='root-children']")?.textContent,
        "",
      );

      let p1Id = "";
      let h1Id = "";
      await act(async () => {
        const p1 = store.createParagraph(0);
        p1Id = p1.created.find((c) => c.kind === "component")!.idHex;
        const h1 = store.createHeading(1, 1);
        h1Id = h1.created.find((c) => c.kind === "component")!.idHex;
      });

      assert.deepEqual(store.rootChildren(), [p1Id, h1Id]);
      assert.equal(
        mounted.container.querySelector("[data-testid='root-children']")?.textContent,
        `${p1Id},${h1Id}`,
      );

      let dsId = "";
      let tvId = "";
      await act(async () => {
        const ds = store.createDataset([{ fieldId: "col", fieldType: "Text" }]);
        dsId = ds.created.find((c) => c.kind === "component")!.idHex;
        const tv = store.createTableView(dsId);
        tvId = tv.created.find((c) => c.kind === "component")!.idHex;
      });

      assert.deepEqual(store.resolveReference(tvId, "source"), {
        state: "resolved",
        targetScopeIdHex: scopeId,
        targetComponentIdHex: dsId,
      });
      const reg = store.effectiveRegistry();
      assert.equal(reg.length, 24);
      assert.ok(reg.some((e) => e.typeId === "core.table-view"));

      // Thin store forwarding check
      const listeners = new Map<string, Set<(ev: unknown) => void>>();
      const sentFrames: ArcaWireFrame[] = [];
      let wsReadyState = 1;
      const mockWs: WebSocketLike = {
        get readyState() {
          return wsReadyState;
        },
        binaryType: "arraybuffer",
        send(data: Uint8Array) {
          const frame = decodeWireFrame(data);
          sentFrames.push(frame);
          if (frame.payload.kind === "clientOpen") {
            queueMicrotask(() => {
              const reply = encodeWireFrame({
                protocolVersion: WIRE_PROTOCOL_VERSION,
                frameType: ArcaWireFrameType.ServerOpen,
                sessionIdHex: idHex(0xa4),
                documentIdHex: docId,
                scopeIdHex: scopeId,
                requestId: frame.requestId,
                checksum: null,
                payload: {
                  kind: "serverOpen",
                  maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
                  presence: true,
                  stateHashHex: store.stateHashHex(),
                  registryKeysBytes: encodeCborValue(Cbor.array([])),
                },
              });
              for (const fn of listeners.get("message") ?? []) {
                fn({ data: reply });
              }
            });
          } else if (frame.payload.kind === "readRequest" && frame.payload.request.kind === "query") {
            const viewBytes = store.readBytes(frame.payload.request.queryBytes);
            queueMicrotask(() => {
              const reply = encodeWireFrame({
                protocolVersion: WIRE_PROTOCOL_VERSION,
                frameType: ArcaWireFrameType.ReadResponse,
                sessionIdHex: idHex(0xa4),
                documentIdHex: docId,
                scopeIdHex: scopeId,
                requestId: frame.requestId,
                checksum: null,
                payload: {
                  kind: "readResponse",
                  stateHashHex: store.stateHashHex(),
                  viewBytes,
                },
              });
              for (const fn of listeners.get("message") ?? []) {
                fn({ data: reply });
              }
            });
          }
        },
        close() {
          wsReadyState = 3;
        },
        addEventListener(type: string, fn: (ev: unknown) => void) {
          let set = listeners.get(type);
          if (!set) {
            set = new Set();
            listeners.set(type, set);
          }
          set.add(fn);
          if (type === "open") {
            queueMicrotask(() => fn({}));
          }
        },
        removeEventListener(type: string, fn: (ev: unknown) => void) {
          listeners.get(type)?.delete(fn);
        },
      };

      const thinStore = ArcaThinReactStore.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        webSocketFactory: () => mockWs,
      });
      try {
        await thinStore.connect("ws://mock-thin-r2");
        assert.deepEqual(await thinStore.rootChildren(), [p1Id, h1Id]);
        assert.deepEqual(await thinStore.resolveReference(tvId, "source"), {
          state: "resolved",
          targetScopeIdHex: scopeId,
          targetComponentIdHex: dsId,
        });
        assert.equal((await thinStore.effectiveRegistry()).length, 24);
        assert.equal(sentFrames.length, 4);
      } finally {
        thinStore.dispose();
      }
    } finally {
      await act(async () => {
        mounted.root.unmount();
      });
      store.free();
    }
  });
});

describe("RM6c Deliverable 3: WB2 React hook memoization across unrelated re-renders and drainOutboundChanges", () => {
  test("useArcaText, useArcaTextBlockOrder, useArcaRootChildren, useArcaCommentRange, useArcaTableProjection, useArcaChartProjection, and useArcaSelectionAnchors preserve === identity and make 0 WASM calls on parent re-renders and drainOutboundChanges", async () => {
    const store = ArcaReactStore.create(runtimeIds(0xb1, 0xb2, 0xb3));
    const peerStore = ArcaReactStore.create(runtimeIds(0xb1, 0xb2, 0xb4));

    const p1 = store.createParagraph(0);
    const rootText = store.createRootText();
    const textIdHex = rootText.created[0]!.idHex;
    const ins1 = store.insertText(textIdHex, 0, "Hello 👋 Memo");
    const commentRes = store.createComment(textIdHex, 0, 5, "Note", "author");
    const commentIdHex = commentRes.created.find((c) => c.kind === "comment")!.idHex;
    const dsRes = store.createDataset([
      { fieldId: "label", fieldType: "Text" },
      { fieldId: "score", fieldType: "Int" },
    ]);
    const dsIdHex = dsRes.created.find((c) => c.kind === "component")!.idHex;
    const cell1 = store.setDatasetCell(dsIdHex, "r1", "label", "Alpha");
    const cell2 = store.setDatasetCell(dsIdHex, "r1", "score", 42);
    const tvRes = store.createTableView(dsIdHex);
    const tvIdHex = tvRes.created.find((c) => c.kind === "component")!.idHex;
    const cvRes = store.createChartView(dsIdHex, "label", "score");
    const cvIdHex = cvRes.created.find((c) => c.kind === "component")!.idHex;

    store.setTrackedSelectionScalar(textIdHex, { startScalar: 0, endScalar: 5 });

    // Replicate setup changes to peerStore via applyChanges so peerStore can author a remote batch later
    peerStore.applyChanges([
      p1.outboundChange,
      rootText.outboundChange,
      ins1.outboundChange,
      commentRes.outboundChange,
      dsRes.outboundChange,
      cell1.outboundChange,
      cell2.outboundChange,
      tvRes.outboundChange,
      cvRes.outboundChange,
    ]);

    const calls = {
      visibleText: 0,
      textBlockOrder: 0,
      rootChildren: 0,
      resolveCommentRange: 0,
      tableProjection: 0,
      chartProjection: 0,
      trackedSelectionScalar: 0,
      trackedSelectionUtf16: 0,
    };

    const origVisibleText = store.visibleText.bind(store);
    store.visibleText = (id: string) => {
      calls.visibleText += 1;
      return origVisibleText(id);
    };
    const origTextBlockOrder = store.textBlockOrder.bind(store);
    store.textBlockOrder = () => {
      calls.textBlockOrder += 1;
      return origTextBlockOrder();
    };
    const origRootChildren = store.rootChildren.bind(store);
    store.rootChildren = () => {
      calls.rootChildren += 1;
      return origRootChildren();
    };
    const origResolveCommentRange = store.resolveCommentRange.bind(store);
    store.resolveCommentRange = (id: string) => {
      calls.resolveCommentRange += 1;
      return origResolveCommentRange(id);
    };
    const origTableProjection = store.tableProjection.bind(store);
    store.tableProjection = (id: string) => {
      calls.tableProjection += 1;
      return origTableProjection(id);
    };
    const origChartProjection = store.chartProjection.bind(store);
    store.chartProjection = (id: string) => {
      calls.chartProjection += 1;
      return origChartProjection(id);
    };
    const origTrackedScalar = store.trackedSelectionScalar.bind(store);
    store.trackedSelectionScalar = (id: string) => {
      calls.trackedSelectionScalar += 1;
      return origTrackedScalar(id);
    };
    const origTrackedUtf16 = store.trackedSelectionUtf16.bind(store);
    store.trackedSelectionUtf16 = (id: string) => {
      calls.trackedSelectionUtf16 += 1;
      return origTrackedUtf16(id);
    };

    interface CapturedProjections {
      readonly text: string;
      readonly blockOrder: readonly string[];
      readonly rootChildren: readonly string[];
      readonly commentRange: ScalarRange;
      readonly tableProj: ReturnType<ArcaReactStore["tableProjection"]>;
      readonly chartProj: ChartProjectionSnapshot;
      readonly selection: ArcaSelectionAnchorsHookResult;
    }

    let latest!: CapturedProjections;
    let triggerParentRerender!: () => void;

    function MemoChild(): React.ReactElement {
      const text = useArcaText(textIdHex);
      const blockOrder = useArcaTextBlockOrder();
      const rootChildren = useArcaRootChildren();
      const commentRange = useArcaCommentRange(commentIdHex);
      const tableProj = useArcaTableProjection(tvIdHex);
      const chartProj = useArcaChartProjection(cvIdHex);
      const selection = useArcaSelectionAnchors(textIdHex);
      latest = {
        text,
        blockOrder,
        rootChildren,
        commentRange,
        tableProj,
        chartProj,
        selection,
      };
      return <div data-testid="memo-text">{text}</div>;
    }

    function MemoParent(): React.ReactElement {
      const [tick, setTick] = React.useState(0);
      triggerParentRerender = () => setTick((n) => n + 1);
      return (
        <div data-tick={tick}>
          <MemoChild />
        </div>
      );
    }

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          <ArcaRuntimeProvider store={store}>
            <MemoParent />
          </ArcaRuntimeProvider>,
        );
      });

      const first = latest;
      assert.equal(first.text, "Hello 👋 Memo");
      assert.equal(first.blockOrder.length, 1);
      assert.equal(first.rootChildren.length, 1);
      assert.deepEqual(first.commentRange, { startScalar: 0, endScalar: 5 });
      assert.equal(first.tableProj.rows.length, 1);
      assert.equal(first.chartProj.points.length, 1);
      assert.deepEqual(first.selection.scalarSelection, { startScalar: 0, endScalar: 5 });

      // Reset call counters after initial render
      for (const k of Object.keys(calls) as Array<keyof typeof calls>) {
        calls[k] = 0;
      }

      // 1. Unrelated parent state re-render -> 0 projection calls & === referential identity
      await act(async () => {
        triggerParentRerender();
      });
      assert.deepEqual(calls, {
        visibleText: 0,
        textBlockOrder: 0,
        rootChildren: 0,
        resolveCommentRange: 0,
        tableProjection: 0,
        chartProjection: 0,
        trackedSelectionScalar: 0,
        trackedSelectionUtf16: 0,
      });
      assert.equal(Object.is(latest.blockOrder, first.blockOrder), true);
      assert.equal(Object.is(latest.rootChildren, first.rootChildren), true);
      assert.equal(Object.is(latest.commentRange, first.commentRange), true);
      assert.equal(Object.is(latest.tableProj, first.tableProj), true);
      assert.equal(Object.is(latest.chartProj, first.chartProj), true);
      assert.equal(Object.is(latest.selection, first.selection), true);
      assert.equal(Object.is(latest.selection.scalarSelection, first.selection.scalarSelection), true);
      assert.equal(Object.is(latest.selection.utf16Selection, first.selection.utf16Selection), true);

      // 2. drainOutboundChanges() mutates pendingOutboundCount without changing stateHashHex -> 0 projection calls & === identity
      assert.equal(store.pendingOutboundChangeCount() > 0, true);
      await act(async () => {
        const drained = store.drainOutboundChanges();
        assert.equal(drained.length > 0, true);
      });
      assert.equal(store.pendingOutboundChangeCount(), 0);
      assert.deepEqual(calls, {
        visibleText: 0,
        textBlockOrder: 0,
        rootChildren: 0,
        resolveCommentRange: 0,
        tableProjection: 0,
        chartProjection: 0,
        trackedSelectionScalar: 0,
        trackedSelectionUtf16: 0,
      });
      assert.equal(Object.is(latest.blockOrder, first.blockOrder), true);
      assert.equal(Object.is(latest.rootChildren, first.rootChildren), true);
      assert.equal(Object.is(latest.commentRange, first.commentRange), true);
      assert.equal(Object.is(latest.tableProj, first.tableProj), true);
      assert.equal(Object.is(latest.chartProj, first.chartProj), true);
      assert.equal(Object.is(latest.selection, first.selection), true);

      // 3. Remote batched applyChanges mutates text + dataset -> hooks recompute cleanly
      const peerEdit1 = peerStore.insertText(textIdHex, 0, "⚡");
      const peerEdit2 = peerStore.setDatasetCell(dsIdHex, "r1", "score", 99);
      await act(async () => {
        store.applyChanges([peerEdit1.outboundChange, peerEdit2.outboundChange]);
      });
      assert.equal(latest.text, "⚡Hello 👋 Memo");
      assert.deepEqual(latest.commentRange, { startScalar: 1, endScalar: 6 });
      assert.deepEqual(latest.selection.scalarSelection, { startScalar: 1, endScalar: 6 });
      assert.equal(latest.chartProj.points[0]?.value, 99);
    } finally {
      await act(async () => {
        mounted.root.unmount();
      });
      store.free();
      peerStore.free();
    }
  });

  test("RM6d: block-kernel-v4-goldens.json verifies all 54 items across ArcaReactStore and wire frames", () => {
    interface BlockKernelTextProjection {
      readonly text_id: string;
      readonly visible_text: string;
      readonly marks: Readonly<Record<string, ReadonlyArray<readonly [number, number, unknown]>>>;
      readonly inline_atoms: ReadonlyArray<{
        readonly kind: string;
        readonly visible_utf16_index: number | null;
      }>;
    }
    interface BlockKernelCase {
      readonly id: string;
      readonly snapshot_blob_hex: string;
      readonly snapshot_blob_hash: string;
      readonly canonical_state_hex: string;
      readonly kernel_state_hash: string;
      readonly registry_hash: string;
      readonly registry_hex: string;
      readonly text_projections: ReadonlyArray<BlockKernelTextProjection>;
    }
    interface BlockKernelGoldenFile {
      readonly cases: ReadonlyArray<BlockKernelCase>;
      readonly rejections: ReadonlyArray<{
        readonly id: string;
        readonly error: string;
        readonly snapshot_blob_hex: string;
      }>;
      readonly changes: ReadonlyArray<{
        readonly id: string;
        readonly change_id: string;
        readonly canonical_cbor_hex: string;
      }>;
      readonly frames: ReadonlyArray<{ readonly id: string; readonly canonical_cbor_hex: string }>;
    }

    const goldenPath = join(
      __dirname,
      "../../../tests/conformance/vectors/block-kernel-v4-goldens.json",
    );
    const goldens = JSON.parse(readFileSync(goldenPath, "utf8")) as BlockKernelGoldenFile;
    assert.equal(goldens.cases.length, 16);
    assert.equal(goldens.rejections.length, 22);
    assert.equal(goldens.changes.length, 7);
    assert.equal(goldens.frames.length, 9);
    assert.equal(
      goldens.cases.length +
        goldens.rejections.length +
        goldens.changes.length +
        goldens.frames.length,
      54,
    );

    const hexBytes = (hex: string): Uint8Array => Uint8Array.from(Buffer.from(hex, "hex"));
    const bytesHex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");
    const scalarToUtf16Offsets = (text: string): number[] => {
      const out = [0];
      let utf16 = 0;
      for (const ch of text) {
        utf16 += ch.length;
        out.push(utf16);
      }
      return out;
    };
    const cborToGoldenJson = (val: CborValue): unknown => {
      switch (val.kind) {
        case "bool":
          return { bool: val.value };
        case "uint":
        case "nint":
          return { int: Number(val.value) };
        case "bytes":
          return { bytes: bytesHex(val.value) };
        case "text":
          return { text: val.value };
        case "array":
          return { array: val.value.map(cborToGoldenJson) };
        case "map": {
          const obj: Record<string, unknown> = {};
          for (const [k, v] of val.value) {
            assert.equal(k.kind, "text");
            obj[k.value] = cborToGoldenJson(v);
          }
          return { map: obj };
        }
        case "null":
          return "null";
      }
    };

    const parseCarriedRegistryEntries = (
      registryHex: string,
    ): Array<{ hashHex: string; manifestHex: string }> => {
      const root = decodeCborRoot(hexBytes(registryHex));
      assert.equal(root.kind, "array");
      assert.equal(root.value.length, 3);
      const entries = root.value[1]!;
      assert.equal(entries.kind, "array");
      return entries.value.map((item: CborValue) => {
        assert.equal(item.kind, "array");
        const hashNode = item.value[0]!;
        const manifestNode = item.value[1]!;
        assert.equal(hashNode.kind, "bytes");
        return {
          hashHex: bytesHex(hashNode.value),
          manifestHex: bytesHex(encodeCborValue(manifestNode)),
        };
      });
    };

    const actorRestore = idHex(0x79);
    for (const c of goldens.cases) {
      const blobBytes = hexBytes(c.snapshot_blob_hex);
      const carried = parseCarriedRegistryEntries(c.registry_hex);
      const rt = ArcaRuntime.fromSnapshot(blobBytes, actorRestore);
      const store = ArcaReactStore.fromSession(new ArcaDocumentSession(rt));
      try {
        assert.equal(store.getSnapshot().stateHashHex, null, `react:${c.id} deferred initial stateHash`);
        assert.equal(store.stateHashHex(), c.kernel_state_hash, `react:${c.id} stateHash`);
        assert.equal(store.getSnapshot().stateHashHex, null, `react:${c.id} deferred snapshot stays null`);
        assert.equal(
          rt.officialRegistrySha256Hex(),
          c.registry_hash,
          `react:${c.id} registryHash`,
        );
        const snap = store.snapshot();
        assert.equal(bytesHex(snap.snapshotBlobBytes), c.snapshot_blob_hex, `react:${c.id} blob`);
        assert.equal(snap.snapshotBlobHashHex, c.snapshot_blob_hash, `react:${c.id} blobHash`);
        assert.equal(
          bytesHex(snap.canonicalStateBytes),
          c.canonical_state_hex,
          `react:${c.id} canonicalState`,
        );
        assert.equal(snap.kernelStateHashHex, c.kernel_state_hash, `react:${c.id} kernelHash`);

        const eff = store.effectiveRegistry();
        assert.equal(eff.length, 24 + carried.length, `react:${c.id} effectiveRegistry`);
        for (const entry of carried) {
          const found = eff.find((e) => e.definitionHashHex === entry.hashHex);
          assert.ok(found, `react:${c.id} carried ${entry.hashHex}`);
          assert.equal(bytesHex(found.manifestBytes), entry.manifestHex);
        }
        assert.equal(Array.isArray(store.rootChildren()), true, `react:${c.id} rootChildren`);

        for (const proj of c.text_projections) {
          const tv = store.readText(proj.text_id);
          assert.equal(tv.visible, proj.visible_text, `react:${c.id} visibleText`);
          assert.equal(store.visibleText(proj.text_id), proj.visible_text, `react:${c.id} store.visibleText`);
          const offsets = scalarToUtf16Offsets(tv.visible);
          const actualMarks: Record<string, Array<[number, number, unknown]>> = {};
          for (const m of tv.marks) {
            const bucket = actualMarks[m.key] ?? [];
            bucket.push([
              offsets[m.start]!,
              offsets[m.end]!,
              cborToGoldenJson(m.value),
            ]);
            actualMarks[m.key] = bucket;
          }
          const expectedMarks: Record<string, ReadonlyArray<readonly [number, number, unknown]>> = {};
          for (const [k, ranges] of Object.entries(proj.marks)) {
            if (ranges.length > 0) {
              expectedMarks[k] = ranges;
            }
          }
          assert.deepEqual(actualMarks, expectedMarks, `react:${c.id} marks`);

          const actualInlines = tv.inlines.map((inl) => ({
            utf16: offsets[inl.index]!,
            kind: inl.kind,
          }));
          const expectedInlines = proj.inline_atoms
            .filter((a) => a.visible_utf16_index !== null)
            .map((a) => ({ utf16: a.visible_utf16_index!, kind: a.kind }))
            .sort((a, b) => a.utf16 - b.utf16);
          assert.deepEqual(actualInlines, expectedInlines, `react:${c.id} inlines`);
        }
      } finally {
        store.free();
      }
    }

    for (const rej of goldens.rejections) {
      assert.throws(
        () => ArcaReactStore.fromSnapshot(hexBytes(rej.snapshot_blob_hex), actorRestore),
        (err: unknown) => {
          assert.equal(isArcaError(err), true, `react:rejection:${rej.id} ArcaError`);
          if (!isArcaError(err)) {
            return false;
          }
          assert.equal(err.code, rej.error, `react:rejection:${rej.id} code`);
          switch (rej.error) {
            case "InvalidComponentPlacement":
              assert.equal(err.status, 24);
              assert.equal(err.subcode, 8);
              break;
            case "OwnershipConflict":
              assert.equal(err.status, 23);
              assert.equal(err.subcode, 6);
              break;
            case "UnsupportedComponentVersion":
              assert.equal(err.status, 23);
              assert.equal(err.subcode, 2);
              break;
            case "UnsupportedStateProfile":
              assert.equal(err.status, 23);
              assert.equal(err.subcode, 3);
              break;
            case "InvalidComponentDefinition":
              assert.equal(err.status, 23);
              assert.equal(err.subcode, 4);
              break;
            case "InvalidSnapshot":
              assert.equal(err.status, 18);
              assert.equal(
                typeof err.subcode === "number" && err.subcode >= 1 && err.subcode <= 13,
                true,
              );
              break;
            case "Structural":
              assert.equal(err.status, 20);
              assert.equal(err.subcode, 0);
              break;
            case "InvalidRange":
              assert.equal(err.status, 8);
              assert.equal(err.subcode, 0);
              break;
            default:
              assert.fail(`unexpected rejection error ${rej.error}`);
          }
          return true;
        },
        `react:rejection:${rej.id}`,
      );
    }

    const changeIds = runtimeIds(0x01, 0x02, 0x09);
    for (const ch of goldens.changes) {
      const changeBytes = hexBytes(ch.canonical_cbor_hex);
      assert.equal(
        computeChangeIdHex(changeBytes),
        ch.change_id,
        `react:change:${ch.id} change_id`,
      );
      const store = ArcaReactStore.create(changeIds);
      try {
        const outcome = store.applyChanges([changeBytes]);
        assert.equal(
          outcome.acceptedChanges + outcome.pendingChanges >= 1,
          true,
          `react:change:${ch.id}`,
        );
      } finally {
        store.free();
      }
    }

    for (const frame of goldens.frames) {
      const raw = hexBytes(frame.canonical_cbor_hex);
      const decoded = decodeWireFrame(raw);
      const reencoded = encodeWireFrame(decoded);
      assert.equal(bytesHex(reencoded), frame.canonical_cbor_hex, `react:frame:${frame.id}`);
    }
  });

  test("RM8c: catalog-parity-v1-goldens.json converges all 51 families across ArcaReactStore", () => {
    interface CatalogParityChange {
      readonly id: string;
      readonly change_id: string;
      readonly canonical_cbor_hex: string;
    }
    interface CatalogParityRead {
      readonly id: string;
      readonly query_cbor_hex: string;
      readonly view_cbor_hex: string;
    }
    interface CatalogParityProjection {
      readonly component_id_hex: string;
      readonly projection_cbor_hex: string;
    }
    interface CatalogParityChartError {
      readonly component_id_hex: string;
      readonly expected_error: string;
    }
    interface CatalogParityFamily {
      readonly id: string;
      readonly category: string;
      readonly subject: string;
      readonly document_id_hex: string;
      readonly scope_id_hex: string;
      readonly changes: readonly CatalogParityChange[];
      readonly canonical_state_hex: string;
      readonly kernel_state_hash: string;
      readonly snapshot_blob_hex: string;
      readonly snapshot_blob_hash: string;
      readonly reads: readonly CatalogParityRead[];
      readonly table_projections?: readonly CatalogParityProjection[];
      readonly chart_projections?: readonly CatalogParityProjection[];
      readonly chart_projection_errors?: readonly CatalogParityChartError[];
    }
    interface CatalogParityGoldenFile {
      readonly format_version: number;
      readonly families: readonly CatalogParityFamily[];
    }

    const goldenPath = join(
      __dirname,
      "../../../tests/conformance/vectors/catalog-parity-v1-goldens.json",
    );
    const goldens = JSON.parse(readFileSync(goldenPath, "utf8")) as CatalogParityGoldenFile;
    assert.equal(goldens.format_version, 1);
    assert.equal(goldens.families.length, 51);

    const hexBytes = (hex: string): Uint8Array => Uint8Array.from(Buffer.from(hex, "hex"));
    const bytesHex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");

    const permutationsOfIndices = (n: number): number[][] => {
      const result: number[][] = [];
      const arr = Array.from({ length: n }, (_, i) => i);
      const swap = (i: number, j: number): void => {
        const tmp = arr[i]!;
        arr[i] = arr[j]!;
        arr[j] = tmp;
      };
      const generate = (k: number): void => {
        if (k === 1) {
          result.push([...arr]);
          return;
        }
        generate(k - 1);
        for (let i = 0; i < k - 1; i += 1) {
          swap(k % 2 === 0 ? i : 0, k - 1);
          generate(k - 1);
        }
      };
      generate(n);
      return result;
    };

    const verifyTypedReadDecode = (
      queryBytes: Uint8Array,
      viewBytes: Uint8Array,
      label: string,
    ): void => {
      const qRoot = decodeCborRoot(queryBytes);
      assert.equal(qRoot.kind, "array", `${label} query must be CBOR array`);
      const tagItem = qRoot.value[0];
      assert.ok(tagItem && tagItem.kind === "uint", `${label} query tag must be uint`);
      const tag = Number(tagItem.value);
      switch (tag) {
        case 1:
          assert.equal(decodeComponentView(viewBytes).componentIdHex.length, 32, label);
          break;
        case 2:
          assert.ok(Array.isArray(decodeComponentChildren(viewBytes)), label);
          break;
        case 3:
          assert.equal(decodeTextView(viewBytes).textIdHex.length, 32, label);
          break;
        case 4:
          assert.ok(Array.isArray(decodeCommentIds(viewBytes)), label);
          break;
        case 5:
          assert.equal(decodeCommentView(viewBytes).commentIdHex.length, 32, label);
          break;
        case 6:
          assert.ok(Array.isArray(decodeRootTexts(viewBytes)), label);
          break;
        case 7: {
          const refView = decodeReferenceResolutionView(viewBytes);
          assert.ok(refView === null || typeof refView.state === "string", label);
          break;
        }
        case 8:
          assert.ok(decodeEffectiveRegistryView(viewBytes).length >= 24, label);
          break;
        case 9: {
          const sp = decodeScopePolicyView(viewBytes);
          assert.ok(
            sp === null || (sp.entries.length >= 1 && sp.effective === sp.entries[0]!.policy),
            label,
          );
          break;
        }
        default:
          assert.fail(`${label} unexpected read query tag ${tag}`);
      }
    };

    const verifyStoreState = (
      store: ArcaReactStore,
      family: CatalogParityFamily,
      ctx: string,
    ): void => {
      assert.equal(store.stateHashHex(), family.kernel_state_hash, `${ctx} stateHashHex`);
      assert.equal(store.getSnapshot().stateHashHex, null, `${ctx} deferred snapshot stays null`);
      const snap = store.snapshot();
      assert.equal(bytesHex(snap.canonicalStateBytes), family.canonical_state_hex, `${ctx} canonical_state_hex`);
      assert.equal(snap.kernelStateHashHex, family.kernel_state_hash, `${ctx} kernel_state_hash`);
      assert.equal(bytesHex(snap.snapshotBlobBytes), family.snapshot_blob_hex, `${ctx} snapshot_blob_hex`);
      assert.equal(snap.snapshotBlobHashHex, family.snapshot_blob_hash, `${ctx} snapshot_blob_hash`);

      for (const rd of family.reads) {
        const queryBytes = hexBytes(rd.query_cbor_hex);
        const viewBytes = store.session.readBytes(queryBytes);
        assert.equal(bytesHex(viewBytes), rd.view_cbor_hex, `${ctx}:read:${rd.id}`);
        verifyTypedReadDecode(queryBytes, viewBytes, `${ctx}:read:${rd.id}`);
      }

      for (const tp of family.table_projections ?? []) {
        const proj = store.tableProjection(tp.component_id_hex);
        assert.equal(proj.componentIdHex, tp.component_id_hex, `${ctx}:tableProj:id`);
        assert.equal(bytesHex(proj.projectionBytes), tp.projection_cbor_hex, `${ctx}:tableProj:cbor`);
      }

      for (const cp of family.chart_projections ?? []) {
        const proj = store.chartProjection(cp.component_id_hex);
        assert.equal(proj.componentIdHex, cp.component_id_hex, `${ctx}:chartProj:id`);
        assert.equal(bytesHex(proj.projectionBytes), cp.projection_cbor_hex, `${ctx}:chartProj:cbor`);
      }

      for (const cpe of family.chart_projection_errors ?? []) {
        assert.throws(
          () => store.chartProjection(cpe.component_id_hex),
          (err: unknown) =>
            isArcaError(err) &&
            err.code === cpe.expected_error &&
            err.code === "InvalidRange" &&
            err.status === 8 &&
            err.subcode === 0,
          `${ctx}:chartProjErr:${cpe.component_id_hex}`,
        );
      }
    };

    const observerActor = idHex(0xfb);
    let totalPermutations = 0;

    for (const family of goldens.families) {
      const changeBytesList = family.changes.map((ch) => {
        const bytes = hexBytes(ch.canonical_cbor_hex);
        assert.equal(
          computeChangeIdHex(bytes),
          ch.change_id,
          `react:${family.id}:${ch.id} change_id`,
        );
        return bytes;
      });

      const perms = permutationsOfIndices(changeBytesList.length);
      let sawPending = false;
      for (let pIdx = 0; pIdx < perms.length; pIdx += 1) {
        const order = perms[pIdx]!;
        const store = ArcaReactStore.create({
          documentIdHex: family.document_id_hex,
          scopeIdHex: family.scope_id_hex,
          actorIdHex: observerActor,
        });
        try {
          let lastPending = -1;
          for (const idx of order) {
            const applied = store.applyChange(changeBytesList[idx]!);
            if (applied.pendingChanges > 0) {
              sawPending = true;
            }
            lastPending = applied.pendingChanges;
          }
          assert.equal(lastPending, 0, `react:${family.id}:perm-${pIdx} pendingChanges`);
          assert.equal(
            store.getSnapshot().stateHashHex,
            null,
            `react:${family.id}:perm-${pIdx} deferred stateHashHex`,
          );
          assert.equal(
            store.stateHashHex(),
            family.kernel_state_hash,
            `react:${family.id}:perm-${pIdx} stateHashHex`,
          );
          if (pIdx === 0 || pIdx === perms.length - 1) {
            verifyStoreState(store, family, `react:${family.id}:perm-${pIdx}`);
          }
        } finally {
          store.free();
        }
        totalPermutations += 1;
      }
      assert.equal(
        sawPending,
        true,
        `react:${family.id} must buffer pending changes on out-of-order permutations`,
      );

      // Batched applyChanges (forward and reversed)
      for (const [batchLabel, list] of [
        ["batch-fwd", changeBytesList],
        ["batch-rev", [...changeBytesList].reverse()],
      ] as const) {
        const store = ArcaReactStore.create({
          documentIdHex: family.document_id_hex,
          scopeIdHex: family.scope_id_hex,
          actorIdHex: observerActor,
        });
        try {
          const applied = store.applyChanges(list);
          assert.equal(applied.pendingChanges, 0, `react:${family.id}:${batchLabel} pending`);
          assert.equal(
            applied.stateHashHex,
            null,
            `react:${family.id}:${batchLabel} deferred hash`,
          );
          assert.equal(
            store.stateHashHex(),
            family.kernel_state_hash,
            `react:${family.id}:${batchLabel} hash`,
          );
          verifyStoreState(store, family, `react:${family.id}:${batchLabel}`);
        } finally {
          store.free();
        }
      }

      // Snapshot restore
      const restored = ArcaReactStore.fromSnapshot(
        hexBytes(family.snapshot_blob_hex),
        observerActor,
      );
      try {
        verifyStoreState(restored, family, `react:${family.id}:fromSnapshot`);
      } finally {
        restored.free();
      }
    }

    assert.equal(totalPermutations, 648);
  });
});

function mount(): { container: HTMLDivElement; root: Root } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  return { container, root: createRoot(container) };
}

function runtimeIds(
  documentByte: number,
  scopeByte: number,
  actorByte: number,
) {
  return {
    documentIdHex: idHex(documentByte),
    scopeIdHex: idHex(scopeByte),
    actorIdHex: idHex(actorByte),
  };
}

function idHex(byte: number): string {
  return Array.from({ length: 16 }, () =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

// The frozen F1 pin is read, never written; ArcaReactStore must equal it by value.
function loadConnectorDigestPin(): ConnectorVectorDigest[] {
  const pinPath = join(
    __dirname,
    "../../../tests/conformance/vectors/connector-digests-v1.json",
  );
  const pin = JSON.parse(readFileSync(pinPath, "utf8")) as {
    format_version: number;
    digests: ConnectorVectorDigest[];
  };
  assert.equal(pin.format_version, 1);
  assert.equal(pin.digests.length, 29);
  return pin.digests;
}

function loadConformanceVectorBundle(): ConformanceVectorBundle {
  const vectorsDir = join(__dirname, "../../../tests/conformance/vectors");
  const textVectors = JSON.parse(
    readFileSync(join(vectorsDir, "text-v1-cases.json"), "utf8"),
  );
  const replicationVectors = JSON.parse(
    readFileSync(join(vectorsDir, "replication-v1-cases.json"), "utf8"),
  );
  const binaryGoldens = JSON.parse(
    readFileSync(join(vectorsDir, "binary-v1-goldens.json"), "utf8"),
  );
  return {
    textVectors,
    replicationVectors,
    binaryGoldens,
  };
}

async function waitForCondition(
  predicate: () => boolean,
  timeoutMs: number,
  description: string,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    let matched = false;
    await act(async () => {
      matched = predicate();
    });
    if (matched) {
      return;
    }
    await new Promise((r) => setTimeout(r, 15));
  }
  throw new Error(`Timed out waiting for condition: ${description}`);
}

function resolveRelayBinaryPath(): string {
  const repoRoot = join(__dirname, "../../..");
  const candidates = [
    process.env.ARCA9_RELAY_BIN,
    process.env.ARCANINE_RELAY_BIN,
    join(repoRoot, "runtime/target/debug/arca9-relay"),
    join(repoRoot, "runtime/target/release/arca9-relay"),
  ].filter((p): p is string => Boolean(p));
  for (const candidate of candidates) {
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(
    "arca9-relay binary not found in runtime/target/{debug,release}",
  );
}

function startLiveRelayServer(
  documentIdHex: string,
  scopeIdHex: string,
  extraArgs: readonly string[] = [],
  envOverrides?: Readonly<Record<string, string>>,
): Promise<{
  readonly url: string;
  readonly close: () => Promise<void>;
}> {
  const binPath = resolveRelayBinaryPath();
  return new Promise((resolve, reject) => {
    const child = spawn(
      binPath,
      [
        "--bind",
        "127.0.0.1:0",
        "--document-id",
        documentIdHex,
        "--scope-id",
        scopeIdHex,
        ...extraArgs,
      ],
      {
        stdio: ["ignore", "pipe", "pipe"],
        env: envOverrides ? { ...process.env, ...envOverrides } : process.env,
      },
    );
    let stdoutBuf = "";
    let stderrBuf = "";
    let settled = false;

    const cleanup = (): Promise<void> =>
      new Promise((res) => {
        if (child.exitCode !== null || child.killed) {
          res();
          return;
        }
        child.once("exit", () => res());
        child.kill("SIGTERM");
      });

    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");

    child.stdout.on("data", (chunk: string) => {
      stdoutBuf += chunk;
      const lines = stdoutBuf.split("\n");
      for (const line of lines) {
        if (line.startsWith("ARCANINE_RELAY_LISTENING ")) {
          const parts = line.trim().split(/\s+/);
          const wsUrl = parts[1];
          if (wsUrl && !settled) {
            settled = true;
            resolve({
              url: wsUrl,
              close: cleanup,
            });
          }
        }
      }
    });

    child.stderr.on("data", (chunk: string) => {
      stderrBuf += chunk;
    });

    child.once("error", (err) => {
      if (!settled) {
        settled = true;
        reject(err);
      }
    });

    child.once("exit", (code) => {
      if (!settled) {
        settled = true;
        reject(
          new Error(
            `arcanine-relay exited early (code=${String(code)}): ${stderrBuf}`,
          ),
        );
      }
    });
  });
}

function startMultiRoomLiveRelayServer(
  extraArgs: readonly string[] = [],
): Promise<{
  readonly url: string;
  readonly close: () => Promise<void>;
}> {
  const binPath = resolveRelayBinaryPath();
  return new Promise((resolve, reject) => {
    const child = spawn(
      binPath,
      ["--bind", "127.0.0.1:0", "--multi-room", ...extraArgs],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    let stdoutBuf = "";
    let stderrBuf = "";
    let settled = false;

    const cleanup = (): Promise<void> =>
      new Promise((res) => {
        if (child.exitCode !== null || child.killed) {
          res();
          return;
        }
        child.once("exit", () => res());
        child.kill("SIGTERM");
      });

    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");

    child.stdout.on("data", (chunk: string) => {
      stdoutBuf += chunk;
      const lines = stdoutBuf.split("\n");
      for (const line of lines) {
        if (line.startsWith("ARCANINE_RELAY_LISTENING ")) {
          const parts = line.trim().split(/\s+/);
          const wsUrl = parts[1];
          if (wsUrl && !settled) {
            settled = true;
            resolve({
              url: wsUrl,
              close: cleanup,
            });
          }
        }
      }
    });

    child.stderr.on("data", (chunk: string) => {
      stderrBuf += chunk;
    });

    child.once("error", (err) => {
      if (!settled) {
        settled = true;
        reject(err);
      }
    });

    child.once("exit", (code) => {
      if (!settled) {
        settled = true;
        reject(
          new Error(
            `arcanine-relay --multi-room exited early (code=${String(code)}): ${stderrBuf}`,
          ),
        );
      }
    });
  });
}

function mintReactTestRoomTicketHs256(
  secret: string,
  claims: {
    readonly sub: string;
    readonly doc: string;
    readonly scope: string;
    readonly perms: readonly string[];
    readonly exp: number;
  },
): string {
  const header = Buffer.from(
    JSON.stringify({ alg: "HS256", typ: "JWT" }),
    "utf8",
  ).toString("base64url");
  const payload = Buffer.from(JSON.stringify(claims), "utf8").toString(
    "base64url",
  );
  const signingInput = `${header}.${payload}`;
  const sig = createHmac("sha256", Buffer.from(secret, "utf8"))
    .update(signingInput, "utf8")
    .digest()
    .toString("base64url");
  return `${signingInput}.${sig}`;
}

describe("AUTH2: React Room Ticket Authentication (SPEC-013)", () => {
  test("@arca9/react and @arca9/react/client expose ticket helpers and connect ArcaThinReactStore + ArcaRelaySyncSession to arca9-relay --require-auth", async () => {
    assert.equal(ARCANINE_WS_SUBPROTOCOL, "arcanine.v4");
    assert.equal(ARCANINE_TICKET_SUBPROTOCOL_PREFIX, "arcanine.ticket.");
    assert.deepEqual(buildArcaWebSocketProtocols(), ["arcanine.v4"]);

    const thinClientMjsPath = join(__dirname, "../dist/thin_client.mjs");
    const blocksBundleMjsPath = join(__dirname, "../dist/blocks.bundle.mjs");
    const thinMjsSrc = readFileSync(thinClientMjsPath, "utf8");
    const blocksMjsSrc = readFileSync(blocksBundleMjsPath, "utf8");
    for (const [label, src] of [
      ["dist/thin_client.mjs", thinMjsSrc],
      ["dist/blocks.bundle.mjs", blocksMjsSrc],
    ] as const) {
      assert.equal(
        /WebAssembly|collab_wasm|WasmRuntime|require\s*\(|['"]node:/.test(src),
        false,
        `${label} must stay 100% WASM-free and Node-free`,
      );
    }

    const thinClientMod = (await import(
      pathToFileURL(thinClientMjsPath).href
    )) as Record<string, unknown>;
    assert.equal(thinClientMod.ARCANINE_WS_SUBPROTOCOL, "arcanine.v4");
    assert.equal(
      thinClientMod.ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
      "arcanine.ticket.",
    );
    assert.equal(typeof thinClientMod.buildArcaWebSocketProtocols, "function");

    const docHex = "d1".repeat(16);
    const scopeHex = "d2".repeat(16);
    const secret = "arcanine-auth2-react-live-test-secret-key-at-least-32-bytes";
    const nowSec = Math.floor(Date.now() / 1000);
    const relay = await startLiveRelayServer(
      docHex,
      scopeHex,
      [
        "--require-auth",
        "--auth-hs256-secret-env",
        "ARCANINE_TEST_REACT_HS256_SECRET",
      ],
      { ARCANINE_TEST_REACT_HS256_SECRET: secret },
    );

    const rwTicket = mintReactTestRoomTicketHs256(secret, {
      sub: "react-user",
      doc: docHex,
      scope: scopeHex,
      perms: ["read", "write"],
      exp: nowSec + 300,
    });

    const thinStoreUnauth = ArcaThinReactStore.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
    });
    let providerCalls = 0;
    const thinStoreAuth = ArcaThinReactStore.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      ticket: async () => {
        providerCalls += 1;
        return rwTicket;
      },
    });
    const fullStore = ArcaReactStore.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: "e1".repeat(16),
    });
    const relaySync = new ArcaRelaySyncSession({
      sessionIdHex: "e2".repeat(16),
      document: fullStore.session,
      ticket: rwTicket,
    });

    try {
      await assert.rejects(() => thinStoreUnauth.connect(relay.url));
      assert.equal(thinStoreUnauth.getSnapshot().status, "failed");

      const snap = await thinStoreAuth.connect(relay.url);
      assert.equal(snap.status, "connected");
      assert.equal(providerCalls, 1);

      const created = await thinStoreAuth.executeStep({
        kind: "createRootText",
      });
      const textIdHex = created.created[0]!.idHex;
      await thinStoreAuth.executeStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: "hello react auth",
      });

      await relaySync.connect(relay.url);
      assert.equal(fullStore.visibleText(textIdHex), "hello react auth");
    } finally {
      relaySync.dispose();
      fullStore.free();
      thinStoreAuth.dispose();
      thinStoreUnauth.dispose();
      await relay.close();
    }
  });
});

describe("Packaging hygiene and scalarIndex validation", () => {
  test("connectors/react/dist/ contains zero compiled *.test.* artifacts and ArcaReactStore rejects invalid scalarIndex values with RangeError", () => {
    const distDir = join(__dirname, "../dist");
    const walk = (dir: string): string[] => {
      const out: string[] = [];
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        if (entry.isDirectory()) {
          out.push(...walk(full));
        } else {
          out.push(full);
        }
      }
      return out;
    };
    const testArtifacts = walk(distDir).filter((filePath) =>
      /\.test\./.test(filePath),
    );
    assert.deepEqual(
      testArtifacts,
      [],
      `connectors/react/dist/ must not contain test artifacts: ${testArtifacts.join(", ")}`,
    );

    const store = ArcaReactStore.create({
      documentIdHex: "e1".repeat(16),
      scopeIdHex: "e2".repeat(16),
      actorIdHex: "e3".repeat(16),
    });
    try {
      const created = store.createRootText();
      const textIdHex = created.created[0]!.idHex;
      store.insertText(textIdHex, 0, "Hello");
      for (const bad of [
        -1,
        1.5,
        Number.NaN,
        Number.POSITIVE_INFINITY,
        Number.NEGATIVE_INFINITY,
        0x1_0000_0000,
      ]) {
        assert.throws(() => store.insertText(textIdHex, bad, "X"), RangeError);
        assert.throws(() => store.deleteText(textIdHex, bad, 1), RangeError);
        assert.throws(
          () => store.setMark(textIdHex, bad, 1, "core.bold", true, "Fixed"),
          RangeError,
        );
        assert.throws(
          () => store.anchorAt(textIdHex, bad, "BeforeConcurrent"),
          RangeError,
        );
        assert.throws(
          () =>
            store.setTrackedSelectionScalar(textIdHex, {
              startScalar: bad,
              endScalar: 1,
            }),
          RangeError,
        );
      }
      assert.equal(store.visibleText(textIdHex), "Hello");
    } finally {
      store.free();
    }
  });
});

describe("E1: ArcaReactStore.executeHostCommand & ArcaThinReactStore reconnect/refresh", () => {
  test("E1.1 React: ArcaReactStore.executeHostCommand commits create+attach+insert+mark as one ChangeBody and one atomic undoSession step", () => {
    const storeA = ArcaReactStore.create(runtimeIds(0xf1, 0xf2, 0xf3));
    const storeB = ArcaReactStore.create(runtimeIds(0xf1, 0xf2, 0xf4));
    const outbound: Uint8Array[] = [];
    const unsub = storeA.subscribeOutboundChanges((bytes) => {
      outbound.push(bytes);
    });

    try {
      const tx = storeA.beginTransaction(true);
      const created = storeA.executeHostCommand(
        tx,
        encodeHostStep(createParagraphStep(storeA.registryKeys())),
      );
      const blockIdHex = created.created.find((c) => c.kind === "component")?.idHex;
      const textIdHex = created.created.find((c) => c.kind === "text")?.idHex;
      assert.ok(blockIdHex && textIdHex);

      storeA.executeHostCommand(
        tx,
        encodeHostStep(attachToScopeRootStep(blockIdHex, { kind: "start" }, { kind: "end" })),
      );
      storeA.executeHostCommand(
        tx,
        encodeHostStep({
          kind: "insertText",
          textIdHex,
          scalarIndex: 0,
          text: "React atomic block",
        }),
      );
      storeA.executeHostCommand(
        tx,
        encodeHostStep({
          kind: "setMark",
          textIdHex,
          startScalar: 6,
          endScalar: 12,
          key: "core.italic",
          value: Cbor.bool(true),
          boundaryMode: "Expanding",
        }),
      );
      assert.equal(outbound.length, 0);

      const commit = storeA.commitTransaction(tx);
      assert.equal(outbound.length, 1);
      assert.deepEqual(storeA.rootChildren(), [blockIdHex]);
      assert.equal(storeA.visibleText(textIdHex), "React atomic block");
      assert.equal(storeA.readText(textIdHex).marks.length, 1);

      storeB.applyChange(commit.outboundChange);
      assert.equal(storeB.stateHashHex(), storeA.stateHashHex());
      assert.deepEqual(storeB.rootChildren(), [blockIdHex]);

      // One undoSession() reverts both block creation and text/mark edits atomically
      const undoCommit = storeA.undoSession();
      assert.ok(undoCommit !== null);
      assert.equal(storeA.canUndo(), false);
      assert.deepEqual(storeA.rootChildren(), []);
      assert.equal(storeA.visibleText(textIdHex), "");

      storeB.applyChange(undoCommit.outboundChange);
      assert.equal(storeB.stateHashHex(), storeA.stateHashHex());
      assert.deepEqual(storeB.rootChildren(), []);
    } finally {
      unsub();
      storeA.free();
      storeB.free();
    }
  });

  test("E1.3 React: ArcaThinReactStore forwards reconnect options, surfaces isReconnecting -> reconnectCount === 1 in React UI, supports refreshAndReconnect, and cancels timers on dispose", async () => {
    type Listener = (event: unknown) => void;
    class MockReactThinWs implements WebSocketLike {
      binaryType = "arraybuffer";
      readyState = 0;
      readonly protocols: readonly string[];
      private readonly listeners = {
        open: new Set<Listener>(),
        message: new Set<Listener>(),
        error: new Set<Listener>(),
        close: new Set<Listener>(),
      };

      constructor(
        protocols: readonly string[] | undefined,
        private readonly onSend?: (frame: ArcaWireFrame, sock: MockReactThinWs) => void,
      ) {
        this.protocols = protocols ? [...protocols] : [];
      }

      addEventListener(type: "open" | "message" | "error" | "close", fn: Listener): void {
        this.listeners[type].add(fn);
      }

      removeEventListener(type: "open" | "message" | "error" | "close", fn: Listener): void {
        this.listeners[type].delete(fn);
      }

      send(data: Uint8Array | ArrayBuffer): void {
        const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
        this.onSend?.(decodeWireFrame(bytes), this);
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

    const documentIdHex = idHex(0x91);
    const scopeIdHex = idHex(0x92);
    const scheduled: Array<{ readonly fn: () => void; cancelled: boolean }> = [];
    const delays: number[] = [];
    const retryScheduler: ArcaRetryScheduler = (retry, delayMs) => {
      delays.push(delayMs);
      const entry = { fn: retry, cancelled: false };
      scheduled.push(entry);
      return () => {
        entry.cancelled = true;
      };
    };

    let ticketCalls = 0;
    let socketCount = 0;
    const sockets: MockReactThinWs[] = [];

    const store = ArcaThinReactStore.create({
      documentIdHex,
      scopeIdHex,
      autoReconnect: true,
      reconnectBaseDelayMs: 40,
      reconnectMaxDelayMs: 200,
      maxReconnectAttempts: 5,
      maxTokenRefreshAttempts: 3,
      retryScheduler,
      ticket: async () => {
        ticketCalls += 1;
        return `react.jwt.v${ticketCalls}`;
      },
      webSocketFactory: (_url, protocols) => {
        const idx = (socketCount += 1);
        const actorHex = idHex(0xa0 + idx);
        const sock = new MockReactThinWs(protocols, (frame, s) => {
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
                  stateHashHex: `${idx}`.repeat(64).slice(0, 64),
                  registryKeysBytes: encodeCborValue(Cbor.array([])),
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

    function ReconnectStatusProbe(): React.ReactElement {
      const snap: ArcaThinReactStoreSnapshot = useArcaThinSnapshot();
      return (
        <div
          data-testid="thin-reconnect-probe"
          data-status={snap.status}
          data-reconnecting={String(snap.isReconnecting)}
          data-attempt={String(snap.reconnectAttempt)}
          data-reconnect-count={String(snap.reconnectCount)}
        />
      );
    }

    const mounted = mount();
    try {
      await act(async () => {
        mounted.root.render(
          <ArcaThinDocumentProvider store={store}>
            <ReconnectStatusProbe />
          </ArcaThinDocumentProvider>,
        );
      });

      const probe = () =>
        mounted.container.querySelector('[data-testid="thin-reconnect-probe"]')!;

      await act(async () => {
        await store.connect("ws://mock.react-reconnect");
      });
      assert.equal(probe().getAttribute("data-status"), "connected");
      assert.equal(probe().getAttribute("data-reconnecting"), "false");
      assert.equal(probe().getAttribute("data-attempt"), "0");
      assert.equal(probe().getAttribute("data-reconnect-count"), "0");
      assert.equal(ticketCalls, 1);

      // Unexpected drop -> React renders isReconnecting=true, attempt=1
      await act(async () => {
        sockets[0]!.close();
      });
      assert.equal(probe().getAttribute("data-status"), "connecting");
      assert.equal(probe().getAttribute("data-reconnecting"), "true");
      assert.equal(probe().getAttribute("data-attempt"), "1");
      assert.equal(probe().getAttribute("data-reconnect-count"), "0");
      assert.deepEqual(delays, [40]);

      // Flush scheduled reconnect -> fresh ticket, ServerOpen -> reconnectCount === 1
      await act(async () => {
        const next = scheduled.shift()!;
        next.cancelled = true;
        next.fn();
        await waitForCondition(
          () => store.getSnapshot().status === "connected",
          1000,
          "ArcaThinReactStore reconnected",
        );
      });
      assert.equal(probe().getAttribute("data-status"), "connected");
      assert.equal(probe().getAttribute("data-reconnecting"), "false");
      assert.equal(probe().getAttribute("data-attempt"), "0");
      assert.equal(probe().getAttribute("data-reconnect-count"), "1");
      assert.equal(ticketCalls, 2);
      assert.deepEqual(sockets[1]!.protocols, [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}react.jwt.v2`,
      ]);

      // Proactive refreshAndReconnect -> reconnectCount === 2 with rotated ticket
      await act(async () => {
        const snap = await store.refreshAndReconnect();
        assert.equal(snap.reconnectCount, 2);
      });
      assert.equal(probe().getAttribute("data-reconnect-count"), "2");
      assert.equal(ticketCalls, 3);
      assert.deepEqual(sockets[2]!.protocols, [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}react.jwt.v3`,
      ]);

      // Drop again, then dispose() -> cancels pending reconnect timer cleanly
      await act(async () => {
        sockets[2]!.close();
      });
      assert.equal(scheduled.filter((e) => !e.cancelled).length, 1);
      store.dispose();
      assert.equal(scheduled.filter((e) => !e.cancelled).length, 0);
    } finally {
      store.dispose();
      await act(async () => {
        mounted.root.unmount();
      });
      mounted.container.remove();
    }
  });
});

describe("Wave 1 React Store & Thin Store: Scope Policy (Item 1) & Structural Ticket Authz", () => {
  test("ArcaReactStore exposes readScopePolicy, setScopePolicy, setAuthoringPrivileges, and hasStructuralPrivilege", () => {
    assert.ok(ARCANINE_ROOM_TICKET_PERMISSIONS.includes("structural"));
    const store = ArcaReactStore.create({
      documentIdHex: "a1".repeat(16),
      scopeIdHex: "a2".repeat(16),
      actorIdHex: "a3".repeat(16),
    });
    try {
      assert.equal(store.hasStructuralPrivilege(), false);
      assert.equal(store.readScopePolicy(), null);
      const policy = {
        scopeRoot: {
          allowedDefinitions: [{ typeId: "core.paragraph", schemaVersion: 1 }],
          max: 10,
        },
        textPolicyOverrides: [
          {
            definition: { typeId: "core.paragraph", schemaVersion: 1 },
            field: "text",
            allowedMarks: ["core.bold"],
            allowedInlines: [] as const,
          },
        ],
      };
      assert.throws(
        () => store.setScopePolicy(policy),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "PermissionDenied" &&
          err.status === 4 &&
          err.subcode === 0,
      );
      store.setAuthoringPrivileges(true);
      assert.equal(store.hasStructuralPrivilege(), true);
      store.setScopePolicy(policy);
      const state = store.readScopePolicy();
      assert.ok(state !== null);
      assert.equal(state.entries.length, 1);
      assert.equal(state.effective.scopeRoot?.max, 10);
      assert.deepEqual(state.effective.textPolicyOverrides[0]?.allowedMarks, ["core.bold"]);
      assert.deepEqual(state.effective.textPolicyOverrides[0]?.allowedInlines, []);
      store.setAuthoringPrivileges(false);
      assert.equal(store.hasStructuralPrivilege(), false);
    } finally {
      store.free();
    }
  });

  test("ArcaThinReactStore exposes readScopePolicy and setScopePolicy over live authenticated arca9-relay", async () => {
    const docHex = "b1".repeat(16);
    const scopeHex = "b2".repeat(16);
    const secret = "react-wave1-thin-relay-hs256-secret-key-at-least-32-bytes!!";
    const nowSec = Math.floor(Date.now() / 1000);
    const relay = await startLiveRelayServer(
      docHex,
      scopeHex,
      [
        "--require-auth",
        "--auth-hs256-secret-env",
        "ARCANINE_REACT_WAVE1_SECRET",
        "--auth-clock-skew-secs",
        "0",
      ],
      { ARCANINE_REACT_WAVE1_SECRET: secret },
    );

    const structuralJwt = mintReactTestRoomTicketHs256(secret, {
      sub: "react-admin",
      doc: docHex,
      scope: scopeHex,
      perms: ["read", "write", "structural"],
      exp: nowSec + 300,
    });
    const writerJwt = mintReactTestRoomTicketHs256(secret, {
      sub: "react-writer",
      doc: docHex,
      scope: scopeHex,
      perms: ["read", "write"],
      exp: nowSec + 300,
    });

    const adminStore = ArcaThinReactStore.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      ticket: structuralJwt,
    });
    const writerStore = ArcaThinReactStore.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      ticket: writerJwt,
    });

    try {
      await adminStore.connect(relay.url);
      await writerStore.connect(relay.url);
      assert.equal(await writerStore.readScopePolicy(), null);

      const policy = {
        scopeRoot: {
          allowedDefinitions: [{ typeId: "core.paragraph", schemaVersion: 1 }],
          allowedCapabilities: ["core.flow-block"],
          max: 24,
        },
        textPolicyOverrides: [
          {
            definition: { typeId: "core.paragraph", schemaVersion: 1 },
            field: "text",
            allowedMarks: ["core.bold", "core.italic"],
          },
        ],
      };

      await assert.rejects(
        () => writerStore.setScopePolicy(policy),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );

      await adminStore.setScopePolicy(policy);
      const readBack = await writerStore.readScopePolicy();
      assert.ok(readBack !== null);
      assert.equal(readBack.entries.length, 1);
      assert.equal(readBack.effective.scopeRoot?.max, 24);
      assert.deepEqual(readBack.effective.scopeRoot?.allowedCapabilities, ["core.flow-block"]);
      assert.deepEqual(readBack.effective.textPolicyOverrides[0]?.allowedMarks, [
        "core.bold",
        "core.italic",
      ]);
      assert.equal(readBack.effective.textPolicyOverrides[0]?.allowedInlines, null);
    } finally {
      adminStore.dispose();
      writerStore.dispose();
      await relay.close();
    }
  });
});

describe("Wave 0 Item 11: ArcaReactStore deferred hashMode and revision-keyed hooks", () => {
  test("ArcaReactStore defaults to deferred hashMode, computes exact stateHashHex on demand, and supports hashMode: eager", async () => {
    const ids = runtimeIds(0x91, 0x92, 0x93);
    const deferredStore = ArcaReactStore.create(ids);
    const eagerStore = ArcaReactStore.create(ids, undefined, {
      hashMode: "eager",
    });

    const underlyingRuntime = (
      deferredStore.session as unknown as { runtime: ArcaRuntime }
    ).runtime;
    const origStateHashHex = underlyingRuntime.stateHashHex.bind(underlyingRuntime);
    let wasmHashCalls = 0;
    underlyingRuntime.stateHashHex = () => {
      wasmHashCalls += 1;
      return origStateHashHex();
    };

    const mounted = mount();
    let observedSnap = null as ArcaSnapshot | null;
    let visibleTextCalls = 0;
    const origVisibleText = deferredStore.visibleText.bind(deferredStore);
    deferredStore.visibleText = (textIdHex: string) => {
      visibleTextCalls += 1;
      return origVisibleText(textIdHex);
    };

    const rootCommit = deferredStore.createRootText();
    const eagerRoot = eagerStore.createRootText();
    const textIdHex = rootCommit.created[0]!.idHex;
    assert.equal(rootCommit.stateHashHex, null);
    assert.equal(typeof eagerRoot.stateHashHex, "string");
    assert.equal(eagerRoot.stateHashHex!.length, 64);

    function Probe(): React.ReactElement {
      observedSnap = useArcaSnapshot();
      const text = useArcaText(textIdHex);
      return <span data-testid="deferred-text">{text}</span>;
    }

    try {
      await act(async () => {
        mounted.root.render(
          <ArcaRuntimeProvider store={deferredStore}>
            <Probe />
          </ArcaRuntimeProvider>,
        );
      });

      assert.equal(observedSnap!.stateHashHex, null);
      assert.equal(wasmHashCalls, 0);

      await act(async () => {
        deferredStore.insertText(textIdHex, 0, "Hello deferred React");
        eagerStore.insertText(textIdHex, 0, "Hello deferred React");
      });

      assert.equal(mounted.container.textContent, "Hello deferred React");
      assert.equal(observedSnap!.stateHashHex, null);
      assert.equal(
        wasmHashCalls,
        0,
        "React edits and re-renders in deferred mode must make 0 runtime.stateHashHex() calls",
      );

      const callsBeforeHash = visibleTextCalls;
      const snapBeforeHash = deferredStore.getSnapshot();
      const computed = deferredStore.stateHashHex();
      assert.equal(wasmHashCalls, 1);
      assert.equal(computed, eagerStore.stateHashHex());
      assert.equal(
        Object.is(deferredStore.getSnapshot(), snapBeforeHash),
        true,
        "stateHashHex() must preserve useSyncExternalStore snapshot object identity",
      );
      assert.equal(deferredStore.getSnapshot().stateHashHex, null);
      assert.equal(deferredStore.stateHashHex(), computed);
      assert.equal(wasmHashCalls, 1);

      // Re-rendering at the same revision does not re-read visibleText after explicit stateHashHex()
      await act(async () => {
        mounted.root.render(
          <ArcaRuntimeProvider store={deferredStore}>
            <Probe />
          </ArcaRuntimeProvider>,
        );
      });
      assert.equal(visibleTextCalls, callsBeforeHash);
    } finally {
      await act(async () => {
        mounted.root.unmount();
      });
      deferredStore.free();
      eagerStore.free();
    }
  });
});

describe("Wave 3 (ADR-0029 Group 2A): React stores and mid-session G6 undo checkpoints", () => {
  test("ArcaReactStore exposes Wave 3 reads, budgets, tombstoneSubtree, undoMark/undoToMark, and seedSuccessor successorIdMap", () => {
    const store = ArcaReactStore.create(runtimeIds(0xd1, 0xd2, 0xd3));
    const startRef = { kind: "start" } as const;
    const endRef = { kind: "end" } as const;
    try {
      const keys = store.registryKeys();
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);

      const sec = store.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: calloutDef,
          initialFields: [],
          references: [],
        }),
      );
      const secId = sec.created.find((c) => c.kind === "component")!.idHex;
      store.transactHostCommand(
        true,
        encodeHostStep(attachToScopeRootStep(secId, startRef, endRef)),
      );

      const para = store.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: paraDef,
          initialFields: [],
          references: [],
        }),
      );
      const paraId = para.created.find((c) => c.kind === "component")!.idHex;
      const paraTextId = para.created.find((c) => c.kind === "text")!.idHex;
      store.transactHostCommand(
        true,
        encodeHostStep({
          kind: "attachComponent",
          componentIdHex: paraId,
          target: { kind: "slot", parentIdHex: secId, slot: "content" },
          before: startRef,
          after: endRef,
        }),
      );
      store.insertText(paraTextId, 0, "Before mark");
      store.closeUndoGroup();

      const mark = store.undoMark();
      assert.equal(store.undoDepth() > 0, true);
      store.insertText(paraTextId, "Before mark".length, " + after");
      store.closeUndoGroup();
      assert.equal(store.visibleText(paraTextId), "Before mark + after");

      const unwound = store.undoToMark(mark);
      assert.equal(unwound.changeIdsHex.length, 1);
      assert.equal(store.visibleText(paraTextId), "Before mark");

      const subHash = store.readSubtreeWithHash(secId, { includeTexts: true });
      assert.equal(subHash.view.components.length, 2);
      assert.equal(
        subHash.view.texts.find((t) => t.textIdHex === paraTextId)?.visible,
        "Before mark",
      );
      store.transactConditionalHostCommand(
        true,
        [preconditionSubtreeHashEquals(secId, subHash.subtreeHashHex)],
        [
          {
            kind: "insertText",
            textIdHex: paraTextId,
            scalarIndex: "Before mark".length,
            text: "!",
          },
        ],
      );
      assert.equal(store.visibleText(paraTextId), "Before mark!");

      const docView = store.readDocument({ includeTexts: true });
      assert.deepEqual(docView.rootChildrenIdHex, [secId]);
      assert.equal(store.readBatch([{ kind: "text", textIdHex: paraTextId }]).length, 1);
      assert.equal(store.budgetUsage().liveComponents, 2);
      assert.equal(store.readBudgetReport().dimensions.length, 5);

      const seeded = store.seedSuccessor(
        "e1".repeat(16),
        "e2".repeat(16),
        "e3".repeat(16),
      );
      try {
        assert.ok(seeded.successorIdMap.components.get(secId));
        assert.ok(seeded.successorIdMap.components.get(paraId));
        assert.ok(seeded.successorIdMap.texts.get(paraTextId));
      } finally {
        seeded.store.free();
      }

      store.tombstoneSubtree(secId);
      assert.equal(store.budgetUsage().tombstonedComponents, 2);

      const exactRep = store.exactBudgetReport();
      const checkedExactRep = store.checkedBudgetReport({ exact: true });
      assert.equal(exactRep.exact, true);
      assert.equal(checkedExactRep.exact, true);

      const pChunked = store.createParagraph(0);
      const pChunkedId = pChunked.created.find((c) => c.kind === "component")!.idHex;
      const chunkedTomb = store.tombstoneSubtreeChunked(pChunkedId, true);
      assert.equal(chunkedTomb.outboundChanges.length, 1);
      assert.equal(store.budgetUsage().tombstonedComponents, 3);
    } finally {
      store.free();
    }
  });

  test("Item 10 G6 upgrade: ArcaEmbeddedBlockDataSource.createUndoCheckpoint works mid-session and surfaces UndoMarkStale", async () => {
    const store = ArcaReactStore.create(runtimeIds(0xd4, 0xd5, 0xd6));
    const ds = createArcaEmbeddedBlockDataSource(store);
    try {
      // Pre-checkpoint edit so canUndo() === true (mid-session!).
      const p1 = await ds.createBlock({ kind: "paragraph", text: "Pre-checkpoint" });
      await ds.closeUndoGroup();
      assert.equal(ds.canUndo(), true);

      // Mid-session checkpoint MUST succeed now (Item 10 G6)!
      const checkpoint = ds.createUndoCheckpoint();

      const p2 = await ds.createBlock({ kind: "paragraph", text: "Post-1" });
      await ds.closeUndoGroup();
      await ds.replaceTextUtf16Range(p2.textId!, 0, 6, "Post-edited");
      await ds.closeUndoGroup();
      assert.deepEqual(ds.getRootChildren(), [p1.blockId, p2.blockId]);

      const steps = await ds.undoToCheckpoint(checkpoint);
      assert.equal(steps >= 2, true);
      // Pre-checkpoint paragraph MUST survive while post-checkpoint block is undone!
      assert.deepEqual(ds.getRootChildren(), [p1.blockId]);
      assert.equal(ds.getText(p1.textId!)?.visibleText, "Pre-checkpoint");

      // Undo past checkpoint and branch -> UndoMarkStale surfaces cleanly!
      await ds.undo();
      await ds.createBlock({ kind: "paragraph", text: "Branched" });
      await assert.rejects(
        () => ds.undoToCheckpoint(checkpoint),
        (err: unknown) =>
          err instanceof ArcaUndoCheckpointInvalidError &&
          err.reason === "stale" &&
          err.arcaCode === "UndoMarkStale",
      );
    } finally {
      ds.dispose();
      store.free();
    }
  });

  test("Item 10 G6 upgrade + Wave 3 ArcaThinReactStore over live arca9-relay: mid-session checkpoint, UndoMarkStale, bulk reads, budget, and sealed SuccessorIdMap", async () => {
    const docId = "d7".repeat(16);
    const scopeId = "d8".repeat(16);
    const relay = await startLiveRelayServer(docId, scopeId, [
      "--seal-policy",
      "anytime",
    ]);
    const thinStore = ArcaThinReactStore.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
    });
    const ds = createArcaThinBlockDataSource(thinStore);
    try {
      await thinStore.connect(relay.url);
      await ds.hydrate();

      // Pre-checkpoint edit so thin session has canUndo === true (mid-session!).
      const p1 = await ds.createBlock({ kind: "paragraph", text: "Thin pre-checkpoint" });
      await ds.closeUndoGroup();
      assert.equal(ds.canUndo(), true);

      // Mid-session checkpoint on ArcaThinBlockDataSource!
      const checkpoint = ds.createUndoCheckpoint();

      const p2 = await ds.createBlock({ kind: "paragraph", text: "Thin post-1" });
      await ds.closeUndoGroup();
      assert.deepEqual(ds.getRootChildren(), [p1.blockId, p2.blockId]);

      const undoneCount = await ds.undoToCheckpoint(checkpoint);
      assert.equal(undoneCount >= 1, true);
      assert.deepEqual(ds.getRootChildren(), [p1.blockId]);
      assert.equal(ds.getText(p1.textId!)?.visibleText, "Thin pre-checkpoint");

      // Undo past checkpoint and branch -> UndoMarkStale surfaces cleanly on thin source!
      await ds.undo();
      const pBranch = await ds.createBlock({ kind: "paragraph", text: "Thin branched" });
      await assert.rejects(
        () => ds.undoToCheckpoint(checkpoint),
        (err: unknown) =>
          err instanceof ArcaUndoCheckpointInvalidError &&
          err.reason === "stale" &&
          err.arcaCode === "UndoMarkStale",
      );

      // Wave 3 store helpers on ArcaThinReactStore: readSubtree, readDocument, readBudgetReport, readSuccessorIdMap.
      const sub = await thinStore.readSubtree(pBranch.blockId, { includeTexts: true });
      assert.equal(
        sub.texts.find((t) => t.textIdHex === pBranch.textId!)?.visible,
        "Thin branched",
      );
      const docView = await thinStore.readDocument({ includeTexts: true });
      assert.deepEqual(docView.rootChildrenIdHex, [pBranch.blockId]);
      const budget = await thinStore.readBudgetReport();
      assert.equal(budget.dimensions.length, 5);

      await thinStore.sealDocument("d9".repeat(16), "da".repeat(16));
      const succMap = await thinStore.readSuccessorIdMap();
      assert.ok(succMap.successorIdMap.components.get(pBranch.blockId));
      assert.ok(succMap.successorIdMap.texts.get(pBranch.textId!));
    } finally {
      ds.dispose();
      thinStore.dispose();
      await relay.close();
    }
  });
});
