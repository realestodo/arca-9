import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHmac } from "node:crypto";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { describe, type TestContext } from "node:test";
import { pathToFileURL } from "node:url";
import { MessageChannel } from "node:worker_threads";

import { type CborValue } from "./cbor_codec";
import {
  ArcaMultiFeedClient,
  ArcaArtifactKind,
  ArcaBrowserWorkerClient,
  ArcaDeviceActorLeaseManager,
  ArcaDocumentSession,
  ArcaPresenceController,
  type ArcaPresenceBody,
  decodeAnchorAtView,
  decodePresenceBody,
  decodeResolveAnchorView,
  encodePresenceBody,
  ArcaRelaySyncSession,
  ArcaRuntime,
  ArcaTextBridge,
  ArcaWebRuntimeHost,
  ArcaWireFrameType,
  ArcaWorkerRuntimeClient,
  ARCANINE_ROOM_TICKET_PERMISSIONS,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  ATOMIC_GROUP_EXTENSION_KIND,
  BUDGET_REPORT_VIEW_VERSION,
  CANONICAL_STATE_EPOCH,
  CBOR_MAX_INPUT_BYTES,
  CBOR_MAX_NESTING_DEPTH,
  CBOR_MAX_TOTAL_VALUES,
  CHANGE_BODY_VERSION,
  Cbor,
  DEFAULT_MAX_FRAME_BYTES,
  EXPECTED_ABI_LAYOUT,
  HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG,
  IMECompositionState,
  MAX_HOST_PRECONDITIONS,
  MAX_READ_BATCH_QUERIES,
  MAX_SCALAR_INDEX,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  PROJECTION_PATCH_BATCH_VERSION,
  SNAPSHOT_BLOB_VERSION,
  SUCCESSOR_ID_MAP_VERSION,
  WIRE_PROTOCOL_VERSION,
  assertValidScalarIndex,
  attachBrowserWorkerHost,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  computeSubtreeViewHashHex,
  computeTextViewHashHex,
  conditionalTransactionStep,
  createArcaError,
  createBrowserLocalStorageDeviceActorStorage,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createClientHelloFrame,
  createCloseFrame,
  createMemoryDeviceActorLock,
  createMemoryDeviceActorStorage,
  createPingFrame,
  createPresenceUpdateFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createVersionSummaryFrame,
  createWebLocksDeviceActorLock,
  createWorkerRequestDispatcher,
  decodeBudgetReportView,
  decodeCborRoot,
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeDocumentView,
  decodeEffectiveRegistryView,
  decodeHostPrecondition,
  decodePlacementDiagnosticsView,
  decodeProjectionPatchBatch,
  decodeReadBatchView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeScopePolicyV1,
  decodeScopePolicyView,
  decodeSubtreeView,
  decodeSuccessorIdMap,
  decodeTextView,
  decodeWireFrame,
  defaultWebSocketFactory,
  encodeCborValue,
  encodeChangeBatchCbor,
  encodeHostConditionalTransaction,
  encodeHostPrecondition,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  encodeReadQuery,
  encodeScopePolicyV1,
  encodeSuccessorIdMap,
  encodeWireFrame,
  extractAtomicGroupExtension,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  preconditionComponentLifecycle,
  preconditionFieldValueEquals,
  preconditionFrontierEquals,
  preconditionSlotChildrenEquals,
  preconditionStateHashEquals,
  preconditionSubtreeHashEquals,
  preconditionTextEquals,
  preconditionTextHashEquals,
  randomNonZeroId16Hex,
  readSubtreeStep,
  sha256Hex,
  isArcaError,
  isArcaRoomTicketPermission,
  isTransientNackCode,
  normalizeArcaError,
  commandBaseIdentities,
  runConnectorConformanceSuite,
  appendCommentStep,
  attachToScopeRootStep,
  blockNeighbors,
  createChartViewStep,
  createDatasetStep,
  createHeadingStep,
  createParagraphStep,
  createRootTextStep,
  createTableViewStep,
  datasetCellKey,
  decodeCreatedIdentities,
  decodeHostCommand,
  decodeRegistryKeys,
  encodeHostStep,
  encodeHostTransaction,
  insertInlineStep,
  resolveDefinition,
  scopeIdHexOfSnapshot,
  setCommentStatusStep,
  setDatasetCellStep,
  setScopePolicyStep,
  validateArcaRoomTicketPermissions,
  validateServerHello,
  verifyBindingLayout,
  ArcaThinClient,
  bytesToLowerHex,
  createClientOpenFrame,
  createCommandCloseUndoGroupFrame,
  createCommandExecuteFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  decodePatchListV1,
  exportThinClientToPlateDocument,
  flattenClassicPlateLists,
  importPlateDocumentToThinClient,
  manifestJsonToCborValue,
  nestClassicPlateLists,
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  createCommandExecuteReapplyPlanFrame,
  createLineageRequestFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createScopeLineageFrame,
  createSealRequestFrame,
  dateValue,
  decodeDocumentSeal,
  decodePredecessorLink,
  decodeSuccessorReapplyPlan,
  encodeDocumentSeal,
  encodePredecessorLink,
  encodeSuccessorReapplyPlan,
  footnoteReferenceValue,
  inlineEquationValue,
  mentionValue,
  parseDocumentSealedDiagnostic,
  type AnchorAssociation,
  type ArcaDocumentSeal,
  type ArcaPatchStreamEvent,
  type ArcaPredecessorLink,
  type ArcaReapplyStep,
  type ArcaRetryScheduler,
  type ArcaRoomTicketProvider,
  type ArcaScopeLineage,
  type ArcaSuccessorReapplyPlan,
  type ArcaThinPatchEvent,
  type ArcaWireFrame,
  type BinaryV1GoldensVectorFile,
  type CommitResult,
  type ConformanceVectorBundle,
  type ConnectorRuntimeFactory,
  type ConnectorVectorDigest,
  type CustomPlateBlockAdapter,
  type HostStepCommand,
  type Patch,
  type PlateElement,
  type ReadQuery,
  type ReplicationV1VectorFile,
  type RuntimeCommandSpec,
  type RuntimeIds,
  type ScopePolicyV1Input,
  type WebSocketLike,
  type TextV1VectorFile,
  type WasmWebModuleBindings,
} from "./index";
import {
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX as clientTicketPrefix,
  ARCANINE_WS_SUBPROTOCOL as clientWsSubprotocol,
  buildArcaWebSocketProtocols as clientBuildProtocols,
  exportThinClientToPlateDocument as clientExportPlate,
  flattenClassicPlateLists as clientFlattenLists,
  importPlateDocumentToThinClient as clientImportPlate,
  manifestJsonToCborValue as clientManifestJsonToCborValue,
  nestClassicPlateLists as clientNestLists,
  type ArcaRetryScheduler as ClientRetryScheduler,
  type ArcaThinRefreshOptions as ClientThinRefreshOptions,
} from "./thin_client";
import {
  classifyArcaReconnectNack,
  computeArcaReconnectDelayMs,
  normalizeArcaReconnectPolicy,
} from "./relay_reconnect";
import type {
  CustomPlateBlockImportPlan,
  PlateDescendant,
  PlateExportOptions,
  PlateImportOptions,
  PlateImportResult,
  PlateJsonPrimitive,
  PlateJsonValue,
  PlateListExportFormat,
  PlateTextLeaf,
} from "./plate_bridge";
import * as CollabModule from "./index";

const importEsm = new Function(
  "moduleUrl",
  "return import(moduleUrl);",
) as (moduleUrl: string) => Promise<WasmWebModuleBindings>;

const WEB_WASM_JS_PATH = join(__dirname, "../dist/esm/collab_wasm.mjs");
const WEB_WASM_BIN_PATH = join(
  __dirname,
  "../dist/collab_wasm_bg.wasm",
);

test("inserts visible text and restores from a snapshot", () => {
  const runtime = ArcaRuntime.create({
    documentIdHex: idHex(1),
    scopeIdHex: idHex(2),
    actorIdHex: idHex(3),
  });

  try {
    // A text exists only after a host command created it (ADR-0022 decision 2.3).
    const { textIdHex } = createRootText(runtime);
    const commit = runtime.insertText(textIdHex, 0, "hello typescript");

    assert.equal(commit.changeIdHex.length, 64);
    assert.equal(commit.stateHashHex.length, 64);
    assert.ok(commit.outboundChange.byteLength > 0);
    assert.equal(commit.patchFormatVersion, 1);
    assert.ok(commit.patchesBytes.byteLength > 0);
    assert.equal(commit.patches.length, 1);
    assert.deepEqual(commit.patches[0], {
      kind: "TextInserted",
      kindTag: 0,
      textIdHex,
      range: { start: 0, len: 16 },
      text: "hello typescript",
    });
    assert.equal(runtime.visibleText(textIdHex), "hello typescript");

    const snapshot = runtime.snapshot();
    assert.equal(snapshot.snapshotFormatVersion, 4);
    assert.equal(snapshot.canonicalStateEpoch, 4);
    assert.equal(snapshot.kernelStateHashHex, runtime.stateHashHex());
    assert.equal(snapshot.snapshotBlobHashHex.length, 64);
    assert.ok(snapshot.canonicalStateBytes.byteLength > 0);
    const restored = ArcaRuntime.fromSnapshot(
      snapshot.snapshotBlobBytes,
      idHex(5),
    );
    try {
      assert.equal(restored.visibleText(textIdHex), "hello typescript");
      assert.equal(restored.stateHashHex(), runtime.stateHashHex());
    } finally {
      restored.free();
    }
  } finally {
    runtime.free();
  }
});

test("applies outbound canonical changes to another runtime", () => {
  const source = ArcaRuntime.create(runtimeIds(10, 11, 13));
  const target = ArcaRuntime.create(runtimeIds(10, 11, 14));

  try {
    // The target learns the root text by applying the change that created it.
    const { textIdHex, commit: creation } = createRootText(source);
    assert.equal(target.applyChange(creation.outboundChange).acceptedChanges, 1);
    const commit = source.insertText(textIdHex, 0, "replicated");
    const apply = target.applyChange(commit.outboundChange);

    assert.equal(apply.acceptedChanges, 1);
    assert.equal(apply.pendingChanges, 0);
    assert.equal(apply.patchFormatVersion, 1);
    assert.deepEqual(
      Array.from(apply.patchesBytes),
      Array.from(commit.patchesBytes),
    );
    assert.deepEqual(apply.patches, commit.patches);
    assert.equal(target.visibleText(textIdHex), "replicated");
    assert.equal(apply.stateHashHex, source.stateHashHex());
    assert.equal(target.stateHashHex(), source.stateHashHex());
  } finally {
    source.free();
    target.free();
  }
});

test("invalid fixed-width IDs surface as connector errors", () => {
  try {
    ArcaRuntime.create({
      documentIdHex: "not-hex",
      scopeIdHex: idHex(2),
      actorIdHex: idHex(3),
    });
    assert.fail("invalid fixed-width IDs must fail");
  } catch (error) {
    assert.ok(isArcaError(error));
    assert.equal(error.code, "InvalidHexLength");
    assert.match(error.message, /invalid hex length/);
    const cloned = structuredClone(error);
    assert.ok(isArcaError(cloned));
    assert.equal(cloned.code, "InvalidHexLength");
    assert.equal(cloned.message, error.message);
  }
});

test("snapshot restore rejects an unknown snapshot-blob version with a typed, cloneable error", () => {
  const bytes = loadContractRejectionBytes("snapshot-unknown-version");
  try {
    ArcaRuntime.fromSnapshot(bytes, idHex(5));
    assert.fail("an unknown snapshot-blob version must be rejected");
  } catch (error) {
    assert.ok(isArcaError(error));
    assert.equal(error.code, "UnsupportedArtifactVersion");
    assert.match(error.message, /unsupported snapshot-blob version/);
    const cloned = structuredClone(error);
    assert.ok(isArcaError(cloned));
    assert.equal(cloned.code, "UnsupportedArtifactVersion");
    assert.equal(cloned.message, error.message);
  }
});

test("ArcaRuntime enforces idempotent free, RuntimeDisposed guards, non-transferable handles, and detached output buffers", () => {
  const runtime = ArcaRuntime.create(runtimeIds(31, 32, 33));

  assert.equal(runtime.isDisposed(), false);
  assert.throws(() => structuredClone(runtime), /DataCloneError/);

  const { textIdHex } = createRootText(runtime);
  const commit = runtime.insertText(textIdHex, 0, "detached bytes");
  const snapshot = runtime.snapshot();
  const expectedOutbound = Array.from(commit.outboundChange);
  const expectedPatchesBytes = Array.from(commit.patchesBytes);
  const expectedSnapshotBlob = Array.from(snapshot.snapshotBlobBytes);
  const expectedCanonicalState = Array.from(snapshot.canonicalStateBytes);

  runtime.free();
  assert.equal(runtime.isDisposed(), true);
  // Second free() must be an idempotent no-op.
  runtime.free();
  assert.equal(runtime.isDisposed(), true);

  // Returned Uint8Array buffers are detached copies and remain valid after runtime.free().
  assert.deepEqual(Array.from(commit.outboundChange), expectedOutbound);
  assert.deepEqual(Array.from(commit.patchesBytes), expectedPatchesBytes);
  assert.deepEqual(Array.from(snapshot.snapshotBlobBytes), expectedSnapshotBlob);
  assert.deepEqual(
    Array.from(snapshot.canonicalStateBytes),
    expectedCanonicalState,
  );

  // Transferring outboundChange.buffer via structuredClone succeeds because it does not alias WASM memory.
  const transferred = structuredClone(commit.outboundChange, {
    transfer: [commit.outboundChange.buffer as ArrayBuffer],
  });
  assert.equal(commit.outboundChange.byteLength, 0);
  assert.deepEqual(Array.from(transferred), expectedOutbound);

  for (const operation of [
    () => runtime.insertText(textIdHex, 0, "after free"),
    () => runtime.deleteText(textIdHex, 0, 1),
    () => runtime.setMark(textIdHex, 0, 1, "core.bold", true, "Fixed"),
    () => runtime.clearMark(textIdHex, 0, 1, "core.bold", "Fixed"),
    () => runtime.beginTransaction(true),
    () => runtime.undoChange(commit.changeIdHex),
    () => runtime.anchorAt(textIdHex, 0, "AfterConcurrent"),
    () => runtime.resolveAnchor(new Uint8Array([1])),
    () => runtime.textBlockOrder(),
    () => runtime.applyChange(transferred),
    () => runtime.snapshot(),
    () => runtime.stateHashHex(),
    () => runtime.visibleText(textIdHex),
  ]) {
    try {
      operation();
      assert.fail("disposed runtime method must throw RuntimeDisposed");
    } catch (error) {
      assert.ok(isArcaError(error));
      assert.equal(error.code, "RuntimeDisposed");
      assert.match(error.message, /already been freed/);
    }
  }

  let freedErrorHandle = false;
  const normalized = normalizeArcaError({
    get code() {
      return "SyntheticWasmError";
    },
    get message() {
      return "synthetic message from wasm handle";
    },
    free() {
      freedErrorHandle = true;
    },
  });
  assert.equal(freedErrorHandle, true);
  assert.ok(isArcaError(normalized));
  assert.equal(normalized.code, "SyntheticWasmError");
  assert.equal(normalized.message, "synthetic message from wasm handle");
});

test("generated --target web ES module contains no Node built-ins and fails closed before initialization", async () => {
  const webJsSource = readFileSync(WEB_WASM_JS_PATH, "utf8");
  assert.doesNotMatch(webJsSource, /\brequire\s*\(/);
  assert.doesNotMatch(webJsSource, /\breadFileSync\b/);
  assert.doesNotMatch(webJsSource, /\bnode:fs\b/);

  const uninitializedModule = await importFreshWebModule("uninitialized-check");
  const host = new ArcaWebRuntimeHost(uninitializedModule);
  assert.equal(host.isInitialized(), false);

  try {
    host.create(runtimeIds(41, 42, 43));
    assert.fail("uninitialized web host must fail closed");
  } catch (error) {
    assert.ok(isArcaError(error));
    assert.equal(error.code, "WasmNotInitialized");
    assert.match(error.message, /not been initialized/);
  }

  try {
    host.fromSnapshot(new Uint8Array([1, 2, 3]), idHex(44));
    assert.fail("uninitialized web host fromSnapshot must fail closed");
  } catch (error) {
    assert.ok(isArcaError(error));
    assert.equal(error.code, "WasmNotInitialized");
  }
});

test("browser ESM initSync and HTTP streaming Response init converge byte-for-byte with Node CJS runtime", async () => {
  const wasmBytes = new Uint8Array(readFileSync(WEB_WASM_BIN_PATH));

  const syncWebModule = await importFreshWebModule("sync-init");
  const syncHost = new ArcaWebRuntimeHost(syncWebModule);
  syncHost.initSync(wasmBytes);
  assert.equal(syncHost.isInitialized(), true);

  const server = await startWasmHttpServer(wasmBytes);
  try {
    const streamingWebModule = await importFreshWebModule("http-streaming-init");
    const streamingHost = new ArcaWebRuntimeHost(streamingWebModule);
    await streamingHost.init(new URL("/collab_wasm_bg.wasm", server.baseUrl));
    assert.equal(streamingHost.isInitialized(), true);

    const ids = runtimeIds(51, 52, 53);
    const nodeRuntime = ArcaRuntime.create(ids);
    const webSyncRuntime = syncHost.create(ids);
    const webStreamRuntime = streamingHost.create(ids);

    try {
      // The three runtimes share one actor, so the creation of the root text is the same change
      // and derives the same identity on every target.
      const nodeRoot = createRootText(nodeRuntime);
      const syncRoot = createRootText(webSyncRuntime);
      const streamRoot = createRootText(webStreamRuntime);
      const textIdHex = nodeRoot.textIdHex;
      assert.equal(syncRoot.textIdHex, textIdHex);
      assert.equal(streamRoot.textIdHex, textIdHex);
      assert.equal(syncRoot.commit.changeIdHex, nodeRoot.commit.changeIdHex);
      assert.equal(streamRoot.commit.changeIdHex, nodeRoot.commit.changeIdHex);
      const nodeCommit = nodeRuntime.insertText(
        textIdHex,
        0,
        "browser-node-parity",
      );
      const syncCommit = webSyncRuntime.insertText(
        textIdHex,
        0,
        "browser-node-parity",
      );
      const streamCommit = webStreamRuntime.insertText(
        textIdHex,
        0,
        "browser-node-parity",
      );

      assert.equal(syncCommit.changeIdHex, nodeCommit.changeIdHex);
      assert.equal(streamCommit.changeIdHex, nodeCommit.changeIdHex);
      assert.equal(syncCommit.stateHashHex, nodeCommit.stateHashHex);
      assert.equal(streamCommit.stateHashHex, nodeCommit.stateHashHex);
      assert.deepEqual(
        Array.from(syncCommit.outboundChange),
        Array.from(nodeCommit.outboundChange),
      );
      assert.deepEqual(
        Array.from(streamCommit.outboundChange),
        Array.from(nodeCommit.outboundChange),
      );

      const nodeSnapshot = nodeRuntime.snapshot();
      const syncSnapshot = webSyncRuntime.snapshot();
      const streamSnapshot = webStreamRuntime.snapshot();

      assert.equal(
        syncSnapshot.snapshotBlobHashHex,
        nodeSnapshot.snapshotBlobHashHex,
      );
      assert.equal(
        streamSnapshot.snapshotBlobHashHex,
        nodeSnapshot.snapshotBlobHashHex,
      );
      assert.equal(
        syncSnapshot.kernelStateHashHex,
        nodeSnapshot.kernelStateHashHex,
      );
      assert.equal(
        streamSnapshot.kernelStateHashHex,
        nodeSnapshot.kernelStateHashHex,
      );
      assert.deepEqual(
        Array.from(syncSnapshot.snapshotBlobBytes),
        Array.from(nodeSnapshot.snapshotBlobBytes),
      );
      assert.deepEqual(
        Array.from(streamSnapshot.canonicalStateBytes),
        Array.from(nodeSnapshot.canonicalStateBytes),
      );

      // Cross-target replication: apply a browser-authored change to a Node runtime.
      const peerIds = runtimeIds(51, 52, 55);
      const browserPeer = streamingHost.create(peerIds);
      try {
        browserPeer.applyChange(nodeRoot.commit.outboundChange);
        browserPeer.applyChange(nodeCommit.outboundChange);
        const peerCommit = browserPeer.insertText(
          textIdHex,
          "browser-node-parity".length,
          " + web",
        );
        const nodeApply = nodeRuntime.applyChange(peerCommit.outboundChange);
        assert.equal(nodeApply.acceptedChanges, 1);
        assert.equal(
          nodeRuntime.visibleText(textIdHex),
          "browser-node-parity + web",
        );
        assert.equal(nodeRuntime.stateHashHex(), browserPeer.stateHashHex());
      } finally {
        browserPeer.free();
      }
    } finally {
      nodeRuntime.free();
      webSyncRuntime.free();
      webStreamRuntime.free();
    }
  } finally {
    await server.close();
  }
});

test("Web Worker harness initializes --target web in isolated Workers and converges across postMessage with zero-copy ArrayBuffer transfer", async () => {
  const wasmBytes = new Uint8Array(readFileSync(WEB_WASM_BIN_PATH));
  const workerA = new ArcaWorkerRuntimeClient();
  const workerB = new ArcaWorkerRuntimeClient();
  const mainRuntime = ArcaRuntime.create(runtimeIds(61, 62, 65));

  try {
    // 1. Verify fail-closed WasmNotInitialized across postMessage before init.
    await assert.rejects(
      workerA.create("uninit", runtimeIds(61, 62, 63)),
      (error: unknown) => {
        assert.ok(isArcaError(error));
        assert.equal(error.code, "WasmNotInitialized");
        return true;
      },
    );

    // 2. Initialize workerA via initSync (transferring a copy of wasmBytes) and
    //    workerB via initAsync with a streaming Response("application/wasm").
    const wasmForWorkerA = new Uint8Array(wasmBytes);
    const wasmForWorkerB = new Uint8Array(wasmBytes);
    await workerA.initSync(wasmForWorkerA, true);
    assert.equal(wasmForWorkerA.byteLength, 0);

    await workerB.initAsync(wasmForWorkerB, {
      useStreamingResponse: true,
      transferBuffer: true,
    });
    assert.equal(wasmForWorkerB.byteLength, 0);

    await workerA.create("replica-a", runtimeIds(61, 62, 63));
    await workerB.create("replica-b", runtimeIds(61, 62, 64));

    // The root text is created by one replica (ADR-0022 decision 2.3, RT1); the other replicas
    // learn it by applying the change that created it.
    const rootCommit = await workerA.executeSingle("replica-a", {
      kind: "createRootText",
    });
    assert.equal(rootCommit.created.length, 1);
    assert.equal(rootCommit.created[0]!.kind, "rootText");
    const textIdHex = rootCommit.created[0]!.idHex;
    const rootChangeBytes = new Uint8Array(rootCommit.outboundChange);
    assert.equal(
      (await workerB.applyChange("replica-b", new Uint8Array(rootChangeBytes), false))
        .acceptedChanges,
      1,
    );
    assert.equal(mainRuntime.applyChange(rootChangeBytes).acceptedChanges, 1);

    // 3. Author concurrent edits in workerA and workerB.
    const commitA = await workerA.insertText(
      "replica-a",
      textIdHex,
      0,
      "alpha",
    );
    const commitB = await workerB.insertText("replica-b", textIdHex, 0, "beta");

    assert.ok(commitA.outboundChange.byteLength > 0);
    assert.ok(commitB.outboundChange.byteLength > 0);

    // Copy for mainRuntime before transferring commitA/commitB buffers across Workers.
    const changeABytesForMain = new Uint8Array(commitA.outboundChange);
    const changeBBytesForMain = new Uint8Array(commitB.outboundChange);

    // Transfer commitA.outboundChange.buffer to workerB and commitB.outboundChange.buffer to workerA.
    const applyBInA = await workerA.applyChange(
      "replica-a",
      commitB.outboundChange,
      true,
    );
    const applyAInB = await workerB.applyChange(
      "replica-b",
      commitA.outboundChange,
      true,
    );
    assert.equal(commitB.outboundChange.byteLength, 0);
    assert.equal(commitA.outboundChange.byteLength, 0);
    assert.equal(applyBInA.acceptedChanges, 1);
    assert.equal(applyAInB.acceptedChanges, 1);

    // Apply in main thread and verify all three replicas converge on identical text and stateHashHex.
    mainRuntime.applyChange(changeABytesForMain);
    mainRuntime.applyChange(changeBBytesForMain);

    const [hashA, hashB, textA, textB] = await Promise.all([
      workerA.stateHashHex("replica-a"),
      workerB.stateHashHex("replica-b"),
      workerA.visibleText("replica-a", textIdHex),
      workerB.visibleText("replica-b", textIdHex),
    ]);

    assert.equal(hashA, hashB);
    assert.equal(hashA, mainRuntime.stateHashHex());
    assert.equal(textA, textB);
    assert.equal(textA, mainRuntime.visibleText(textIdHex));

    // 4. Take a snapshot in workerA (transferred via transferList) and restore in workerB.
    const snapshotA = await workerA.snapshot("replica-a");
    assert.equal(snapshotA.snapshotFormatVersion, 4);
    assert.equal(snapshotA.canonicalStateEpoch, 4);
    assert.equal(snapshotA.kernelStateHashHex, hashA);

    await workerB.fromSnapshot(
      "restored-b",
      snapshotA.snapshotBlobBytes,
      idHex(67),
      true,
    );
    assert.equal(snapshotA.snapshotBlobBytes.byteLength, 0);
    assert.equal(await workerB.visibleText("restored-b", textIdHex), textA);
    assert.equal(await workerB.stateHashHex("restored-b"), hashA);
  } finally {
    mainRuntime.free();
    await Promise.all([workerA.close(), workerB.close()]);
  }
});

test("RM4.5 R4 generic host commands, created identities, and the state-profile accessor agree across Node, Browser ESM, and Web Worker", async () => {
  const wasmBytes = new Uint8Array(readFileSync(WEB_WASM_BIN_PATH));
  const webHost = new ArcaWebRuntimeHost(await importFreshWebModule("r4-host-commands"));
  webHost.initSync(wasmBytes);
  const worker = new ArcaWorkerRuntimeClient();

  // The golden host commands come from the regeneration command, never from this file.
  const goldens = JSON.parse(
    readFileSync(
      join(__dirname, "../../../tests/conformance/vectors/host-command-goldens.json"),
      "utf8",
    ),
  ) as {
    commands: Array<{ id: string; canonical_cbor_hex: string }>;
    transactions: Array<{ id: string; canonical_cbor_hex: string }>;
    registry_keys: Array<{ id: string; entries: number; canonical_cbor_hex: string }>;
  };
  const golden = (id: string): Uint8Array =>
    hexToBytes(goldens.commands.find((entry) => entry.id === id)!.canonical_cbor_hex);
  const createComponent = golden("create-component");

  const ids = runtimeIds(1, 2, 3);
  const node = ArcaRuntime.create(ids);
  const web = webHost.create(ids);
  try {
    await worker.initSync(wasmBytes);
    await worker.create("host-rt", ids);

    // The state-profile accessor returns the executed set, equal on all three, and it equals the
    // set that the client-hello-v4 golden advertises (rule H1). The connector keeps no copy.
    assert.deepEqual(node.stateProfiles(), web.stateProfiles());
    assert.deepEqual(node.stateProfiles(), await worker.stateProfiles("host-rt"));
    const helloGolden = loadBlockKernelGoldens().frames.find(
      (item) => item.id === "client-hello-v4",
    )!;
    const helloFrame = decodeWireFrame(hexToBytes(helloGolden.canonical_cbor_hex));
    assert.ok(helloFrame.payload.kind === "clientHello");
    assert.deepEqual(node.stateProfiles(), helloFrame.payload.stateProfiles);

    // One creating command: the same change, the same hash, and the same created identities.
    const results = [
      node.transactHostCommand(true, createComponent),
      web.transactHostCommand(true, createComponent),
      await worker.transactHostCommand("host-rt", true, createComponent),
    ];
    for (const result of results) {
      assert.equal(result.changeIdHex, results[0]!.changeIdHex);
      assert.equal(result.stateHashHex, results[0]!.stateHashHex);
      assert.equal(bytesToHex(result.outboundChange), bytesToHex(results[0]!.outboundChange));
      assert.equal(bytesToHex(result.createdBytes), bytesToHex(results[0]!.createdBytes));
      assert.deepEqual(result.created.map((identity) => identity.kind), ["component", "text"]);
      assert.deepEqual(result.created.map((identity) => identity.kindTag), [0, 1]);
      assert.deepEqual(result.created, results[0]!.created);
      // The patches are decoded, so a connector sees the component it created.
      assert.ok(result.patches.length >= 1);
    }
    const created = results[0]!.created;
    assert.equal(created[0]!.idHex.length, 32);
    assert.equal(node.stateHashHex(), web.stateHashHex());
    assert.equal(node.stateHashHex(), await worker.stateHashHex("host-rt"));

    // A step inside an open transaction names the created identity of the previous step.
    const insertOnto = (textIdHex: string, text: string): Uint8Array => {
      const encoded = new TextEncoder().encode(text);
      const bytes = new Uint8Array(4 + 16 + 1 + 1 + encoded.length);
      bytes.set([0x82, 0x01, 0x83, 0x50], 0);
      bytes.set(hexToBytes(textIdHex), 4);
      bytes.set([0x00, 0x60 + encoded.length], 20);
      bytes.set(encoded, 22);
      return bytes;
    };
    const textIdHex = created[1]!.idHex;
    const nodeTx = node.beginTransaction(true);
    const webTx = web.beginTransaction(true);
    const workerTx = await worker.beginTransaction("host-rt", true);
    const steps = [
      node.executeHostCommand(nodeTx, insertOnto(textIdHex, "Hi")),
      web.executeHostCommand(webTx, insertOnto(textIdHex, "Hi")),
      await worker.executeHostCommand("host-rt", workerTx, insertOnto(textIdHex, "Hi")),
    ];
    for (const step of steps) {
      assert.equal(bytesToHex(step.patchesBytes), bytesToHex(steps[0]!.patchesBytes));
      assert.equal(bytesToHex(step.createdBytes), "80");
      assert.equal(step.created.length, 0);
    }
    const commits = [
      node.commitTransaction(nodeTx),
      web.commitTransaction(webTx),
      await worker.commitTransaction("host-rt", workerTx),
    ];
    for (const commit of commits) {
      assert.equal(commit.stateHashHex, commits[0]!.stateHashHex);
      assert.equal(bytesToHex(commit.createdBytes), "80");
    }
    assert.equal(node.visibleText(textIdHex), "Hi");
    assert.equal(web.visibleText(textIdHex), "Hi");
    assert.equal(await worker.visibleText("host-rt", textIdHex), "Hi");

    // Errors keep their codes on all three: a malformed command is a Codec failure, an unknown tag
    // is Structural, and a batch is not a step.
    const batch = hexToBytes(goldens.transactions[0]!.canonical_cbor_hex);
    const check = (code: string) => (error: unknown) =>
      isArcaError(error) && error.code === code;
    assert.throws(() => node.transactHostCommand(true, new Uint8Array(0)), check("Codec"));
    assert.throws(() => web.transactHostCommand(true, new Uint8Array(0)), check("Codec"));
    await assert.rejects(worker.transactHostCommand("host-rt", true, new Uint8Array(0)), check("Codec"));
    const unknownTag = Uint8Array.from(createComponent);
    // Tag 15 is the root text creation, tag 16 the inline atom, tags 17 and 18 the comment reply
    // and status, and tag 19 SetScopePolicy, so the step tags end at 19 and the first unknown tag is 20.
    unknownTag[1] = 0x14;
    assert.throws(() => node.transactHostCommand(true, unknownTag), check("Structural"));
    const stepTx = node.beginTransaction(true);
    assert.throws(() => node.executeHostCommand(stepTx, batch), check("Structural"));
    node.abortTransaction(stepTx);
    // The one-shot entry accepts a batch: two inserts at the start of the created text.
    const first = insertOnto(textIdHex, "ab");
    const second = insertOnto(textIdHex, "cd");
    const ownBatch = new Uint8Array(3 + first.length + second.length);
    ownBatch.set([0x82, 0x0e, 0x82], 0);
    ownBatch.set(first, 3);
    ownBatch.set(second, 3 + first.length);
    const batchResult = node.transactHostCommand(true, ownBatch);
    assert.equal(batchResult.created.length, 0);
    assert.equal(node.visibleText(textIdHex), "cdabHi");

    // R5: the registry-keys accessor returns the same canonical list on all three, equal to the
    // golden that the regeneration command produced and the oracle verified, and the connector
    // decodes it (closed decoder) into the keys that it resolves.
    const keysBytes = node.registryKeysBytes();
    assert.equal(bytesToHex(web.registryKeysBytes()), bytesToHex(keysBytes));
    assert.equal(bytesToHex(await worker.registryKeysBytes("host-rt")), bytesToHex(keysBytes));
    assert.equal(bytesToHex(keysBytes), goldens.registry_keys[0]!.canonical_cbor_hex);
    assert.equal(node.registryKeys().length, goldens.registry_keys[0]!.entries);

    // Step 2: the read entry answers the same bytes on node, web, and the worker.
    const rootTextsQuery = encodeReadQuery({ kind: "rootTexts" });
    assert.equal(bytesToHex(rootTextsQuery), "8106");
    const rootTextsView = node.readBytes(rootTextsQuery);
    assert.equal(bytesToHex(web.readBytes(rootTextsQuery)), bytesToHex(rootTextsView));
    assert.equal(
      bytesToHex(await worker.readBytes("host-rt", rootTextsQuery)),
      bytesToHex(rootTextsView),
    );
    assert.deepEqual(node.readRootTexts(), []);

    // R5: one sugar call (createParagraph) builds host commands, steps them, and commits one
    // change; node, web, and worker return identical bytes, hashes, and created identities.
    const sugarIds = runtimeIds(5, 6, 7);
    const sugarNode = ArcaRuntime.create(sugarIds);
    const sugarWeb = webHost.create(sugarIds);
    await worker.create("sugar-rt", sugarIds);
    try {
      const spec: RuntimeCommandSpec = { kind: "createParagraph", blockIndex: 0 };
      const sugar = [
        executeSpecOnRuntime(sugarNode, spec),
        executeSpecOnRuntime(sugarWeb, spec),
        await worker.executeSingle("sugar-rt", spec),
      ];
      for (const commit of sugar) {
        assert.equal(commit.changeIdHex, sugar[0]!.changeIdHex);
        assert.equal(commit.stateHashHex, sugar[0]!.stateHashHex);
        assert.equal(bytesToHex(commit.outboundChange), bytesToHex(sugar[0]!.outboundChange));
        assert.equal(bytesToHex(commit.patchesBytes), bytesToHex(sugar[0]!.patchesBytes));
        assert.equal(bytesToHex(commit.createdBytes), bytesToHex(sugar[0]!.createdBytes));
        assert.deepEqual(commit.created.map((identity) => identity.kind), ["component", "text"]);
        assert.deepEqual(commit.created, sugar[0]!.created);
      }
      assert.deepEqual(sugarNode.textBlockOrder(), [sugar[0]!.created[0]!.idHex]);
      assert.deepEqual(await worker.textBlockOrder("sugar-rt"), sugarNode.textBlockOrder());
    } finally {
      sugarNode.free();
      sugarWeb.free();
    }
  } finally {
    node.free();
    web.free();
    await worker.close();
  }
});

/**
 * A definition value for a registry append: the definition of the golden `append-registry-
 * definitions` command with its `type_id` and `capabilities` replaced, so it is valid and has a
 * hash of its own.
 */
function variantDefinition(
  goldenDefinition: CborValue,
  typeId: string,
  capabilities: readonly string[],
): CborValue {
  assert.ok(goldenDefinition.kind === "map");
  return Cbor.map(
    goldenDefinition.value.map(([key, value]) => {
      if (key.kind === "text" && key.value === "type_id") {
        return [key, Cbor.text(typeId)] as const;
      }
      if (key.kind === "text" && key.value === "capabilities") {
        return [key, Cbor.array(capabilities.map((capability) => Cbor.text(capability)))] as const;
      }
      return [key, value] as const;
    }),
  );
}

test("RM4.5 R5 host-command builders reproduce the goldens, and key resolution never picks a hash from a conflicting key", () => {
  const goldens = JSON.parse(
    readFileSync(
      join(__dirname, "../../../tests/conformance/vectors/host-command-goldens.json"),
      "utf8",
    ),
  ) as {
    commands: Array<{ id: string; tag: number; canonical_cbor_hex: string }>;
    transactions: Array<{ id: string; members: string[]; canonical_cbor_hex: string }>;
    registry_keys: Array<{ id: string; entries: number; canonical_cbor_hex: string }>;
    rejections: Array<{ id: string; rule: string; cbor_hex: string }>;
  };
  const byId = new Map(goldens.commands.map((entry) => [entry.id, entry]));
  const stepOf = (bytes: Uint8Array): HostStepCommand => {
    const decoded = decodeHostCommand(bytes);
    assert.equal(decoded.kind, "step");
    return (decoded as { readonly command: HostStepCommand }).command;
  };

  // S9: the closed decoder reads every golden command and transaction, and the builder re-encodes
  // what it read to the same bytes; every step tag (1 to 13, 15, the root text creation of
  // ADR-0022 decision 2.3, and 16, the inline atom of ADR-0024 decision 1, and 17 and 18, the
  // comment reply and status of ADR-0024 decision 5) and the batch are covered.
  const tags = new Set<number>();
  for (const entry of goldens.commands) {
    assert.equal(
      bytesToHex(encodeHostStep(stepOf(hexToBytes(entry.canonical_cbor_hex)))),
      entry.canonical_cbor_hex,
      entry.id,
    );
    tags.add(entry.tag);
  }
  assert.deepEqual(
    [...tags].sort((a, b) => a - b),
    [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19],
  );
  // The comment reply, status, and scope-policy builders reproduce their goldens.
  assert.equal(
    bytesToHex(encodeHostStep(appendCommentStep("07".repeat(16), "agreed", "reviewer"))),
    byId.get("append-comment")!.canonical_cbor_hex,
  );
  assert.equal(
    bytesToHex(encodeHostStep(setCommentStatusStep("07".repeat(16), "resolved"))),
    byId.get("set-comment-status")!.canonical_cbor_hex,
  );
  assert.equal(
    bytesToHex(
      encodeHostStep(
        setScopePolicyStep({
          scopeRoot: {
            allowedDefinitions: [{ typeId: "com.example.section", schemaVersion: 1 }],
            allowedCapabilities: ["core.flow-block"],
            max: 32,
            leading: {
              max: 2,
              entries: [
                {
                  definition: { typeId: "core.heading", schemaVersion: 1 },
                  fieldEquals: { level: Cbor.int(1) },
                },
                {
                  definition: { typeId: "core.paragraph", schemaVersion: 1 },
                  emptyTexts: ["text"],
                },
              ],
            },
          },
          protectedDefinitions: [
            {
              definition: { typeId: "com.example.section", schemaVersion: 1 },
              // Deliberately unsorted to verify canonical ascending wire-string sort.
              protectedActions: ["tombstone", "create", "restore", "attach", "move", "detach"],
              protectedFields: ["section_key"],
            },
          ],
          textPolicyOverrides: [
            {
              definition: { typeId: "core.heading", schemaVersion: 1 },
              field: "text",
              allowedMarks: ["core.italic", "core.bold"],
              allowedInlines: [],
            },
          ],
        }),
      ),
    ),
    byId.get("set-scope-policy")!.canonical_cbor_hex,
  );
  for (const entry of goldens.transactions) {
    const decoded = decodeHostCommand(hexToBytes(entry.canonical_cbor_hex));
    assert.equal(decoded.kind, "transaction", entry.id);
    const commands = (decoded as { readonly commands: readonly HostStepCommand[] }).commands;
    assert.equal(commands.length, entry.members.length);
    assert.equal(bytesToHex(encodeHostTransaction(commands)), entry.canonical_cbor_hex, entry.id);
    commands.forEach((command, index) =>
      assert.equal(
        bytesToHex(encodeHostStep(command)),
        byId.get(entry.members[index]!)!.canonical_cbor_hex,
      ),
    );
  }
  // The host-command rejections of the goldens are refused by the connector decoder too.
  for (const reject of goldens.rejections.filter((item) => item.rule === "host-command")) {
    assert.throws(() => decodeHostCommand(hexToBytes(reject.cbor_hex)), reject.id);
  }
  assert.throws(() => encodeHostTransaction([]));

  // The sugar builders produce the bytes of the golden commands for the same arguments.
  const runtime = ArcaRuntime.create(runtimeIds(1, 2, 3));
  try {
    const keys = runtime.registryKeys();
    const zero = "00".repeat(16);
    assert.equal(
      bytesToHex(encodeHostStep(createRootTextStep())),
      byId.get("create-root-text")!.canonical_cbor_hex,
    );
    assert.equal(
      bytesToHex(encodeHostStep(createHeadingStep(keys, 2))),
      byId.get("create-component")!.canonical_cbor_hex,
    );
    assert.equal(
      bytesToHex(encodeHostStep(createTableViewStep(keys, zero, "31".repeat(16)))),
      byId.get("create-component-with-reference")!.canonical_cbor_hex,
    );
    assert.equal(
      bytesToHex(
        encodeHostStep(attachToScopeRootStep("34".repeat(16), { kind: "start" }, { kind: "component", componentIdHex: "35".repeat(16) })),
      ),
      byId.get("attach-component")!.canonical_cbor_hex,
    );
    // A paragraph, a dataset, a cell write, and a chart view are CreateComponent and SetField
    // commands of the official definitions, decoded by the reference grammar.
    const paragraph = stepOf(encodeHostStep(createParagraphStep(keys)));
    assert.equal(paragraph.kind, "createComponent");
    assert.equal(
      (paragraph as { definition: { typeId: string } }).definition.typeId,
      "core.paragraph",
    );
    const dataset = createDatasetStep(keys, [
      { fieldId: "name", fieldType: "Text" },
      { fieldId: "score", fieldType: "Int" },
    ]);
    assert.equal(decodeHostCommand(encodeHostStep(dataset)).kind, "step");
    const cell = setDatasetCellStep("31".repeat(16), "row-1", "score", { kind: "int", value: 4 });
    assert.match(
      (cell as { key: string }).key,
      /^[0-9a-f]+$/,
    );
    assert.equal(datasetCellKey("row-1", "score"), (cell as { key: string }).key);
    assert.equal(
      decodeHostCommand(
        encodeHostStep(createChartViewStep(keys, zero, "31".repeat(16), "name", "score")),
      ).kind,
      "step",
    );
    // Placement neighbors: the order gives the blocks at index - 1 and index.
    assert.deepEqual(blockNeighbors([], 0), { before: { kind: "start" }, after: { kind: "end" } });
    assert.deepEqual(blockNeighbors(["aa".repeat(16), "bb".repeat(16)], 1), {
      before: { kind: "component", componentIdHex: "aa".repeat(16) },
      after: { kind: "component", componentIdHex: "bb".repeat(16) },
    });
    assert.throws(
      () => blockNeighbors(["aa".repeat(16)], 2),
      (error: unknown) => isArcaError(error) && error.code === "InvalidRange",
    );

    // S10: every official key resolves to the hash that collab-snapshot gave the golden command;
    // an unknown key is UnsupportedComponentVersion.
    const pinnedHeading = (
      stepOf(hexToBytes(byId.get("create-component")!.canonical_cbor_hex)) as {
        definition: { definitionHashHex: string };
      }
    ).definition.definitionHashHex;
    assert.equal(resolveDefinition(keys, "core.heading", 1).definitionHashHex, pinnedHeading);
    assert.equal(runtime.resolveDefinition("core.heading").definitionHashHex, pinnedHeading);
    for (const typeId of [
      "core.paragraph",
      "core.heading",
      "core.dataset",
      "core.table-view",
      "core.chart-view",
    ]) {
      assert.equal(resolveDefinition(keys, typeId, 1).typeId, typeId);
    }
    assert.throws(
      () => resolveDefinition(keys, "core.heading", 2),
      (error: unknown) => isArcaError(error) && error.code === "UnsupportedComponentVersion",
    );

    // Two definitions that share one key are both kept by the registry (rule R-e); the connector
    // resolves neither and reports DefinitionKeyConflict.
    const appendGolden = stepOf(hexToBytes(byId.get("append-registry-definitions")!.canonical_cbor_hex));
    assert.equal(appendGolden.kind, "appendRegistryDefinitions");
    const goldenDefinition = (appendGolden as { definitions: readonly CborValue[] }).definitions[0]!;
    const before = runtime.registryKeys().length;
    runtime.transactHostCommand(
      true,
      encodeHostStep({
        kind: "appendRegistryDefinitions",
        definitions: [
          variantDefinition(goldenDefinition, "example.shared", ["example.first"]),
          variantDefinition(goldenDefinition, "example.shared", ["example.second"]),
        ],
      }),
    );
    const after = runtime.registryKeys();
    assert.equal(after.length, before + 2);
    assert.equal(after.filter((key) => key.typeId === "example.shared").length, 2);
    const conflict = (error: unknown): boolean => {
      assert.ok(isArcaError(error));
      assert.equal(error.code, "DefinitionKeyConflict");
      const hashes = after
        .filter((key) => key.typeId === "example.shared")
        .map((key) => key.definitionHashHex);
      assert.ok(hashes.every((hash) => error.message.includes(hash)));
      return true;
    };
    assert.throws(() => runtime.resolveDefinition("example.shared", 1), conflict);
    assert.throws(() => resolveDefinition(after, "example.shared", 1), conflict);
    // The official keys still resolve beside the conflict.
    assert.equal(runtime.resolveDefinition("core.heading").definitionHashHex, pinnedHeading);
    // The keys that the runtime returns are sorted by hash and each hash is listed once.
    const hashes = after.map((key) => key.definitionHashHex);
    assert.deepEqual([...hashes].sort(), hashes);
    assert.equal(new Set(hashes).size, hashes.length);
  } finally {
    runtime.free();
  }

  // The registry-keys decoder is closed: an unsorted list, a repeated hash, a short hash, a text
  // version, a missing field, and a trailing byte are refused.
  const entry = (hashByte: number, typeId = "core.paragraph", version: CborValue = Cbor.uint(1)) =>
    Cbor.array([Cbor.bytes(new Uint8Array(32).fill(hashByte)), Cbor.text(typeId), version]);
  const list = (...entries: CborValue[]) => encodeCborValue(Cbor.array(entries));
  assert.equal(decodeRegistryKeys(list(entry(1), entry(2))).length, 2);
  const refuse = (bytes: Uint8Array, why: string) =>
    assert.throws(() => decodeRegistryKeys(bytes), () => true, why);
  refuse(list(entry(2), entry(1)), "an unsorted list");
  refuse(list(entry(1), entry(1)), "a repeated hash");
  refuse(
    list(Cbor.array([Cbor.bytes(new Uint8Array(31)), Cbor.text("core.a"), Cbor.uint(1)])),
    "a 31-byte hash",
  );
  refuse(list(entry(1, "core.paragraph", Cbor.text("1"))), "a text version");
  refuse(list(Cbor.array([Cbor.bytes(new Uint8Array(32)), Cbor.text("core.a")])), "two fields");
  refuse(list(entry(1, "")), "an empty type id");
  refuse(Uint8Array.from([...list(entry(1)), 0]), "a trailing byte");
  refuse(encodeCborValue(Cbor.map([])), "a map in place of the list");
});

test("RM4.5 R5 a runtime restored from a snapshot names its own scope in view references", () => {
  // S10 (scope): a view reference is same_scope, so the connector reads the scope of a restored
  // runtime from its snapshot instead of assuming one.
  const ids = runtimeIds(0x41, 0x42, 0x43);
  const source = ArcaRuntime.create(ids);
  try {
    assert.equal(source.scopeId(), ids.scopeIdHex);
    const dataset = source.createDataset([
      { fieldId: "name", fieldType: "Text" },
      { fieldId: "score", fieldType: "Int" },
    ]);
    const datasetIdHex = dataset.created[0]!.idHex;
    const snapshot = source.snapshot().snapshotBlobBytes;
    assert.equal(scopeIdHexOfSnapshot(snapshot), ids.scopeIdHex);
    const restored = ArcaRuntime.fromSnapshot(snapshot, idHex(0x44));
    try {
      assert.equal(restored.scopeId(), ids.scopeIdHex);
      const table = restored.createTableView(datasetIdHex);
      assert.deepEqual(table.created.map((identity) => identity.kind), ["component"]);
      assert.equal(restored.tableProjection(table.created[0]!.idHex).datasetIdHex, datasetIdHex);
    } finally {
      restored.free();
    }
  } finally {
    source.free();
  }
});

test("Web Worker harness propagates structured ArcaError codes and enforces idempotent free and RuntimeDisposed", async () => {
  const wasmBytes = new Uint8Array(readFileSync(WEB_WASM_BIN_PATH));
  const worker = new ArcaWorkerRuntimeClient();

  try {
    await worker.initSync(wasmBytes);

    await assert.rejects(
      worker.create("bad-id", {
        documentIdHex: "invalid-hex",
        scopeIdHex: idHex(71),
        actorIdHex: idHex(72),
      }),
      (error: unknown) => {
        assert.ok(isArcaError(error));
        assert.equal(error.code, "InvalidHexLength");
        assert.match(error.message, /invalid hex length/);
        return true;
      },
    );

    const unknownVersionBytes = loadContractRejectionBytes(
      "snapshot-unknown-version",
    );
    await assert.rejects(
      worker.fromSnapshot(
        "unknown-version-restore",
        unknownVersionBytes,
        idHex(73),
        true,
      ),
      (error: unknown) => {
        assert.ok(isArcaError(error));
        assert.equal(error.code, "UnsupportedArtifactVersion");
        assert.match(error.message, /unsupported snapshot-blob version/);
        return true;
      },
    );

    await worker.create("disposable", runtimeIds(74, 75, 76));
    assert.equal(await worker.freeRuntime("disposable"), true);
    // Second freeRuntime on the same handle is idempotent.
    assert.equal(await worker.freeRuntime("disposable"), true);

    await assert.rejects(
      worker.stateHashHex("disposable"),
      (error: unknown) => {
        assert.ok(isArcaError(error));
        assert.equal(error.code, "RuntimeDisposed");
        return true;
      },
    );
  } finally {
    await worker.close();
  }
});

test("W1.8 golden vectors (commands, projections, transactions, anchors, undo) pass across Node, Browser ESM, and Web Worker", async () => {
  const goldens = loadBinaryV1Goldens();
  const wasmBytes = new Uint8Array(readFileSync(WEB_WASM_BIN_PATH));

  const webModule = await importFreshWebModule("w1-8-goldens");
  const webHost = new ArcaWebRuntimeHost(webModule);
  webHost.initSync(wasmBytes);

  const worker = new ArcaWorkerRuntimeClient();
  try {
    await worker.initSync(wasmBytes);

    // 1. Command vectors + projections
    const cmdSuite = goldens.command_vectors;
    const baseSnapshotBytes = hexToBytes(cmdSuite.base_snapshot_blob_hex);
    // RM4.5 R2c: the runtime derives the identities of the dataset and of the views of the base
    // document (ADR-0022 decision 2.1), and RM4.6 the identity of its root text (decision 2.3).
    // The connector replays the commands that authored the base, requires the replay to equal the
    // vector's base snapshot, and reads the identities from the created lists of the results.
    const {
      textIdHex: textId,
      datasetIdHex: datasetId,
      tableIdHex: tableId,
      chartIdHex: chartId,
    } = commandBaseIdentities(ArcaRuntime, cmdSuite.base_snapshot_blob_hex);
    assert.equal(textId, cmdSuite.text_id);

    for (const c of cmdSuite.cases) {
      const spec = commandSpecForCase(c.id, {
        textId,
        datasetId,
      });

      const nodeRt = ArcaRuntime.fromSnapshot(baseSnapshotBytes, cmdSuite.actor_id);
      const webRt = webHost.fromSnapshot(baseSnapshotBytes, cmdSuite.actor_id);
      await worker.fromSnapshot("cmd-rt", baseSnapshotBytes, cmdSuite.actor_id);

      try {
        assert.equal(nodeRt.stateHashHex(), cmdSuite.base_kernel_state_hash);
        assert.equal(webRt.stateHashHex(), cmdSuite.base_kernel_state_hash);
        assert.equal(
          await worker.stateHashHex("cmd-rt"),
          cmdSuite.base_kernel_state_hash,
        );

        const nodeCommit = executeSpecOnRuntime(nodeRt, spec);
        const webCommit = executeSpecOnRuntime(webRt, spec);
        const workerCommit = await worker.executeSingle("cmd-rt", spec);

        for (const commit of [nodeCommit, webCommit, workerCommit]) {
          assert.equal(commit.changeIdHex, c.change_id, `changeId for ${c.id}`);
          assert.equal(
            bytesToHex(commit.outboundChange),
            c.outbound_change_cbor_hex,
            `outboundChange for ${c.id}`,
          );
          assert.equal(
            bytesToHex(commit.patchesBytes),
            c.patches_cbor_hex,
            `patchesBytes for ${c.id}`,
          );
          assert.equal(
            commit.stateHashHex,
            c.post_kernel_state_hash,
            `postHash for ${c.id}`,
          );
          assert.ok(commit.patches.length >= 1);
        }

        if (c.id === "insert-text") {
          assert.deepEqual(nodeCommit.patches[0], {
            kind: "TextInserted",
            kindTag: 0,
            textIdHex: textId,
            range: { start: 7, len: 1 },
            text: "✨",
          });
        }
        if (c.id === "create-text-comment") {
          // The runtime derives the thread identity (ADR-0022 decision 2.1); the host passes none,
          // and the identity is read from the CommentChanged patch.
          assert.equal(nodeCommit.patches.length, 1);
          const created = nodeCommit.patches[0]!;
          assert.equal(created.kind, "CommentChanged");
          const derivedCommentId = created.commentIdHex!;
          assert.deepEqual(webCommit.patches[0], created);
          assert.deepEqual(workerCommit.patches[0], created);
          assert.deepEqual(nodeRt.resolveCommentRange(derivedCommentId), {
            startScalar: 6,
            endScalar: 10,
          });
          assert.deepEqual(
            await worker.resolveCommentRange("cmd-rt", derivedCommentId),
            {
              startScalar: 6,
              endScalar: 10,
            },
          );
        }
        if (c.id === "create-text-block") {
          // RM4.5 R2b (J8, R5): the runtime derives the identities of a created text block
          // (ADR-0022 decision 2.1) and the commit result reports them: the component and its
          // owned text, equal on node, web, and worker. The text block order that the placement
          // read agrees: it holds the base paragraph and then the created heading.
          for (const commit of [nodeCommit, webCommit, workerCommit]) {
            assert.deepEqual(commit.created.map((identity) => identity.kind), [
              "component",
              "text",
            ]);
            assert.deepEqual(commit.created, nodeCommit.created);
          }
          const nodeOrder = nodeRt.textBlockOrder();
          assert.equal(nodeOrder.length, 2);
          assert.deepEqual(webRt.textBlockOrder(), nodeOrder);
          assert.deepEqual(await worker.textBlockOrder("cmd-rt"), nodeOrder);
          assert.equal(nodeOrder[1], nodeCommit.created[0]!.idHex);
        }
      } finally {
        nodeRt.free();
        webRt.free();
      }
    }

    // Projections on base populated snapshot
    const projRt = ArcaRuntime.fromSnapshot(baseSnapshotBytes, cmdSuite.actor_id);
    await worker.fromSnapshot("proj-rt", baseSnapshotBytes, cmdSuite.actor_id);
    try {
      const table = projRt.tableProjection(tableId);
      const workerTable = await worker.tableProjection("proj-rt", tableId);
      assert.equal(table.componentIdHex, tableId);
      assert.equal(table.datasetIdHex, datasetId);
      assert.deepEqual(table.fields, [
        { fieldId: "name", fieldType: "Text" },
        { fieldId: "score", fieldType: "Int" },
      ]);
      assert.equal(table.rows.length, 1);
      assert.equal(table.rows[0]!.rowId, "row-1");
      assert.deepEqual(table.rows[0]!.cells, [
        { fieldId: "name", kind: "Text", value: "Ada" },
        { fieldId: "score", kind: "Int", value: 9 },
      ]);
      assert.deepEqual(
        Array.from(workerTable.projectionBytes),
        Array.from(table.projectionBytes),
      );

      const chart = projRt.chartProjection(chartId);
      const workerChart = await worker.chartProjection("proj-rt", chartId);
      assert.equal(chart.componentIdHex, chartId);
      assert.equal(chart.datasetIdHex, datasetId);
      assert.equal(chart.labelFieldId, "name");
      assert.equal(chart.valueFieldId, "score");
      assert.deepEqual(chart.points, [{ rowId: "row-1", label: "Ada", value: 9 }]);
      assert.deepEqual(
        Array.from(workerChart.projectionBytes),
        Array.from(chart.projectionBytes),
      );
    } finally {
      projRt.free();
    }

    // 2. Transaction lifecycle golden
    const txGolden = goldens.transaction_lifecycle[0]!;
    const zeroId = "0".repeat(32);
    const txIds: RuntimeIds = {
      documentIdHex: zeroId,
      scopeIdHex: zeroId,
      actorIdHex: txGolden.actor_id,
    };
    const txNode = ArcaRuntime.create(txIds);
    await worker.create("tx-rt", txIds);
    try {
      assert.equal(txNode.stateHashHex(), txGolden.initial_kernel_state_hash);
      const txHandle = txNode.beginTransaction(true);
      const wTxHandle = await worker.beginTransaction("tx-rt", true);

      // Step 0 creates the root text and reports its identity (ADR-0022 decision 2.3); the later
      // steps write it.
      const s0: RuntimeCommandSpec = { kind: "createRootText" };
      const step0 = txNode.executeCommand(txHandle, s0);
      const wStep0 = await worker.executeCommand("tx-rt", wTxHandle, s0);
      for (const step of [step0, wStep0]) {
        assert.equal(step.patches.length, 0);
        assert.deepEqual(step.created.map((identity) => identity.kind), ["rootText"]);
        assert.equal(step.created[0]!.idHex, txGolden.text_id);
      }
      const textId = txGolden.text_id;

      const s1: RuntimeCommandSpec = {
        kind: "createHeading",
        level: 1,
        blockIndex: 0,
      };
      const step1 = txNode.executeCommand(txHandle, s1);
      const wStep1 = await worker.executeCommand("tx-rt", wTxHandle, s1);
      assert.equal(bytesToHex(step1.patchesBytes), txGolden.step_1_patches_cbor_hex);
      assert.equal(bytesToHex(wStep1.patchesBytes), txGolden.step_1_patches_cbor_hex);

      const s2: RuntimeCommandSpec = {
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "Hi🌍!",
      };
      const step2 = txNode.executeCommand(txHandle, s2);
      await worker.executeCommand("tx-rt", wTxHandle, s2);
      assert.equal(bytesToHex(step2.patchesBytes), txGolden.step_2_patches_cbor_hex);
      assert.deepEqual(step2.patches[0]?.range, { start: 0, len: 5 });

      const s3Bad: RuntimeCommandSpec = {
        kind: "deleteText",
        textIdHex: textId,
        startScalar: 2,
        endScalar: 99,
      };
      assert.throws(
        () => txNode.executeCommand(txHandle, s3Bad),
        (err: unknown) => isArcaError(err) && err.code === txGolden.step_3_expected_error,
      );
      await assert.rejects(
        worker.executeCommand("tx-rt", wTxHandle, s3Bad),
        (err: unknown) => isArcaError(err) && err.code === txGolden.step_3_expected_error,
      );

      const s4: RuntimeCommandSpec = {
        kind: "setMark",
        textIdHex: textId,
        startScalar: 0,
        endScalar: 3,
        key: "core.bold",
        value: true,
        boundaryMode: "Fixed",
      };
      const step4 = txNode.executeCommand(txHandle, s4);
      await worker.executeCommand("tx-rt", wTxHandle, s4);
      assert.equal(bytesToHex(step4.patchesBytes), txGolden.step_4_patches_cbor_hex);
      assert.deepEqual(step4.patches[0]?.range, { start: 0, len: 4 });

      const staleTx = txNode.beginTransaction(true);

      const committed = txNode.commitTransaction(txHandle);
      const wCommitted = await worker.commitTransaction("tx-rt", wTxHandle);
      for (const c of [committed, wCommitted]) {
        assert.equal(c.changeIdHex, txGolden.committed_change_id);
        assert.equal(
          bytesToHex(c.outboundChange),
          txGolden.committed_outbound_change_cbor_hex,
        );
        assert.equal(
          bytesToHex(c.patchesBytes),
          txGolden.committed_patches_cbor_hex,
        );
        assert.equal(c.stateHashHex, txGolden.post_commit_kernel_state_hash);
      }
      assert.equal(txNode.visibleText(textId), txGolden.post_commit_visible_text);

      // Stale and empty transaction checks
      assert.throws(
        () => txNode.executeCommand(staleTx, s2),
        (err: unknown) => isArcaError(err) && err.code === "StaleTransaction",
      );
      assert.throws(
        () => txNode.commitTransaction(staleTx),
        (err: unknown) => isArcaError(err) && err.code === "EmptyOperations",
      );

      // Aborted transaction and failed batch transact do not advance actor sequence
      const abortTx = txNode.beginTransaction(true);
      txNode.executeCommand(abortTx, {
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 4,
        text: " NO",
      });
      txNode.abortTransaction(abortTx);

      assert.throws(
        () =>
          txNode.transact(true, [
            { kind: "insertText", textIdHex: textId, scalarIndex: 4, text: " NO" },
            s3Bad,
          ]),
        (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
      );
      await assert.rejects(
        worker.transact("tx-rt", true, [
          { kind: "insertText", textIdHex: textId, scalarIndex: 4, text: " NO" },
          s3Bad,
        ]),
        (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
      );

      const followup = txNode.insertText(textId, 4, "?");
      const wFollowup = await worker.insertText("tx-rt", textId, 4, "?");
      for (const f of [followup, wFollowup]) {
        assert.equal(f.changeIdHex, txGolden.followup_change_id);
        assert.equal(
          bytesToHex(f.outboundChange),
          txGolden.followup_outbound_change_cbor_hex,
        );
        assert.equal(
          bytesToHex(f.patchesBytes),
          txGolden.followup_patches_cbor_hex,
        );
        assert.equal(f.stateHashHex, txGolden.post_followup_kernel_state_hash);
      }
      assert.equal(
        txNode.visibleText(textId),
        txGolden.post_followup_visible_text,
      );
    } finally {
      txNode.free();
    }

    // 3. Anchor vector golden
    const anchorGolden = goldens.anchor_vectors[0]!;
    const rtA = ArcaRuntime.create({
      documentIdHex: zeroId,
      scopeIdHex: zeroId,
      actorIdHex: anchorGolden.actor_1_id,
    });
    await worker.create("anchor-rt", {
      documentIdHex: zeroId,
      scopeIdHex: zeroId,
      actorIdHex: anchorGolden.actor_1_id,
    });
    try {
      // The base change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
      const baseSpecs: RuntimeCommandSpec[] = [
        { kind: "createRootText" },
        { kind: "insertText", textIdHex: anchorGolden.text_id, scalarIndex: 0, text: "ab👋cd" },
      ];
      const baseCommit = rtA.transact(true, baseSpecs);
      await worker.transact("anchor-rt", true, baseSpecs);
      assert.equal(baseCommit.created[0]!.idHex, anchorGolden.text_id);
      assert.equal(baseCommit.changeIdHex, anchorGolden.base_change_id);

      const specs: ReadonlyArray<readonly [number, AnchorAssociation, string]> = [
        [0, "AfterConcurrent", anchorGolden.start_anchor_cbor_hex],
        [3, "BeforeConcurrent", anchorGolden.gap_before_anchor_cbor_hex],
        [3, "AfterConcurrent", anchorGolden.gap_after_anchor_cbor_hex],
        [5, "BeforeConcurrent", anchorGolden.end_anchor_cbor_hex],
      ];
      const blobs: Uint8Array[] = [];
      for (let i = 0; i < specs.length; i += 1) {
        const [idx, assoc, expectedHex] = specs[i]!;
        const blob = rtA.anchorAt(anchorGolden.text_id, idx, assoc);
        const wBlob = await worker.anchorAt(
          "anchor-rt",
          anchorGolden.text_id,
          idx,
          assoc,
        );
        assert.equal(bytesToHex(blob), expectedHex);
        assert.equal(bytesToHex(wBlob), expectedHex);
        assert.equal(rtA.resolveAnchor(blob), anchorGolden.initial_resolved[i]);
        assert.equal(
          await worker.resolveAnchor("anchor-rt", wBlob),
          anchorGolden.initial_resolved[i],
        );
        blobs.push(blob);
      }

      const insApply = rtA.applyChange(
        hexToBytes(anchorGolden.concurrent_insert_change_cbor_hex),
      );
      await worker.applyChange(
        "anchor-rt",
        hexToBytes(anchorGolden.concurrent_insert_change_cbor_hex),
      );
      assert.equal(
        bytesToHex(insApply.patchesBytes),
        anchorGolden.concurrent_insert_apply_patches_cbor_hex,
      );
      for (let i = 0; i < blobs.length; i += 1) {
        assert.equal(
          rtA.resolveAnchor(blobs[i]!),
          anchorGolden.post_insert_resolved[i],
        );
        assert.equal(
          await worker.resolveAnchor("anchor-rt", blobs[i]!),
          anchorGolden.post_insert_resolved[i],
        );
      }

      const delApply = rtA.applyChange(
        hexToBytes(anchorGolden.concurrent_delete_change_cbor_hex),
      );
      await worker.applyChange(
        "anchor-rt",
        hexToBytes(anchorGolden.concurrent_delete_change_cbor_hex),
      );
      assert.equal(
        bytesToHex(delApply.patchesBytes),
        anchorGolden.concurrent_delete_apply_patches_cbor_hex,
      );
      for (let i = 0; i < blobs.length; i += 1) {
        assert.equal(
          rtA.resolveAnchor(blobs[i]!),
          anchorGolden.post_delete_resolved[i],
        );
      }

      assert.throws(
        () => rtA.resolveAnchor(new Uint8Array([0xff])),
        (err: unknown) => isArcaError(err) && err.code === "InvalidAnchor",
      );
    } finally {
      rtA.free();
    }

    // 4. Undo vector golden
    const undoGolden = goldens.undo_vectors[0]!;
    const undoRt = ArcaRuntime.create({
      documentIdHex: zeroId,
      scopeIdHex: zeroId,
      actorIdHex: undoGolden.actor_id,
    });
    await worker.create("undo-rt", {
      documentIdHex: zeroId,
      scopeIdHex: zeroId,
      actorIdHex: undoGolden.actor_id,
    });
    try {
      // The first change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
      const setupSpecs: RuntimeCommandSpec[] = [
        { kind: "createRootText" },
        { kind: "insertText", textIdHex: undoGolden.text_id, scalarIndex: 0, text: "Hello " },
      ];
      const u1 = undoRt.transact(true, setupSpecs);
      assert.equal(u1.created[0]!.idHex, undoGolden.text_id);
      const u2 = undoRt.insertText(undoGolden.text_id, 6, "brave ");
      const u3 = undoRt.insertText(undoGolden.text_id, 12, "world");
      await worker.transact("undo-rt", true, setupSpecs);
      await worker.insertText("undo-rt", undoGolden.text_id, 6, "brave ");
      await worker.insertText("undo-rt", undoGolden.text_id, 12, "world");

      assert.equal(u1.changeIdHex, undoGolden.setup_insert.change_id);
      assert.equal(u2.changeIdHex, undoGolden.target_insert.change_id);
      assert.equal(u3.changeIdHex, undoGolden.later_insert.change_id);

      const undone = undoRt.undoChange(u2.changeIdHex);
      const wUndone = await worker.undoChange("undo-rt", u2.changeIdHex);
      for (const res of [undone, wUndone]) {
        assert.equal(res.changeIdHex, undoGolden.undo.change_id);
        assert.equal(
          bytesToHex(res.outboundChange),
          undoGolden.undo.outbound_change_cbor_hex,
        );
        assert.equal(
          bytesToHex(res.patchesBytes),
          undoGolden.undo.patches_cbor_hex,
        );
        assert.equal(res.stateHashHex, undoGolden.undo.post_kernel_state_hash);
      }
      assert.equal(
        undoRt.visibleText(undoGolden.text_id),
        undoGolden.undo.post_visible_text,
      );

      const del = undoRt.deleteText(undoGolden.text_id, 5, 11);
      await worker.executeSingle("undo-rt", {
        kind: "deleteText",
        textIdHex: undoGolden.text_id,
        startScalar: 5,
        endScalar: 11,
      });
      assert.equal(
        del.changeIdHex,
        undoGolden.unsupported_delete_target.change_id,
      );

      assert.throws(
        () => undoRt.undoChange(del.changeIdHex),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === undoGolden.unsupported_delete_target.expected_error,
      );
      await assert.rejects(
        worker.undoChange("undo-rt", del.changeIdHex),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === undoGolden.unsupported_delete_target.expected_error,
      );
    } finally {
      undoRt.free();
    }
  } finally {
    await worker.close();
  }
});

function commandSpecForCase(
  caseId: string,
  ids: {
    readonly textId: string;
    readonly datasetId: string;
  },
): RuntimeCommandSpec {
  switch (caseId) {
    case "insert-text":
      return {
        kind: "insertText",
        textIdHex: ids.textId,
        scalarIndex: 6,
        text: "✨",
      };
    case "delete-text":
      return {
        kind: "deleteText",
        textIdHex: ids.textId,
        startScalar: 5,
        endScalar: 7,
      };
    case "set-mark":
      return {
        kind: "setMark",
        textIdHex: ids.textId,
        startScalar: 6,
        endScalar: 10,
        key: "core.italic",
        value: true,
        boundaryMode: "Expanding",
      };
    case "clear-mark":
      return {
        kind: "clearMark",
        textIdHex: ids.textId,
        startScalar: 0,
        endScalar: 5,
        key: "core.bold",
        boundaryMode: "Fixed",
      };
    case "create-text-comment":
      return {
        kind: "createTextComment",
        textIdHex: ids.textId,
        startScalar: 6,
        endScalar: 10,
        body: "check suffix",
        createdBy: "reviewer",
        quotedContext: "beta",
      };
    case "create-text-block":
      return { kind: "createHeading", level: 2, blockIndex: 1 };
    case "create-dataset":
      return {
        kind: "createDataset",
        fields: [
          { fieldId: "label", fieldType: "Text" },
          { fieldId: "metric", fieldType: "Int" },
        ],
      };
    case "set-dataset-cell":
      return {
        kind: "setDatasetCell",
        datasetIdHex: ids.datasetId,
        rowId: "row-2",
        fieldId: "score",
        value: 42,
      };
    case "create-table-view":
      return { kind: "createTableView", datasetIdHex: ids.datasetId };
    case "create-chart-view":
      return {
        kind: "createChartView",
        datasetIdHex: ids.datasetId,
        labelFieldId: "name",
        valueFieldId: "score",
      };
    default:
      throw new Error(`unexpected command case id: ${caseId}`);
  }
}

function executeSpecOnRuntime(
  runtime: ArcaRuntime,
  spec: RuntimeCommandSpec,
) {
  switch (spec.kind) {
    case "insertText":
      return runtime.insertText(spec.textIdHex, spec.scalarIndex, spec.text);
    case "deleteText":
      return runtime.deleteText(
        spec.textIdHex,
        spec.startScalar,
        spec.endScalar,
      );
    case "setMark":
      return runtime.setMark(
        spec.textIdHex,
        spec.startScalar,
        spec.endScalar,
        spec.key,
        spec.value,
        spec.boundaryMode,
      );
    case "clearMark":
      return runtime.clearMark(
        spec.textIdHex,
        spec.startScalar,
        spec.endScalar,
        spec.key,
        spec.boundaryMode,
      );
    case "createTextComment":
      return runtime.createTextComment(
        spec.textIdHex,
        spec.startScalar,
        spec.endScalar,
        spec.body,
        spec.createdBy,
        spec.quotedContext,
      );
    case "createRootText":
      return runtime.createRootText();
    case "insertInline":
      return runtime.insertInline(
        spec.textIdHex,
        spec.scalarIndex,
        spec.inlineKind,
        spec.value,
      );
    case "createParagraph":
      return runtime.createParagraph(spec.blockIndex);
    case "createHeading":
      return runtime.createHeading(spec.level, spec.blockIndex);
    case "createDataset":
      return runtime.createDataset(spec.fields);
    case "setDatasetCell":
      return runtime.setDatasetCell(
        spec.datasetIdHex,
        spec.rowId,
        spec.fieldId,
        spec.value,
      );
    case "createTableView":
      return runtime.createTableView(spec.datasetIdHex);
    case "createChartView":
      return runtime.createChartView(
        spec.datasetIdHex,
        spec.labelFieldId,
        spec.valueFieldId,
      );
  }
}

async function importFreshWebModule(
  tag: string,
): Promise<WasmWebModuleBindings> {
  const url = `${pathToFileURL(WEB_WASM_JS_PATH).href}?instance=${encodeURIComponent(tag)}`;
  return importEsm(url);
}

function startWasmHttpServer(wasmBytes: Uint8Array): Promise<{
  readonly baseUrl: string;
  readonly close: () => Promise<void>;
}> {
  return new Promise((resolve, reject) => {
    const server: Server = createServer((req, res) => {
      if (req.url === "/collab_wasm_bg.wasm") {
        res.writeHead(200, {
          "Content-Type": "application/wasm",
          "Content-Length": String(wasmBytes.byteLength),
        });
        res.end(Buffer.from(wasmBytes));
        return;
      }
      res.writeHead(404);
      res.end();
    });
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address() as AddressInfo;
      resolve({
        baseUrl: `http://127.0.0.1:${address.port}`,
        close: () =>
          new Promise<void>((closeResolve, closeReject) => {
            server.close((err) => (err ? closeReject(err) : closeResolve()));
          }),
      });
    });
  });
}

interface BinaryV1GoldensFile {
  snapshots: Array<{
    id: string;
    snapshot_blob_hex: string;
    snapshot_blob_hash: string;
    kernel_state_hash: string;
  }>;
  command_vectors: {
    actor_id: string;
    text_id: string;
    base_kernel_state_hash: string;
    base_snapshot_blob_hex: string;
    cases: Array<{
      id: string;
      change_id: string;
      outbound_change_cbor_hex: string;
      patches_cbor_hex: string;
      post_kernel_state_hash: string;
    }>;
  };
  transaction_lifecycle: Array<{
    id: string;
    actor_id: string;
    text_id: string;
    initial_kernel_state_hash: string;
    step_1_patches_cbor_hex: string;
    step_2_patches_cbor_hex: string;
    step_3_expected_error: string;
    step_4_patches_cbor_hex: string;
    committed_change_id: string;
    committed_outbound_change_cbor_hex: string;
    committed_patches_cbor_hex: string;
    post_commit_kernel_state_hash: string;
    post_commit_visible_text: string;
    followup_change_id: string;
    followup_outbound_change_cbor_hex: string;
    followup_patches_cbor_hex: string;
    post_followup_kernel_state_hash: string;
    post_followup_visible_text: string;
  }>;
  anchor_vectors: Array<{
    id: string;
    text_id: string;
    actor_1_id: string;
    actor_2_id: string;
    base_change_id: string;
    base_change_cbor_hex: string;
    start_anchor_cbor_hex: string;
    gap_before_anchor_cbor_hex: string;
    gap_after_anchor_cbor_hex: string;
    end_anchor_cbor_hex: string;
    initial_resolved: number[];
    concurrent_insert_change_cbor_hex: string;
    concurrent_insert_apply_patches_cbor_hex: string;
    post_insert_resolved: number[];
    concurrent_delete_change_cbor_hex: string;
    concurrent_delete_apply_patches_cbor_hex: string;
    post_delete_resolved: number[];
  }>;
  undo_vectors: Array<{
    id: string;
    text_id: string;
    actor_id: string;
    setup_insert: { change_id: string };
    target_insert: { change_id: string };
    later_insert: { change_id: string };
    undo: {
      target_change_id: string;
      change_id: string;
      outbound_change_cbor_hex: string;
      patches_cbor_hex: string;
      post_kernel_state_hash: string;
      post_visible_text: string;
    };
    unsupported_delete_target: {
      change_id: string;
      expected_error: string;
    };
  }>;
}

function loadBinaryV1Goldens(): BinaryV1GoldensFile {
  return JSON.parse(
    readFileSync(
      join(
        __dirname,
        "../../../tests/conformance/vectors/binary-v1-goldens.json",
      ),
      "utf8",
    ),
  ) as BinaryV1GoldensFile;
}

interface ContractRejectionsFile {
  cases: Array<{
    id: string;
    rule: string;
    expected_layer: string;
    cbor_hex: string;
  }>;
}

function loadContractRejections(): ContractRejectionsFile {
  return JSON.parse(
    readFileSync(
      join(
        __dirname,
        "../../../tests/conformance/vectors/contract-rejections.json",
      ),
      "utf8",
    ),
  ) as ContractRejectionsFile;
}

function loadContractRejectionBytes(id: string): Uint8Array {
  const rejection = loadContractRejections().cases.find(
    (item) => item.id === id,
  );
  assert.ok(rejection, `missing contract rejection ${id}`);
  return hexToBytes(rejection.cbor_hex);
}

interface BlockKernelGoldensFile {
  cases: Array<{
    id: string;
    registry_hex: string;
    registry_hash: string;
    snapshot_blob_hex: string;
  }>;
  frames: Array<{ id: string; canonical_cbor_hex: string }>;
}

function loadBlockKernelGoldens(): BlockKernelGoldensFile {
  return JSON.parse(
    readFileSync(
      join(
        __dirname,
        "../../../tests/conformance/vectors/block-kernel-v4-goldens.json",
      ),
      "utf8",
    ),
  ) as BlockKernelGoldensFile;
}

test("RM4.5 F2 sugar places the blocks that one transaction creates in the requested order", () => {
  const components = (commit: {
    readonly created: readonly { readonly kind: string; readonly idHex: string }[];
  }): string[] =>
    commit.created
      .filter((identity) => identity.kind === "component")
      .map((identity) => identity.idHex);
  const invalidRange = (error: unknown) => isArcaError(error) && error.code === "InvalidRange";

  // An empty document: two blocks at indices 0 and 1 of one transaction, then (on the document that
  // now holds [a, b]) three more at 1, 3 (the end), and 1 again: the order of the requests is the
  // order of the document, as the mirror of the transaction tracks the blocks it placed.
  const runtime = ArcaRuntime.create(runtimeIds(0x61, 0x62, 0x63));
  try {
    const two = runtime.transact(true, [
      { kind: "createParagraph", blockIndex: 0 },
      { kind: "createHeading", level: 2, blockIndex: 1 },
    ]);
    const [a, b] = components(two);
    assert.equal(components(two).length, 2);
    assert.deepEqual(runtime.textBlockOrder(), [a, b]);
    const mixed = runtime.transact(true, [
      { kind: "createParagraph", blockIndex: 1 },
      { kind: "createParagraph", blockIndex: 3 },
      { kind: "createParagraph", blockIndex: 1 },
    ]);
    const [x, y, z] = components(mixed);
    assert.deepEqual(runtime.textBlockOrder(), [a, z, x, b, y]);

    // The step form: the mirror lives for the transaction, a refused index changes nothing, and a
    // commit or an abort drops it, so the next transaction reads the committed order again.
    const tx = runtime.beginTransaction(true);
    const first = components(runtime.executeCommand(tx, { kind: "createParagraph", blockIndex: 5 }));
    assert.equal(first.length, 1);
    const stepOrder = runtime.textBlockOrder();
    assert.equal(stepOrder.length, 5, "a step does not change the committed order before the commit");
    assert.throws(
      () => runtime.executeCommand(tx, { kind: "createParagraph", blockIndex: 7 }),
      invalidRange,
    );
    const second = components(runtime.executeCommand(tx, { kind: "createParagraph", blockIndex: 0 }));
    runtime.commitTransaction(tx);
    assert.deepEqual(runtime.textBlockOrder(), [second[0], a, z, x, b, y, first[0]]);
    const aborted = runtime.beginTransaction(true);
    runtime.executeCommand(aborted, { kind: "createParagraph", blockIndex: 7 });
    runtime.abortTransaction(aborted);
    const after = runtime.beginTransaction(true);
    assert.throws(
      () => runtime.executeCommand(after, { kind: "createParagraph", blockIndex: 8 }),
      invalidRange,
      "an aborted transaction leaves no mirror behind",
    );
    runtime.abortTransaction(after);
  } finally {
    runtime.free();
  }

  // Three blocks on an empty document, and the same index twice (the later request comes first).
  const three = ArcaRuntime.create(runtimeIds(0x64, 0x65, 0x66));
  try {
    const created = three.transact(true, [
      { kind: "createParagraph", blockIndex: 0 },
      { kind: "createParagraph", blockIndex: 1 },
      { kind: "createHeading", level: 1, blockIndex: 2 },
    ]);
    assert.deepEqual(three.textBlockOrder(), components(created));
  } finally {
    three.free();
  }
  const twice = ArcaRuntime.create(runtimeIds(0x67, 0x68, 0x69));
  try {
    const created = twice.transact(true, [
      { kind: "createParagraph", blockIndex: 0 },
      { kind: "createParagraph", blockIndex: 0 },
    ]);
    assert.deepEqual(twice.textBlockOrder(), components(created).reverse());
  } finally {
    twice.free();
  }
});

test("RM4.5 F2 the binding layout guard names a generation mismatch and equals the ABI manifest", () => {
  const manifest = JSON.parse(
    readFileSync(join(__dirname, "../../../schemas/native-abi-v1.json"), "utf8"),
  ) as { structs: { name: string; size: number }[] };
  const sizeOf = (name: string): number => manifest.structs.find((entry) => entry.name === name)!.size;
  assert.deepEqual(
    { ...EXPECTED_ABI_LAYOUT },
    {
      major: 1,
      minor: 2,
      commandSize: sizeOf("ArcaCommand"),
      commitResultSize: sizeOf("ArcaCommitResult"),
    },
    "the connector expects the layout generation of the manifest",
  );
  // The generated package of this build reports the generation that the connector expects.
  assert.deepEqual({ ...ArcaRuntime.bindingLayout() }, { ...EXPECTED_ABI_LAYOUT });
  verifyBindingLayout(ArcaRuntime.bindingLayout());
  const refused = (actual: unknown, ...needles: RegExp[]) =>
    assert.throws(
      () => verifyBindingLayout(actual as never),
      (error: unknown) =>
        isArcaError(error) &&
        error.code === "UnsupportedArtifactVersion" &&
        needles.every((needle) => needle.test(error.message)),
    );
  // A package of an older generation (ArcaCommand was 128 bytes) names both layouts.
  refused({ ...EXPECTED_ABI_LAYOUT, commandSize: 128 }, /ArcaCommand 128/, /ArcaCommand 112/, /npm run build:wasm/);
  refused({ ...EXPECTED_ABI_LAYOUT, commitResultSize: 120 }, /ArcaCommitResult 120/, /ArcaCommitResult 144/);
  refused({ ...EXPECTED_ABI_LAYOUT, major: 2 }, /2\.2/, /1\.2/);
  // A package that does not report a layout at all is stale.
  refused(undefined, /stale/, /abiLayout/);
});

test("RM4.5 F2 the created-identities decoder is closed", () => {
  const id = (byte: number, length = 16): CborValue =>
    Cbor.bytes(Uint8Array.from({ length }, () => byte));
  const pair = (kind: number, identifier: CborValue): CborValue =>
    Cbor.array([Cbor.uint(kind), identifier]);
  const list = (...items: CborValue[]): Uint8Array => encodeCborValue(Cbor.array(items));

  // Kinds 0 to 3 in creation order (kind 3 is a root text, ADR-0022 decision 2.3).
  assert.deepEqual(
    decodeCreatedIdentities(
      list(pair(0, id(1)), pair(1, id(2)), pair(2, id(3)), pair(3, id(4))),
    ),
    [
      { kind: "component", kindTag: 0, idHex: "01".repeat(16) },
      { kind: "text", kindTag: 1, idHex: "02".repeat(16) },
      { kind: "comment", kindTag: 2, idHex: "03".repeat(16) },
      { kind: "rootText", kindTag: 3, idHex: "04".repeat(16) },
    ],
  );
  assert.deepEqual(decodeCreatedIdentities(Uint8Array.of(0x80)), []);

  const structural = (error: unknown) => isArcaError(error) && error.code === "Structural";
  const malformed = (bytes: Uint8Array, why: string) =>
    assert.throws(() => decodeCreatedIdentities(bytes), (error: unknown) => isArcaError(error), why);
  // Grammar violations are Structural.
  assert.throws(() => decodeCreatedIdentities(list(pair(4, id(1)))), structural, "kind 4");
  assert.throws(() => decodeCreatedIdentities(list(pair(0, id(1, 15)))), structural, "15 bytes");
  assert.throws(() => decodeCreatedIdentities(list(pair(0, id(1, 17)))), structural, "17 bytes");
  assert.throws(
    () => decodeCreatedIdentities(list(Cbor.uint(0), id(1))),
    structural,
    "a flat list is not a list of pairs",
  );
  assert.throws(
    () => decodeCreatedIdentities(list(Cbor.array([Cbor.uint(0)]))),
    structural,
    "a pair of one element",
  );
  assert.throws(
    () => decodeCreatedIdentities(list(Cbor.array([Cbor.uint(0), id(1), id(2)]))),
    structural,
    "a pair of three elements",
  );
  assert.throws(
    () => decodeCreatedIdentities(list(Cbor.array([Cbor.text("component"), id(1)]))),
    structural,
    "a text kind",
  );
  assert.throws(
    () => decodeCreatedIdentities(list(Cbor.array([Cbor.int(-1), id(1)]))),
    structural,
    "a negative kind",
  );
  assert.throws(
    () => decodeCreatedIdentities(list(Cbor.array([Cbor.uint(0), Cbor.text("0".repeat(16))]))),
    structural,
    "a text identifier",
  );
  assert.throws(
    () => decodeCreatedIdentities(encodeCborValue(Cbor.map([[Cbor.text("a"), Cbor.uint(1)]]))),
    structural,
    "a map is not a list",
  );
  assert.throws(() => decodeCreatedIdentities(encodeCborValue(Cbor.uint(0))), structural, "a uint");
  // Codec violations: a trailing byte, an indefinite array, a non-shortest integer, and nothing.
  malformed(Uint8Array.of(...list(pair(0, id(1))), 0x00), "a trailing byte");
  malformed(Uint8Array.of(0x9f, 0xff), "an indefinite array");
  malformed(Uint8Array.of(0x98, 0x00), "a non-shortest array length");
  malformed(Uint8Array.of(0x81, 0x82, 0x18, 0x00), "a truncated pair with a non-shortest kind");
  malformed(new Uint8Array(0), "empty input");
});

function hexToBytes(hex: string): Uint8Array {
  return Uint8Array.from(Buffer.from(hex, "hex"));
}

function bytesToHex(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("hex");
}

function runtimeIds(
  documentByte: number,
  scopeByte: number,
  actorByte: number,
): RuntimeIds {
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

/**
 * Creates one root text on `runtime` through the host command `CreateRootText` (ADR-0022 decision
 * 2.3, RT1) and returns the identity that the commit reports together with the commit. A host never
 * chooses a text identity, and a text command on any identity that no change created is refused.
 */
function createRootText<T extends { readonly created: CommitResult["created"] }>(runtime: {
  createRootText(): T;
}): {
  readonly textIdHex: string;
  readonly commit: T;
} {
  const commit = runtime.createRootText();
  assert.equal(commit.created.length, 1);
  assert.equal(commit.created[0]!.kind, "rootText");
  assert.equal(commit.created[0]!.kindTag, 3);
  return { textIdHex: commit.created[0]!.idHex, commit };
}

function loadConformanceVectorBundle(): ConformanceVectorBundle {
  const vectorsDir = join(__dirname, "../../../tests/conformance/vectors");
  const textVectors = JSON.parse(
    readFileSync(join(vectorsDir, "text-v1-cases.json"), "utf8"),
  ) as TextV1VectorFile;
  const replicationVectors = JSON.parse(
    readFileSync(join(vectorsDir, "replication-v1-cases.json"), "utf8"),
  ) as ReplicationV1VectorFile;
  const binaryGoldens = JSON.parse(
    readFileSync(join(vectorsDir, "binary-v1-goldens.json"), "utf8"),
  ) as BinaryV1GoldensVectorFile;
  return {
    textVectors,
    replicationVectors,
    binaryGoldens,
  };
}

interface ConnectorDigestPinFile {
  readonly format_version: number;
  readonly kind: string;
  readonly note: string;
  readonly digests: readonly ConnectorVectorDigest[];
}

// The frozen F1 pin is read, never written. Node CJS, Browser ESM, Web Worker,
// and the bundled browser build must each equal it by value.
function loadConnectorDigestPin(): readonly ConnectorVectorDigest[] {
  const pinPath = join(
    __dirname,
    "../../../tests/conformance/vectors/connector-digests-v1.json",
  );
  const pin = JSON.parse(readFileSync(pinPath, "utf8")) as ConnectorDigestPinFile;
  assert.equal(pin.format_version, 1);
  assert.equal(pin.digests.length, 29);
  return pin.digests;
}

const PINNED_F1_CONNECTOR_DIGESTS: readonly ConnectorVectorDigest[] =
  loadConnectorDigestPin();

test("F1 cross-language conformance vector runner matches across Node CJS, Browser ESM, and Web Worker", async () => {
  const bundle = loadConformanceVectorBundle();
  const wasmBytes = Uint8Array.from(readFileSync(WEB_WASM_BIN_PATH));

  // 1. Node CJS
  const nodeDigests = runConnectorConformanceSuite(bundle, ArcaRuntime);
  assert.deepEqual(nodeDigests, PINNED_F1_CONNECTOR_DIGESTS);

  // 2. Browser ESM
  const webBindings = await importEsm(pathToFileURL(WEB_WASM_JS_PATH).href);
  const webHost = new ArcaWebRuntimeHost(webBindings);
  webHost.initSync(wasmBytes);
  const webDigests = runConnectorConformanceSuite(bundle, webHost);
  assert.deepEqual(webDigests, PINNED_F1_CONNECTOR_DIGESTS);

  // 3. Isolated Web Worker
  const workerClient = new ArcaWorkerRuntimeClient();
  try {
    await workerClient.initSync(wasmBytes);
    const workerDigests = await workerClient.runConformanceSuite(bundle);
    assert.deepEqual(workerDigests, PINNED_F1_CONNECTOR_DIGESTS);
  } finally {
    await workerClient.close();
  }

  if (process.env.ARCANINE_PRINT_CONNECTOR_DIGESTS) {
    console.log(
      `ARCANINE_CONNECTOR_DIGESTS_JSON=${JSON.stringify(nodeDigests)}`,
    );
  }
});

/** The contract pin of the official registry file (ADR-0022 rule R-a), read by value. */
function loadOfficialRegistryPin(): string {
  const versions = JSON.parse(
    readFileSync(
      join(__dirname, "../../../schemas/contract-versions.json"),
      "utf8",
    ),
  ) as {
    supporting_profiles: {
      "component-registry-official": { sha256: string };
    };
  };
  return versions.supporting_profiles["component-registry-official"].sha256;
}

/** Replaces payload element `index` of a ClientHello or ServerHello frame, keeping the frame bytes canonical. */
function replacePayloadElement(
  frameBytes: Uint8Array,
  index: number,
  value: CborValue,
): Uint8Array {
  const root = decodeCborRoot(frameBytes);
  assert.ok(root.kind === "map");
  const entries = root.value.map(([key, field]): [CborValue, CborValue] => {
    if (key.kind === "text" && key.value === "payload") {
      assert.ok(field.kind === "array");
      const items = [...field.value];
      items[index] = value;
      return [key, Cbor.array(items)];
    }
    return [key, field];
  });
  return encodeCborValue(Cbor.map(entries));
}

test("patch list v1 (ADR-0022 decision 9): placement, field paths, and derived patches reach the connector", () => {
  const runtime = ArcaRuntime.create({
    documentIdHex: idHex(1),
    scopeIdHex: idHex(2),
    actorIdHex: idHex(3),
  });
  try {
    // A heading reports its starting level (rule P-C) and its attach (rule P-I).
    const heading = runtime.createHeading(2, 0);
    assert.deepEqual(
      heading.patches.map((patch) => [patch.kind, patch.kindTag]),
      [
        ["ComponentChanged", 8],
        ["ComponentInserted", 5],
      ],
    );
    const [changed, inserted] = heading.patches;
    assert.deepEqual(changed!.fieldPaths, [{ field: "level" }]);
    assert.ok(changed!.componentIdHex !== undefined);
    assert.equal(inserted!.componentIdHex, changed!.componentIdHex);
    assert.deepEqual(inserted!.placement, { targetKind: "ScopeRoot", index: 0 });

    // A dataset reports its columns; a cell write reports the cell key and the derived views.
    const handle = runtime.beginTransaction(true);
    const dataset = runtime.executeCommand(handle, {
      kind: "createDataset",
      fields: [
        { fieldId: "name", fieldType: "Text" },
        { fieldId: "score", fieldType: "Int" },
      ],
    });
    assert.deepEqual(dataset.patches.map((patch) => patch.kind), ["ComponentChanged"]);
    assert.deepEqual(dataset.patches[0]!.fieldPaths, [{ field: "columns" }]);
    const datasetIdHex = dataset.created[0]!.idHex;
    assert.equal(datasetIdHex, dataset.patches[0]!.componentIdHex);
    const table = runtime.executeCommand(handle, {
      kind: "createTableView",
      datasetIdHex,
    });
    assert.deepEqual(table.patches.map((patch) => patch.kind), ["DerivedChanged"]);
    const cell = runtime.executeCommand(handle, {
      kind: "setDatasetCell",
      datasetIdHex,
      rowId: "row-1",
      fieldId: "score",
      value: 4,
    });
    assert.deepEqual(
      cell.patches.map((patch) => patch.kind),
      ["ComponentChanged", "DerivedChanged"],
    );
    const [cellChanged, derived] = cell.patches;
    assert.equal(cellChanged!.componentIdHex, datasetIdHex);
    assert.equal(cellChanged!.fieldPaths!.length, 1);
    assert.equal(cellChanged!.fieldPaths![0]!.field, "cells");
    assert.match(cellChanged!.fieldPaths![0]!.key!, /^[0-9a-f]+$/);
    assert.equal(derived!.componentIdHex, table.patches[0]!.componentIdHex);
    runtime.commitTransaction(handle);

    // The canonical bytes of the list are [kind, payload] for every patch.
    const bytes = heading.patchesBytes;
    assert.equal(bytes[0], 0x82, "a list of two patches");
    assert.equal(bytes[1], 0x82, "the first patch is a two-element array");
    assert.equal(bytes[2], 8, "its kind is ComponentChanged");
  } finally {
    runtime.free();
  }
});

test("F4 canonical CBOR codec and SPEC-007 WireFrame encode/decode/validation for the single current contract", () => {
  const sessionIdHex = idHex(0x81);
  const documentIdHex = idHex(0x82);
  const scopeIdHex = idHex(0x83);
  const stateHashHex = "aa".repeat(32);

  // ADR-0021: protocol 4 negotiates the executable tuple (2, 4, 4). The
  // constants must match the artifacts the runtime actually produces.
  assert.equal(WIRE_PROTOCOL_VERSION, 4);
  assert.deepEqual(
    [CHANGE_BODY_VERSION, CANONICAL_STATE_EPOCH, SNAPSHOT_BLOB_VERSION],
    [2, 4, 4],
  );
  const kernelGoldens = loadBlockKernelGoldens();
  const emptyKernelCase = kernelGoldens.cases.find(
    (item) => item.id === "empty-v4",
  );
  assert.ok(emptyKernelCase);
  const runtime = ArcaRuntime.create(runtimeIds(0x81, 0x82, 0x84));
  let officialSha = "";
  let executedProfiles: readonly string[] = [];
  try {
    const { textIdHex: tupleTextId } = createRootText(runtime);
    const changeBody = decodeCborRoot(
      runtime.insertText(tupleTextId, 0, "tuple").outboundChange,
    );
    assert.ok(changeBody.kind === "array");
    assert.deepEqual(changeBody.value[0], Cbor.uint(CHANGE_BODY_VERSION));
    const snapshot = runtime.snapshot();
    assert.equal(snapshot.snapshotFormatVersion, SNAPSHOT_BLOB_VERSION);
    assert.equal(snapshot.canonicalStateEpoch, CANONICAL_STATE_EPOCH);
    officialSha = runtime.officialRegistrySha256Hex();
    executedProfiles = runtime.stateProfiles();
  } finally {
    runtime.free();
  }

  // The runtime pins the official definition file by its SHA-256 (rule R-a),
  // and the pin is the value in schemas/contract-versions.json.
  assert.equal(officialSha, loadOfficialRegistryPin());
  assert.equal(officialSha, emptyKernelCase.registry_hash);

  // Every v4 frame golden decodes and re-encodes byte-for-byte.
  const goldenFrames = new Map<string, string>();
  for (const golden of kernelGoldens.frames) {
    const decoded = decodeWireFrame(hexToBytes(golden.canonical_cbor_hex));
    assert.equal(
      bytesToHex(encodeWireFrame(decoded)),
      golden.canonical_cbor_hex,
      golden.id,
    );
    goldenFrames.set(golden.id, golden.canonical_cbor_hex);
  }
  assert.equal(goldenFrames.size, 9);
  const goldenClientHello = decodeWireFrame(
    hexToBytes(goldenFrames.get("client-hello-v4")!),
  );
  const goldenServerHello = decodeWireFrame(
    hexToBytes(goldenFrames.get("server-hello-v4")!),
  );
  validateServerHello(goldenServerHello, goldenClientHello);
  assert.ok(goldenClientHello.payload.kind === "clientHello");
  assert.ok(goldenServerHello.payload.kind === "serverHello");
  // The executed set that the runtime reports is the set that the golden hellos carry (rule H1).
  assert.deepEqual(goldenClientHello.payload.stateProfiles, executedProfiles);
  assert.ok(
    goldenServerHello.payload.stateProfiles.every((profile) =>
      executedProfiles.includes(profile),
    ),
  );
  assert.equal(goldenServerHello.payload.officialRegistrySha256Hex, officialSha);
  // The connector's ClientHello builder reproduces the golden bytes from the
  // runtime's own official SHA-256.
  assert.equal(
    bytesToHex(
      encodeWireFrame(
        createClientHelloFrame({
          sessionIdHex: goldenClientHello.sessionIdHex,
          documentIdHex: goldenClientHello.documentIdHex,
          scopeIdHex: goldenClientHello.scopeIdHex!,
          requestId: null,
          maxFrameBytes: goldenClientHello.payload.maxFrameBytes,
          officialRegistrySha256Hex: officialSha,
          stateProfiles: executedProfiles,
        }),
      ),
    ),
    goldenFrames.get("client-hello-v4"),
  );
  const goldenMismatch = decodeWireFrame(
    hexToBytes(goldenFrames.get("registry-mismatch-v4")!),
  );
  assert.ok(goldenMismatch.payload.kind === "nack");
  assert.equal(goldenMismatch.payload.code, "ComponentRegistryMismatch");
  assert.equal(goldenMismatch.payload.artifact, null);
  assert.equal(goldenMismatch.payload.requiredOfficialRegistrySha256Hex, officialSha);
  assert.deepEqual(goldenMismatch.payload.requiredStateProfiles, []);

  const clientHello = createClientHelloFrame({
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
    requestId: 7,
    officialRegistrySha256Hex: officialSha,
    stateProfiles: executedProfiles,
  });
  const decodedHello = decodeWireFrame(encodeWireFrame(clientHello));
  assert.deepEqual(decodedHello, clientHello);

  const serverHello: ArcaWireFrame = {
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.ServerHello,
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
    requestId: 7,
    payload: {
      kind: "serverHello",
      maxFrameBytes: 4 * 1024 * 1024,
      presence: true,
      changeBodyVersion: CHANGE_BODY_VERSION,
      canonicalStateEpoch: CANONICAL_STATE_EPOCH,
      snapshotBlobVersion: SNAPSHOT_BLOB_VERSION,
      stateHashHex,
      officialRegistrySha256Hex: officialSha,
      stateProfiles: executedProfiles,
    },
    checksum: null,
  };
  const decodedServerHello = decodeWireFrame(encodeWireFrame(serverHello));
  assert.deepEqual(decodedServerHello, serverHello);
  validateServerHello(decodedServerHello, decodedHello);
  assert.ok(serverHello.payload.kind === "serverHello");
  const serverPayload = serverHello.payload;

  // A ServerHello selecting a non-executable tuple must be rejected.
  assert.throws(
    () =>
      validateServerHello(
        {
          ...serverHello,
          payload: { ...serverPayload, canonicalStateEpoch: 3 },
        },
        decodedHello,
      ),
    (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
  );
  // H5: a ServerHello that carries another official SHA-256 is a typed registry mismatch.
  assert.throws(
    () =>
      validateServerHello(
        {
          ...serverHello,
          payload: { ...serverPayload, officialRegistrySha256Hex: "00".repeat(32) },
        },
        decodedHello,
      ),
    (err: unknown) =>
      isArcaError(err) && err.code === "ComponentRegistryMismatch",
  );
  // H5: a room profile that the client does not execute is refused client-side. The profile is a
  // grammatical identifier that no build executes (core.generic.v1 is executed since RM4.5 R2b).
  assert.throws(
    () =>
      validateServerHello(
        {
          ...serverHello,
          payload: { ...serverPayload, stateProfiles: ["unknown.profile"] },
        },
        decodedHello,
      ),
    (err: unknown) => isArcaError(err) && err.code === "UnsupportedStateProfile",
  );
  // H5 subset: a profile the room uses must be in the client's own set.
  assert.ok(decodedHello.payload.kind === "clientHello");
  const narrowHello: ArcaWireFrame = {
    ...decodedHello,
    payload: {
      ...decodedHello.payload,
      stateProfiles: executedProfiles.filter(
        (profile) => profile !== "core.dataset.v3",
      ),
    },
  };
  assert.throws(
    () => validateServerHello(decodedServerHello, narrowHello),
    (err: unknown) =>
      isArcaError(err) && err.code === "UnsupportedStateProfile",
  );
  // The official SHA-256 is a 32-byte hex string; anything else is refused.
  assert.throws(
    () =>
      createClientHelloFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        officialRegistrySha256Hex: "00",
        stateProfiles: executedProfiles,
      }),
    (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
  );
  assert.equal(
    createClientHelloFrame({
      sessionIdHex,
      documentIdHex,
      scopeIdHex,
      officialRegistrySha256Hex: officialSha.toUpperCase(),
      stateProfiles: executedProfiles,
    }).payload.kind,
    "clientHello",
  );

  // T6: the state-profile-id grammar is open at the wire. A grammatical profile
  // this build does not execute round-trips; admission refuses it instead.
  const openHello = createClientHelloFrame({
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
    officialRegistrySha256Hex: officialSha,
    stateProfiles: ["core.dataset.v2", "unknown.profile"],
  });
  assert.deepEqual(decodeWireFrame(encodeWireFrame(openHello)), openHello);
  const refusedProfiles = [
    "Core.Generic.v1",
    "core",
    "core..v1",
    `core.${"a".repeat(124)}`,
  ];
  for (const refused of refusedProfiles) {
    assert.throws(
      () =>
        encodeWireFrame({
          ...openHello,
          payload: { ...openHello.payload, stateProfiles: [refused] },
        } as ArcaWireFrame),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
      refused,
    );
    assert.throws(
      () =>
        decodeWireFrame(
          replacePayloadElement(
            encodeWireFrame(clientHello),
            6,
            Cbor.array([Cbor.text(refused)]),
          ),
        ),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
      refused,
    );
  }

  // ChangeBatch, PresenceUpdate, Ping, Close roundtrip
  const batchFrame = createChangeBatchFrame({
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
    requestId: 8,
    changes: [new Uint8Array([1, 2, 3, 4])],
  });
  assert.deepEqual(decodeWireFrame(encodeWireFrame(batchFrame)), batchFrame);

  const presenceFrame = createPresenceUpdateFrame({
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
    sequence: 42,
    body: new TextEncoder().encode("cursor:12"),
  });
  assert.deepEqual(
    decodeWireFrame(encodeWireFrame(presenceFrame)),
    presenceFrame,
  );

  const pingFrame = createPingFrame({
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
    requestId: 9,
  });
  assert.deepEqual(decodeWireFrame(encodeWireFrame(pingFrame)), pingFrame);

  const closeFrame = createCloseFrame({
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
  });
  assert.deepEqual(decodeWireFrame(encodeWireFrame(closeFrame)), closeFrame);

  // Nack field rules: the official SHA-256 belongs to ComponentRegistryMismatch,
  // the profile set to UnsupportedStateProfile, and the artifact fields to
  // UnsupportedArtifactVersion.
  const nackFrame = (
    payload: Extract<ArcaWireFrame["payload"], { kind: "nack" }>,
  ): ArcaWireFrame => ({
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: ArcaWireFrameType.Nack,
    sessionIdHex,
    documentIdHex,
    scopeIdHex,
    requestId: 10,
    payload,
    checksum: null,
  });
  const registryNack = nackFrame({
    kind: "nack",
    code: "ComponentRegistryMismatch",
    diagnostic: "registry mismatch",
    artifact: null,
    offeredVersions: [],
    supportedVersions: [],
    requiredStateProfiles: [],
    requiredOfficialRegistrySha256Hex: officialSha,
  });
  assert.deepEqual(decodeWireFrame(encodeWireFrame(registryNack)), registryNack);
  const profileNack = nackFrame({
    kind: "nack",
    code: "UnsupportedStateProfile",
    diagnostic: "profile",
    artifact: null,
    offeredVersions: [],
    supportedVersions: [],
    requiredStateProfiles: ["core.generic.v1"],
    requiredOfficialRegistrySha256Hex: null,
  });
  assert.deepEqual(decodeWireFrame(encodeWireFrame(profileNack)), profileNack);
  const versionNack = nackFrame({
    kind: "nack",
    code: "UnsupportedArtifactVersion",
    diagnostic: "snapshot blob",
    artifact: ArcaArtifactKind.SnapshotBlob,
    offeredVersions: [3],
    supportedVersions: [SNAPSHOT_BLOB_VERSION],
    requiredStateProfiles: [],
    requiredOfficialRegistrySha256Hex: null,
  });
  assert.deepEqual(decodeWireFrame(encodeWireFrame(versionNack)), versionNack);
  for (const invalid of [
    // Non-null artifact on a code other than UnsupportedArtifactVersion.
    nackFrame({
      kind: "nack",
      code: "InvalidFrame",
      diagnostic: "bad",
      artifact: ArcaArtifactKind.ChangeBody,
      offeredVersions: [1],
      supportedVersions: [CHANGE_BODY_VERSION],
      requiredStateProfiles: [],
      requiredOfficialRegistrySha256Hex: null,
    }),
    // An official SHA-256 on a code other than ComponentRegistryMismatch.
    nackFrame({
      kind: "nack",
      code: "InvalidHello",
      diagnostic: "bad",
      artifact: null,
      offeredVersions: [],
      supportedVersions: [],
      requiredStateProfiles: [],
      requiredOfficialRegistrySha256Hex: officialSha,
    }),
    // ComponentRegistryMismatch without the room's official SHA-256.
    nackFrame({
      kind: "nack",
      code: "ComponentRegistryMismatch",
      diagnostic: "bad",
      artifact: null,
      offeredVersions: [],
      supportedVersions: [],
      requiredStateProfiles: [],
      requiredOfficialRegistrySha256Hex: null,
    }),
    // ComponentRegistryMismatch that also names profiles.
    nackFrame({
      kind: "nack",
      code: "ComponentRegistryMismatch",
      diagnostic: "bad",
      artifact: null,
      offeredVersions: [],
      supportedVersions: [],
      requiredStateProfiles: ["core.generic.v1"],
      requiredOfficialRegistrySha256Hex: officialSha,
    }),
    // UnsupportedStateProfile that carries the registry.
    nackFrame({
      kind: "nack",
      code: "UnsupportedStateProfile",
      diagnostic: "bad",
      artifact: null,
      offeredVersions: [],
      supportedVersions: [],
      requiredStateProfiles: ["core.generic.v1"],
      requiredOfficialRegistrySha256Hex: officialSha,
    }),
    // UnsupportedStateProfile without any profile.
    nackFrame({
      kind: "nack",
      code: "UnsupportedStateProfile",
      diagnostic: "bad",
      artifact: null,
      offeredVersions: [],
      supportedVersions: [],
      requiredStateProfiles: [],
      requiredOfficialRegistrySha256Hex: null,
    }),
  ]) {
    assert.throws(
      () => encodeWireFrame(invalid),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
    );
  }

  // Reject non-canonical integer encoding (0x18 0x05 for 5) and trailing bytes
  assert.throws(
    () => decodeCborRoot(new Uint8Array([0x18, 0x05])),
    (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
  );
  assert.throws(
    () =>
      decodeCborRoot(new Uint8Array([...encodeCborValue(Cbor.uint(1)), 0x00])),
    (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
  );
  // Reject non-safe-integer float in Cbor.uint
  assert.throws(
    () => Cbor.uint(1.5),
    (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
  );

  // Contract frame rejections fail closed; an unknown protocol version is a
  // typed UnsupportedArtifactVersion in both directions. The frame rejections
  // include the retired Hello and Nack shapes (RM4.4 run 6).
  const frameRejections = loadContractRejections().cases.filter(
    (item) => item.rule === "frame",
  );
  assert.equal(frameRejections.length, 8);
  for (const rejection of frameRejections) {
    assert.throws(
      () => decodeWireFrame(hexToBytes(rejection.cbor_hex)),
      (err: unknown) =>
        isArcaError(err) &&
        (rejection.expected_layer !== "version" ||
          err.code === "UnsupportedArtifactVersion"),
      rejection.id,
    );
  }
  assert.throws(
    () => encodeWireFrame({ ...clientHello, protocolVersion: 3 }),
    (err: unknown) =>
      isArcaError(err) && err.code === "UnsupportedArtifactVersion",
  );
});

test("a document session keeps its undo and redo history when it changes its actor or catches up from a snapshot", () => {
  const session = ArcaDocumentSession.create(runtimeIds(0xb1, 0xb2, 0xb3));
  const peer = ArcaDocumentSession.create(runtimeIds(0xb1, 0xb2, 0xb4));
  const forward = (commit: { outboundChange: Uint8Array } | null): void => {
    assert.ok(commit !== null, "the replay performed");
    peer.applyChange(commit.outboundChange);
  };
  try {
    const root = session.createRootText();
    const textId = root.created[0]!.idHex;
    forward(root);
    forward(session.insertText(textId, 0, "one"));
    session.closeUndoGroup();
    const beforeTwo = session.snapshot().snapshotBlobBytes;
    forward(session.insertText(textId, 3, " two"));
    forward(session.undoSession());

    session.setActor(idHex(0xb5));
    assert.equal(session.ids.actorIdHex, idHex(0xb5));
    assert.equal(session.canUndo() && session.canRedo(), true);
    forward(session.redoSession());
    assert.equal(peer.visibleText(textId), "one two");

    session.replaceFromSnapshot(peer.snapshot().snapshotBlobBytes);
    forward(session.undoSession());
    forward(session.undoSession());
    assert.equal(peer.visibleText(textId), "");
    assert.equal(session.stateHashHex(), peer.stateHashHex());

    // A replacement that drops changes of the session cannot keep the entries that name them.
    session.replaceFromSnapshot(beforeTwo);
    assert.equal(session.visibleText(textId), "one");
    assert.equal(session.canUndo() || session.canRedo(), false);
  } finally {
    session.free();
    peer.free();
  }
});

test("RM7a: native-abi 1.2 session undo/redo (canUndo, canRedo, closeUndoGroup, undoSession, redoSession) replays deletions and marks on ArcaRuntime and ArcaDocumentSession, and a peer converges", () => {
  const session = ArcaDocumentSession.create(runtimeIds(0xa1, 0xa2, 0xa3));
  const peer = ArcaDocumentSession.create(runtimeIds(0xa1, 0xa2, 0xa4));
  const forward = (commit: { outboundChange: Uint8Array } | null): void => {
    assert.ok(commit !== null, "the replay performed");
    peer.applyChange(commit.outboundChange);
  };
  try {
    assert.equal(session.canUndo(), false);
    assert.equal(session.canRedo(), false);
    assert.equal(session.undoSession(), null);
    assert.equal(session.redoSession(), null);

    const root = session.createRootText();
    const textIdHex = root.created[0]!.idHex;
    peer.applyChange(root.outboundChange);
    session.closeUndoGroup();
    forward(session.insertText(textIdHex, 0, "hello world"));
    session.closeUndoGroup();
    forward(session.deleteText(textIdHex, 0, 6));
    session.closeUndoGroup();
    forward(session.setMark(textIdHex, 0, 5, "core.bold", true, "Expanding"));
    assert.equal(session.visibleText(textIdHex), "world");
    assert.equal(session.canUndo(), true);
    assert.equal(session.canRedo(), false);

    forward(session.undoSession());
    assert.equal(session.visibleText(textIdHex), "world", "the mark undo keeps the text");
    assert.equal(session.canRedo(), true);
    forward(session.undoSession());
    assert.equal(session.visibleText(textIdHex), "hello world", "the deletion undo restores hello");
    forward(session.undoSession());
    assert.equal(session.visibleText(textIdHex), "");
    forward(session.redoSession());
    forward(session.redoSession());
    forward(session.redoSession());
    assert.equal(session.visibleText(textIdHex), "world");
    assert.equal(session.canRedo(), false);
    assert.equal(session.redoSession(), null);
    assert.equal(peer.visibleText(textIdHex), "world");
    assert.equal(peer.stateHashHex(), session.stateHashHex());

    // The same surface on the bare ArcaRuntime.
    const runtime = ArcaRuntime.create(runtimeIds(0xb1, 0xb2, 0xb3));
    try {
      assert.equal(runtime.canUndo(), false);
      assert.equal(runtime.undoSession(), undefined);
      const runtimeText = runtime.createRootText().created[0]!.idHex;
      runtime.closeUndoGroup();
      runtime.insertText(runtimeText, 0, "abc");
      assert.equal(runtime.canUndo(), true);
      const undone = runtime.undoSession();
      assert.ok(undone !== undefined && undone.changeIdHex.length === 64);
      assert.equal(runtime.visibleText(runtimeText), "");
      assert.equal(runtime.canRedo(), true);
      assert.ok(runtime.redoSession() !== undefined);
      assert.equal(runtime.visibleText(runtimeText), "abc");
      assert.equal(runtime.redoSession(), undefined);
    } finally {
      runtime.free();
    }
  } finally {
    session.free();
    peer.free();
  }
});

test("RM7-fix m1: undoSession/redoSession clear localUndoStack and ArcaDocumentSessionSnapshot exposes canUndo/canRedo", () => {
  const session = ArcaDocumentSession.create(runtimeIds(0xc1, 0xc2, 0xc3));
  try {
    const initialSnap = session.getSnapshot();
    assert.equal(initialSnap.canUndo, false);
    assert.equal(initialSnap.canRedo, false);
    assert.equal(initialSnap.canUndoLocal, false);

    const root = session.createRootText();
    const textIdHex = root.created[0]!.idHex;
    session.closeUndoGroup();
    session.insertText(textIdHex, 0, "hello");
    assert.equal(session.canUndoLocal(), true);
    assert.equal(session.getSnapshot().canUndoLocal, true);
    assert.equal(session.getSnapshot().canUndo, true);
    assert.equal(session.getSnapshot().canRedo, false);

    const undone = session.undoSession();
    assert.ok(undone !== null);
    assert.equal(session.canUndoLocal(), false, "undoSession must clear stale localUndoStack entries");
    assert.equal(session.getSnapshot().canUndoLocal, false);
    assert.equal(session.undoLastLocalChange(), null);
    assert.equal(session.getSnapshot().canUndo, false);
    assert.equal(session.getSnapshot().canRedo, true);

    const redone = session.redoSession();
    assert.ok(redone !== null);
    assert.equal(session.canUndoLocal(), false, "redoSession must keep localUndoStack cleared");
    assert.equal(session.getSnapshot().canUndo, true);
    assert.equal(session.getSnapshot().canRedo, false);
  } finally {
    session.free();
  }
  assert.equal(session.getSnapshot().canUndo, false);
  assert.equal(session.getSnapshot().canRedo, false);
});

test("F4 ArcaTextBridge, IMECompositionState, and ArcaDocumentSession patch stream, selection remapping, typing marks, and local undo", () => {
  const docA = ArcaDocumentSession.create(runtimeIds(0x91, 0x92, 0x93));
  const docB = ArcaDocumentSession.create(runtimeIds(0x91, 0x92, 0x95));
  // A text exists only after a host command created it (ADR-0022 decision 2.3, RT1); docB learns
  // it by applying the creating change, before the patch stream of docA is observed.
  const rootCommit = docA.createRootText();
  const textIdHex = rootCommit.created[0]!.idHex;
  docB.applyChange(rootCommit.outboundChange);

  const observedEvents: ArcaPatchStreamEvent[] = [];
  const unsubPatches = docA.subscribePatches((event) => {
    observedEvents.push(event);
  });

  try {
    // 1. UTF-16 <-> scalar and grapheme cluster navigation on emoji + combining marks
    const sample = "A😀e\u0301Z";
    assert.equal(ArcaTextBridge.scalarCount(sample), 5);
    assert.equal(ArcaTextBridge.scalarIndexToUtf16Offset(sample, 0), 0);
    assert.equal(ArcaTextBridge.scalarIndexToUtf16Offset(sample, 1), 1);
    assert.equal(ArcaTextBridge.scalarIndexToUtf16Offset(sample, 2), 3); // after 😀 (2 UTF-16 code units)
    assert.equal(ArcaTextBridge.scalarIndexToUtf16Offset(sample, 4), 5); // after e + combining acute
    // Trailing surrogate offset 2 clamps down to leading surrogate scalar 1
    assert.equal(ArcaTextBridge.utf16OffsetToScalarIndex(sample, 2), 1);
    // Extended grapheme navigation skips over e + \u0301 as a single grapheme cluster (scalars 2 -> 4)
    assert.equal(ArcaTextBridge.nextGraphemeScalarIndex(sample, 2), 4);
    assert.equal(ArcaTextBridge.previousGraphemeScalarIndex(sample, 4), 2);
    assert.equal(ArcaTextBridge.clampToGraphemeBoundaryScalarIndex(sample, 3), 2);

    // 2. IMECompositionState does not emit CRDT ops during preedit composition
    const ime = new IMECompositionState();
    const baseCommit = docA.insertText(textIdHex, 0, "Hello world");
    docB.applyChange(baseCommit.outboundChange);
    assert.equal(observedEvents.length, 1);

    ime.startComposition({ startScalar: 6, endScalar: 6 }, "n");
    ime.updateComposition("ni");
    ime.updateComposition("nihao");
    assert.equal(ime.isComposing, true);
    assert.equal(ime.previewText(docA.visibleText(textIdHex)), "Hello nihaoworld");
    // Runtime state must remain untouched while IME composition is uncommitted
    assert.equal(docA.visibleText(textIdHex), "Hello world");
    assert.equal(observedEvents.length, 1);

    const committedIme = ime.commitComposition("👋 ");
    assert.ok(committedIme);
    assert.equal(ime.isComposing, false);
    const imeCommitResult = docA.insertText(
      textIdHex,
      committedIme.replacementRangeScalar.startScalar,
      committedIme.committedText,
    );
    docB.applyChange(imeCommitResult.outboundChange);
    assert.equal(docA.visibleText(textIdHex), "Hello 👋 world");
    assert.equal(docB.visibleText(textIdHex), "Hello 👋 world");

    // 3. Tracked selection anchor remapping across concurrent remote edits
    // Inverted range [13, 8] normalizes to [8, 13]
    docA.setTrackedSelectionScalar(textIdHex, {
      startScalar: 13,
      endScalar: 8,
    });
    assert.deepEqual(docA.trackedSelectionScalar(textIdHex), {
      startScalar: 8,
      endScalar: 13,
    });
    // Select "world" in docA: scalars [8, 13], UTF-16 [9, 14]
    docA.setTrackedSelectionUtf16(textIdHex, 9, 14);
    assert.deepEqual(docA.trackedSelectionScalar(textIdHex), {
      startScalar: 8,
      endScalar: 13,
    });

    // Peer docB inserts "⚡" at scalar 0
    const remotePrefix = docB.insertText(textIdHex, 0, "⚡");
    docA.applyChange(remotePrefix.outboundChange);

    assert.equal(docA.visibleText(textIdHex), "⚡Hello 👋 world");
    assert.deepEqual(docA.trackedSelectionScalar(textIdHex), {
      startScalar: 9,
      endScalar: 14,
    });
    assert.deepEqual(docA.trackedSelectionUtf16(textIdHex), {
      start: 10,
      len: 5,
    });

    // 4. SPEC-005 §13.3 empty-selection typing marks + clear on explicit caret movement
    docA.setTrackedSelectionScalar(textIdHex, { startScalar: 14, endScalar: 14 });
    docA.setTypingMark("core.bold", true, "Expanding");
    assert.equal(docA.typingMarks().length, 1);
    const typedCommit = docA.insertTextWithTypingMarks(textIdHex, 14, "!");
    docB.applyChange(typedCommit.outboundChange);
    assert.equal(docA.visibleText(textIdHex), "⚡Hello 👋 world!");
    assert.equal(
      typedCommit.patches.some((p) => p.kind === "MarksChanged"),
      true,
    );
    // Moving caret explicitly clears active typing marks
    docA.moveCaretLeftByGrapheme(textIdHex);
    assert.equal(docA.typingMarks().length, 0);

    // 5. Selective local insertion undo (reverts the last pure insertion: "👋 ")
    assert.equal(docA.canUndoLocal(), true);
    const undoCommit = docA.undoLastLocalChange();
    assert.ok(undoCommit);
    docB.applyChange(undoCommit.outboundChange);
    assert.equal(docA.visibleText(textIdHex), "⚡Hello world!");
    assert.equal(docB.visibleText(textIdHex), "⚡Hello world!");
    assert.equal(docA.stateHashHex(), docB.stateHashHex());
  } finally {
    unsubPatches();
    docA.free();
    docB.free();
  }
});

test("F4 self-contained browser ESM bundle (dist/browser.bundle.mjs) runs without Node built-ins and passes the F1 29-vector conformance suite", async () => {
  const bundlePath = join(__dirname, "../dist/browser.bundle.mjs");
  const bundleSource = readFileSync(bundlePath, "utf8");
  assert.doesNotMatch(bundleSource, /\brequire\s*\(/);
  assert.doesNotMatch(bundleSource, /['"]node:[^'"]+['"]/);

  const browserBundle = (await importEsm(
    `${pathToFileURL(bundlePath).href}?t=${Date.now()}`,
  )) as unknown as {
    initArcaBrowserBundleSync: (
      bytes: Uint8Array,
    ) => ConnectorRuntimeFactory;
    ArcaDocumentSession: typeof ArcaDocumentSession;
    runConnectorConformanceSuite: typeof runConnectorConformanceSuite;
  };

  const wasmBytes = Uint8Array.from(
    readFileSync(join(__dirname, "../dist/collab_wasm_bg.wasm")),
  );
  const host = browserBundle.initArcaBrowserBundleSync(wasmBytes);

  const session = browserBundle.ArcaDocumentSession.create(
    runtimeIds(0xa1, 0xa2, 0xa3),
  );
  try {
    const textIdHex = session.createRootText().created[0]!.idHex;
    session.insertText(textIdHex, 0, "bundled browser esm");
    assert.equal(session.visibleText(textIdHex), "bundled browser esm");
  } finally {
    session.free();
  }

  const vectorBundle = loadConformanceVectorBundle();
  const digests = browserBundle.runConnectorConformanceSuite(
    vectorBundle,
    host,
  );
  assert.deepEqual(digests, PINNED_F1_CONNECTOR_DIGESTS);
});

test("F4 ArcaRelaySyncSession synchronizes two ArcaDocumentSession replicas live over WebSocket through arcanine-relay", async () => {
  const documentIdHex = idHex(0xb1);
  const scopeIdHex = idHex(0xb2);

  const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);
  const docA = ArcaDocumentSession.create({
    documentIdHex,
    scopeIdHex,
    actorIdHex: idHex(0xb4),
  });
  const docB = ArcaDocumentSession.create({
    documentIdHex,
    scopeIdHex,
    actorIdHex: idHex(0xb5),
  });
  const syncA = new ArcaRelaySyncSession({
    sessionIdHex: idHex(0xc1),
    document: docA,
  });
  const syncB = new ArcaRelaySyncSession({
    sessionIdHex: idHex(0xc2),
    document: docB,
  });

  try {
    // Local commits before connect are non-blocking and queued in docA: the first creates the
    // root text (ADR-0022 decision 2.3, RT1) and the second writes it.
    const rootCommit = docA.createRootText();
    const textIdHex = rootCommit.created[0]!.idHex;
    const offlineCommit = docA.insertText(textIdHex, 0, "Alpha");
    assert.equal(docA.visibleText(textIdHex), "Alpha");
    assert.equal(docA.pendingOutboundChangeCount(), 2);

    const [snapA, snapB] = await Promise.all([
      syncA.connect(relay.url),
      syncB.connect(relay.url),
    ]);
    assert.equal(snapA.status, "connected");
    assert.equal(snapB.status, "connected");

    // Wait for offlineCommit to flush from A -> relay -> B and Ack on A
    await waitForCondition(
      () =>
        docB.visibleText(textIdHex) === "Alpha" &&
        syncA.getSnapshot().ackedChangeIdsHex.includes(offlineCommit.changeIdHex),
      5000,
      "initial Alpha sync A -> B",
    );

    // Track selection at end of "Alpha" in docA while docB authors concurrent edit
    docA.setTrackedSelectionScalar(textIdHex, { startScalar: 5, endScalar: 5 }, "forward");
    const commitB = docB.insertText(textIdHex, 5, " + Beta");
    // Local commit on docB returns synchronously before relay Ack
    assert.equal(docB.visibleText(textIdHex), "Alpha + Beta");

    // Exchange PresenceUpdate frames
    const presencePayload = new TextEncoder().encode("caret:12");
    syncB.sendPresence(presencePayload);

    await waitForCondition(
      () =>
        docA.visibleText(textIdHex) === "Alpha + Beta" &&
        docA.stateHashHex() === docB.stateHashHex() &&
        syncB.getSnapshot().ackedChangeIdsHex.includes(commitB.changeIdHex) &&
        syncA.getSnapshot().peerPresence[idHex(0xc2)] !== undefined,
      5000,
      "bidirectional convergence and presence fanout",
    );

    assert.equal(docA.visibleText(textIdHex), "Alpha + Beta");
    assert.equal(docB.visibleText(textIdHex), "Alpha + Beta");
    assert.equal(docA.stateHashHex(), docB.stateHashHex());
    assert.deepEqual(
      Array.from(syncA.getSnapshot().peerPresence[idHex(0xc2)]!),
      Array.from(presencePayload),
    );
  } finally {
    syncA.dispose();
    syncB.dispose();
    docA.free();
    docB.free();
    await relay.close();
  }
});

test("live arcanine-relay rejects a mismatched official registry or a missing executable tuple with typed Nack and Close frames", async () => {
  const documentIdHex = idHex(0xd1);
  const scopeIdHex = idHex(0xd2);
  const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);
  const runtime = ArcaRuntime.create({
    documentIdHex,
    scopeIdHex,
    actorIdHex: idHex(0xd3),
  });

  try {
    const officialSha = runtime.officialRegistrySha256Hex();
    const executedProfiles = runtime.stateProfiles();

    // 1. ClientHello attesting an official registry the relay does not pin.
    const mismatchSha = "00".repeat(32);
    const mismatchHello = createClientHelloFrame({
      sessionIdHex: idHex(0xd4),
      documentIdHex,
      scopeIdHex,
      requestId: 3,
      officialRegistrySha256Hex: mismatchSha,
      stateProfiles: executedProfiles,
    });
    const [mismatchNack, mismatchClose] = await exchangeRawRelayFrames(
      relay.url,
      mismatchHello,
      2,
    );
    assert.equal(mismatchNack!.frameType, ArcaWireFrameType.Nack);
    assert.equal(mismatchNack!.sessionIdHex, idHex(0xd4));
    assert.equal(mismatchNack!.requestId, 3);
    assert.ok(mismatchNack!.payload.kind === "nack");
    assert.equal(mismatchNack!.payload.code, "ComponentRegistryMismatch");
    assert.equal(mismatchNack!.payload.artifact, null);
    assert.deepEqual(mismatchNack!.payload.offeredVersions, []);
    assert.deepEqual(mismatchNack!.payload.supportedVersions, []);
    assert.deepEqual(mismatchNack!.payload.requiredStateProfiles, []);
    assert.equal(mismatchNack!.payload.requiredOfficialRegistrySha256Hex, officialSha);
    assert.equal(mismatchClose!.payload.kind, "close");

    // 2. ClientHello that does not offer the executable snapshot-blob version.
    const currentHello = createClientHelloFrame({
      sessionIdHex: idHex(0xd5),
      documentIdHex,
      scopeIdHex,
      requestId: 4,
      officialRegistrySha256Hex: officialSha,
      stateProfiles: executedProfiles,
    });
    assert.ok(currentHello.payload.kind === "clientHello");
    const tupleHello: ArcaWireFrame = {
      ...currentHello,
      payload: { ...currentHello.payload, snapshotBlobVersions: [3] },
    };
    const [tupleNack, tupleClose] = await exchangeRawRelayFrames(
      relay.url,
      tupleHello,
      2,
    );
    assert.equal(tupleNack!.requestId, 4);
    assert.ok(tupleNack!.payload.kind === "nack");
    assert.equal(tupleNack!.payload.code, "UnsupportedArtifactVersion");
    assert.equal(tupleNack!.payload.artifact, ArcaArtifactKind.SnapshotBlob);
    assert.deepEqual(tupleNack!.payload.offeredVersions, [3]);
    assert.deepEqual(tupleNack!.payload.supportedVersions, [
      SNAPSHOT_BLOB_VERSION,
    ]);
    assert.deepEqual(tupleNack!.payload.requiredStateProfiles, []);
    assert.equal(tupleNack!.payload.requiredOfficialRegistrySha256Hex, null);
    assert.equal(tupleClose!.payload.kind, "close");

    // 3. The relay accepts the current ClientHello and answers with a
    //    ServerHello that passes client-side validation (H5).
    const [serverHello] = await exchangeRawRelayFrames(
      relay.url,
      currentHello,
      1,
    );
    validateServerHello(serverHello!, currentHello);
    assert.ok(serverHello!.payload.kind === "serverHello");
    assert.equal(serverHello!.payload.officialRegistrySha256Hex, officialSha);
    // Rule H5: the ServerHello carries the profiles of the room's registry, which the
    // server-hello-v4 golden pins. They are a subset of the executed set that the ClientHello
    // advertises (rule H1).
    const goldenRoomHello = decodeWireFrame(
      hexToBytes(
        loadBlockKernelGoldens().frames.find((item) => item.id === "server-hello-v4")!
          .canonical_cbor_hex,
      ),
    );
    assert.ok(goldenRoomHello.payload.kind === "serverHello");
    assert.deepEqual(
      serverHello!.payload.stateProfiles,
      goldenRoomHello.payload.stateProfiles,
    );
    assert.ok(
      serverHello!.payload.stateProfiles.every((profile) =>
        executedProfiles.includes(profile),
      ),
    );
    assert.equal(serverHello!.payload.stateHashHex, runtime.stateHashHex());
  } finally {
    runtime.free();
    await relay.close();
  }
});

/**
 * Opens a raw WebSocket to the relay, sends `hello`, and resolves with the
 * first `count` decoded frames the relay sends back.
 */
function exchangeRawRelayFrames(
  url: string,
  hello: ArcaWireFrame,
  count: number,
): Promise<ArcaWireFrame[]> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(url);
    socket.binaryType = "arraybuffer";
    const frames: ArcaWireFrame[] = [];
    let settled = false;
    const finish = (error: Error | null): void => {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timer);
      socket.close();
      if (error) {
        reject(error);
      } else {
        resolve(frames);
      }
    };
    const timer = setTimeout(
      () => finish(new Error(`Timed out waiting for ${count} relay frames`)),
      5000,
    );
    socket.addEventListener("open", () => {
      socket.send(new Uint8Array(encodeWireFrame(hello)));
    });
    socket.addEventListener("message", (event) => {
      try {
        frames.push(decodeWireFrame(new Uint8Array(event.data as ArrayBuffer)));
      } catch (error) {
        finish(error instanceof Error ? error : new Error(String(error)));
        return;
      }
      if (frames.length === count) {
        finish(null);
      }
    });
    socket.addEventListener("error", () => {
      finish(new Error("relay WebSocket transport error"));
    });
    socket.addEventListener("close", () => {
      finish(
        new Error(`relay closed the socket after ${frames.length} of ${count} frames`),
      );
    });
  });
}

async function waitForCondition(
  predicate: () => boolean,
  timeoutMs: number,
  description: string,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) {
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

/** In-memory WebSocket standing in for the relay, driven by the test. */
class FakeRelaySocket {
  binaryType = "arraybuffer";
  readyState = 0;
  readonly sent: ArcaWireFrame[] = [];
  private readonly listeners = new Map<string, Set<(event: unknown) => void>>();

  send(data: Uint8Array | ArrayBuffer): void {
    this.sent.push(
      decodeWireFrame(data instanceof Uint8Array ? data : new Uint8Array(data)),
    );
  }

  close(): void {
    this.readyState = 3;
    this.emit("close", {});
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.get(type)?.delete(listener);
  }

  open(): void {
    this.readyState = 1;
    this.emit("open", {});
  }

  frame(index: number): ArcaWireFrame {
    const frame = this.sent[index];
    assert.ok(frame, `no frame was sent at index ${index}`);
    return frame;
  }

  async deliver(frame: ArcaWireFrame): Promise<void> {
    this.emit("message", { data: encodeWireFrame(frame) });
    await new Promise((resolve) => setImmediate(resolve));
  }

  async deliverRaw(bytes: Uint8Array): Promise<void> {
    this.emit("message", { data: bytes });
    await new Promise((resolve) => setImmediate(resolve));
  }

  private emit(type: string, event: unknown): void {
    for (const listener of [...(this.listeners.get(type) ?? [])]) {
      listener(event);
    }
  }
}

function relayReply(
  request: ArcaWireFrame,
  payload: ArcaWireFrame["payload"],
): ArcaWireFrame {
  const frameType =
    payload.kind === "serverHello"
      ? ArcaWireFrameType.ServerHello
      : payload.kind === "ack"
        ? ArcaWireFrameType.Ack
        : ArcaWireFrameType.Nack;
  return { ...request, frameType, payload, checksum: null };
}

function nackPayload(code: string, diagnostic = ""): ArcaWireFrame["payload"] {
  return {
    kind: "nack",
    code,
    diagnostic,
    artifact: null,
    offeredVersions: [],
    supportedVersions: [],
    requiredStateProfiles: [],
    requiredOfficialRegistrySha256Hex: null,
  };
}

async function connectToFakeRelay(
  document: ArcaDocumentSession,
  socket: FakeRelaySocket,
  extra: Record<string, unknown> = {},
): Promise<ArcaRelaySyncSession> {
  const sync = new ArcaRelaySyncSession({
    sessionIdHex: idHex(0xd1),
    document,
    webSocketFactory: () => socket,
    ...extra,
  });
  const connected = sync.connect("ws://fake-relay");
  // A device lease is acquired asynchronously before the socket opens.
  await new Promise((resolve) => setImmediate(resolve));
  socket.open();
  const hello = socket.frame(0);
  await socket.deliver(relayReply(hello, fakeServerHelloPayload(document)));
  await connected;
  return sync;
}

test("SPEC-007 transient Nack keeps the rejected batch and its dependents in causal order", async () => {
  const document = ArcaDocumentSession.create({
    documentIdHex: idHex(0xd2),
    scopeIdHex: idHex(0xd3),
    actorIdHex: idHex(0xd4),
  });
  const socket = new FakeRelaySocket();
  const scheduled: { retry: () => void; delayMs: number }[] = [];
  const sync = await connectToFakeRelay(document, socket, {
    typingDelivery: "letter",
    retryScheduler: (retry: () => void, delayMs: number) => {
      scheduled.push({ retry, delayMs });
      return () => undefined;
    },
    transientRetryBaseDelayMs: 10,
    transientRetryMaxDelayMs: 25,
  });
  // The first local change creates the root text (ADR-0022 decision 2.3, RT1) and the second
  // writes it, so the two changes are the two batches that the Nacks refuse.
  const textIdHex = document.createRootText().created[0]!.idHex;
  document.insertText(textIdHex, 0, "a");
  const first = socket.frame(1);
  const second = socket.frame(2);
  assert.ok(first.payload.kind === "changeBatch");
  assert.ok(second.payload.kind === "changeBatch");
  const expectedOrder = [...first.payload.changes, ...second.payload.changes];

  await socket.deliver(relayReply(first, nackPayload("BlockingCapacityExhausted")));
  await socket.deliver(relayReply(second, nackPayload("PendingDependencies")));

  assert.equal(sync.getSnapshot().status, "connected");
  assert.equal(sync.getSnapshot().inFlightRequestCount, 0);
  assert.equal(document.pendingOutboundChangeCount(), 2);
  // The stale PendingDependencies Nack schedules nothing, and a local commit
  // during the backoff does not jump the queue.
  assert.equal(scheduled.length, 1);
  assert.equal(scheduled[0]?.delayMs, 10);
  const sentBeforeRetry = socket.sent.length;
  document.insertText(textIdHex, 1, "c");
  assert.equal(socket.sent.length, sentBeforeRetry);

  scheduled[0]?.retry();
  const resent = socket.frame(sentBeforeRetry);
  assert.ok(resent.payload.kind === "changeBatch");
  assert.equal(resent.payload.changes.length, 3);
  assert.deepEqual(resent.payload.changes.slice(0, 2), expectedOrder);

  await socket.deliver(relayReply(resent, nackPayload("ProviderUnavailable")));
  assert.equal(scheduled[1]?.delayMs, 20);
  scheduled[1]?.retry();
  const third = socket.frame(socket.sent.length - 1);
  await socket.deliver(relayReply(third, nackPayload("AllocationFailed")));
  assert.equal(scheduled[2]?.delayMs, 25);
  scheduled[2]?.retry();
  const accepted = socket.frame(socket.sent.length - 1);
  await socket.deliver(
    relayReply(accepted, { kind: "ack", durableIdsHex: [], existingIdsHex: [] }),
  );
  assert.equal(document.pendingOutboundChangeCount(), 0);
  assert.equal(sync.getSnapshot().inFlightRequestCount, 0);
  document.insertText(textIdHex, 2, "d");
  const next = socket.frame(socket.sent.length - 1);
  await socket.deliver(relayReply(next, nackPayload("BlockingCapacityExhausted")));
  assert.equal(scheduled[3]?.delayMs, 10, "an Ack resets the backoff");
  sync.dispose();
});

describe("typingDelivery", () => {
  async function openTypist(
    t: TestContext,
    extra: Record<string, unknown> = {},
  ): Promise<{
    readonly document: ArcaDocumentSession;
    readonly socket: FakeRelaySocket;
    readonly sync: ArcaRelaySyncSession;
    readonly type: (text: string) => void;
    /** What the relay received since the text was created: change counts, or the kind of any other frame. */
    readonly received: () => readonly (number | string)[];
  }> {
    const document = ArcaDocumentSession.create({
      documentIdHex: idHex(0xe1),
      scopeIdHex: idHex(0xe2),
      actorIdHex: idHex(0xe3),
    });
    const socket = new FakeRelaySocket();
    const sync = await connectToFakeRelay(document, socket, extra);
    const textIdHex = document.createRootText().created[0]!.idHex;
    const start = socket.sent.length;
    t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
    t.after(() => sync.dispose());
    return {
      document,
      socket,
      sync,
      type: (text) => {
        for (const letter of text) {
          document.insertText(
            textIdHex,
            [...document.visibleText(textIdHex)].length,
            letter,
          );
        }
      },
      received: () =>
        socket.sent
          .slice(start)
          .map(({ payload }) =>
            payload.kind === "changeBatch" ? payload.changes.length : payload.kind,
          ),
    };
  }

  test("sends one batch per word by default", async (t) => {
    const { type, received } = await openTypist(t);
    type("hola");
    assert.deepEqual(received(), []);
    type(" ");
    assert.deepEqual(received(), [5]);
    type("mundo,");
    assert.deepEqual(received(), [5, 6]);
  });

  test("sends every letter when the host asks for it", async (t) => {
    const { type, received } = await openTypist(t, { typingDelivery: "letter" });
    type("hola");
    assert.deepEqual(received(), [1, 1, 1, 1]);
  });

  test("sends an unfinished word after a pause", async (t) => {
    const { type, received } = await openTypist(t);
    type("ho");
    t.mock.timers.tick(399);
    assert.deepEqual(received(), []);
    t.mock.timers.tick(1);
    assert.deepEqual(received(), [2]);
  });

  test("does not hold text longer than one second while typing continues", async (t) => {
    const { type, received } = await openTypist(t);
    for (let elapsed = 0; elapsed < 1000; elapsed += 200) {
      type("a");
      t.mock.timers.tick(200);
    }
    assert.deepEqual(received(), [5]);
  });

  test("sends any other edit at once, after the text typed before it", async (t) => {
    const { document, type, socket, received } = await openTypist(t);
    type("ho");
    const typed = document.drainOutboundChanges();
    document.requeueOutboundChanges(typed);
    document.createParagraph(0);
    assert.deepEqual(received(), [3]);
    const { payload } = socket.frame(socket.sent.length - 1);
    assert.ok(payload.kind === "changeBatch");
    assert.deepEqual(payload.changes.slice(0, 2), typed);
  });

  test("sends undo at once", async (t) => {
    const { document, type, received } = await openTypist(t);
    type("ho");
    document.undoSession();
    assert.deepEqual(received(), [3]);
  });

  test("sends the unfinished word before disconnecting", async (t) => {
    const { sync, type, received } = await openTypist(t);
    type("ho");
    sync.disconnect();
    assert.deepEqual(received(), [2, "close"]);
    t.mock.timers.tick(5000);
    assert.deepEqual(received(), [2, "close"]);
  });

  test("sends the unfinished word before disconnecting with an asynchronous device-lease store", async (t) => {
    const memory = createMemoryDeviceActorStorage();
    const { sync, type, received } = await openTypist(t, {
      deviceActor: {
        storage: {
          get: (key: string) => memory.get(key),
          set: async (key: string, value: string) => memory.set(key, value),
          delete: (key: string) => memory.delete(key),
        },
        lock: createMemoryDeviceActorLock(),
      },
    });
    await new Promise((resolve) => setImmediate(resolve));
    const before = received().length;
    type("ho");
    await new Promise((resolve) => setImmediate(resolve));
    sync.disconnect();
    assert.deepEqual(received().slice(before), [2, "close"]);
  });

  test("sends the unfinished word when the browser hides or closes the page", async (t) => {
    const page = Object.assign(new EventTarget(), { visibilityState: "visible" });
    const frame = new EventTarget();
    for (const [name, value] of [["document", page], ["window", frame]] as const) {
      Object.defineProperty(globalThis, name, { value, configurable: true });
      t.after(() => Reflect.deleteProperty(globalThis, name));
    }
    const { type, received } = await openTypist(t);
    type("ho");
    page.visibilityState = "hidden";
    page.dispatchEvent(new Event("visibilitychange"));
    assert.deepEqual(received(), [2]);
    type("la");
    frame.dispatchEvent(new Event("pagehide"));
    assert.deepEqual(received(), [2, 2]);
  });

  test("sends presence after the text that its anchors may name, keeping only the latest", async (t) => {
    const { sync, type, socket, received } = await openTypist(t);
    type("ho");
    sync.sendPresence(new Uint8Array([1]));
    sync.sendPresence(new Uint8Array([2]));
    assert.deepEqual(received(), []);
    type(" ");
    assert.deepEqual(received(), [3, "presenceUpdate"]);
    const { payload } = socket.frame(socket.sent.length - 1);
    assert.ok(payload.kind === "presenceUpdate");
    assert.deepEqual([...payload.body], [2]);
  });

  test("sends the unfinished word before a checkpoint request", async (t) => {
    const { sync, type, received } = await openTypist(t);
    type("ho");
    const checkpoint = sync.createCheckpoint("v1");
    checkpoint.catch(() => {});
    assert.deepEqual(received(), [2, "checkpointRequest"]);
  });

  test("keeps text typed earlier out of an explicit atomic hold", async (t) => {
    const { document, sync, type, received } = await openTypist(t);
    type("ho");
    const release = sync.holdOutboundFlush();
    assert.deepEqual(received(), [2]);
    document.createParagraph(0);
    document.createParagraph(1);
    release();
    assert.deepEqual(received(), [2, 2]);
  });
});

test("SPEC-007 terminal Nack keeps every batch, stops sending and fails the session", async () => {
  const document = ArcaDocumentSession.create({
    documentIdHex: idHex(0xd6),
    scopeIdHex: idHex(0xd7),
    actorIdHex: idHex(0xd8),
  });
  const socket = new FakeRelaySocket();
  const sync = await connectToFakeRelay(document, socket);
  // The first local change creates the root text (ADR-0022 decision 2.3, RT1), the second writes it.
  const textIdHex = document.createRootText().created[0]!.idHex;
  document.insertText(textIdHex, 0, "a");
  const first = socket.frame(1);

  await socket.deliver(relayReply(first, nackPayload("Rejected")));

  assert.equal(sync.getSnapshot().status, "failed");
  assert.equal(sync.getSnapshot().lastError, "Rejected: ");
  assert.equal(document.pendingOutboundChangeCount(), 2);
  const sentBefore = socket.sent.length;
  document.insertText(textIdHex, 1, "c");
  assert.equal(socket.sent.length, sentBefore);
  assert.equal(document.pendingOutboundChangeCount(), 3);
  sync.dispose();
});

test("ADR-0022 rule B-3: a budget refusal Nack LimitExceeded is terminal and keeps every batch", async () => {
  // The relay refuses a batch that would push its room past a budget with LimitExceeded and a
  // diagnostic that names the budget. The refusal is relay policy: resubmitting the same bytes cannot
  // succeed, so the code is terminal like every code that is not in the transient set. The client
  // path that resynchronizes from the room is RM5 (rule B-5).
  for (const name of [
    "live-components",
    "tombstoned-components",
    "component-definitions",
    "snapshot-values",
    "max_snapshot_bytes",
  ]) {
    assert.equal(
      isTransientNackCode("LimitExceeded"),
      false,
      `LimitExceeded for ${name} is not a transient code`,
    );
  }
  assert.equal(isTransientNackCode("DefinitionKeyConflict"), false);
  const document = ArcaDocumentSession.create({
    documentIdHex: idHex(0xd9),
    scopeIdHex: idHex(0xda),
    actorIdHex: idHex(0xdb),
  });
  const socket = new FakeRelaySocket();
  const sync = await connectToFakeRelay(document, socket);
  const textIdHex = document.createRootText().created[0]!.idHex;
  document.insertText(textIdHex, 0, "a");
  const first = socket.frame(1);

  const diagnostic = "limit=live-components;actual=3;maximum=2";
  await socket.deliver(relayReply(first, nackPayload("LimitExceeded", diagnostic)));

  assert.equal(sync.getSnapshot().status, "failed");
  assert.equal(sync.getSnapshot().lastError, `LimitExceeded: ${diagnostic}`);
  assert.equal(document.pendingOutboundChangeCount(), 2, "the refused batch is kept");
  const sentBefore = socket.sent.length;
  document.insertText(textIdHex, 1, "c");
  assert.equal(socket.sent.length, sentBefore, "a failed session sends nothing more");
  assert.equal(document.pendingOutboundChangeCount(), 3);
  sync.dispose();
});

type ServerHelloPayload = Extract<
  ArcaWireFrame["payload"],
  { kind: "serverHello" }
>;

function fakeServerHelloPayload(
  document: ArcaDocumentSession,
): ServerHelloPayload {
  return {
    kind: "serverHello",
    maxFrameBytes: 1024 * 1024,
    presence: true,
    changeBodyVersion: 2,
    canonicalStateEpoch: 4,
    snapshotBlobVersion: 4,
    stateHashHex: document.stateHashHex(),
    officialRegistrySha256Hex: document.officialRegistrySha256Hex(),
    stateProfiles: document.stateProfiles(),
  };
}

test("H5: the client rejects a ServerHello with another official registry or a state profile it does not execute", async () => {
  const cases: readonly {
    readonly label: string;
    readonly code: string;
    readonly mutate: (payload: ServerHelloPayload) => ServerHelloPayload;
  }[] = [
    {
      label: "official registry",
      code: "ComponentRegistryMismatch",
      mutate: (payload) => ({
        ...payload,
        officialRegistrySha256Hex: "11".repeat(32),
      }),
    },
    {
      label: "state profile",
      code: "UnsupportedStateProfile",
      mutate: (payload) => ({
        ...payload,
        stateProfiles: ["unknown.profile"],
      }),
    },
  ];
  for (const { label, code, mutate } of cases) {
    const document = ArcaDocumentSession.create({
      documentIdHex: idHex(0xe1),
      scopeIdHex: idHex(0xe2),
      actorIdHex: idHex(0xe3),
    });
    const socket = new FakeRelaySocket();
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xe4),
      document,
      webSocketFactory: () => socket,
    });
    // The rejection is observed before the frame is delivered, so that no
    // handshake promise is left unhandled while the frame is in flight.
    const outcome = sync.connect("ws://fake-relay").then(
      () => null,
      (error: unknown) => error,
    );
    socket.open();
    const hello = socket.frame(0);
    await socket.deliver(
      relayReply(hello, mutate(fakeServerHelloPayload(document))),
    );
    const error = await outcome;
    assert.ok(isArcaError(error) && error.code === code, label);
    assert.equal(sync.getSnapshot().status, "failed", label);
    document.createRootText();
    assert.equal(socket.sent.length, 1, `${label}: no ChangeBatch after a failed handshake`);
    sync.dispose();
  }
});

test("handshake_nack_surfaces_a_typed_error_with_structured_fields", async () => {
  // A relay Nack during the handshake is a typed error that carries the structured
  // Nack fields (SPEC-007 and ADR-0022 decision 7), as the Swift connector does.
  const cases: readonly {
    readonly code: string;
    readonly payload: ArcaWireFrame["payload"];
    readonly requiredOfficialRegistrySha256Hex: string | null;
    readonly requiredStateProfiles: readonly string[];
  }[] = [
    {
      code: "ComponentRegistryMismatch",
      payload: {
        kind: "nack",
        code: "ComponentRegistryMismatch",
        diagnostic: "official registry differs",
        artifact: null,
        offeredVersions: [],
        supportedVersions: [],
        requiredStateProfiles: [],
        requiredOfficialRegistrySha256Hex: "11".repeat(32),
      },
      requiredOfficialRegistrySha256Hex: "11".repeat(32),
      requiredStateProfiles: [],
    },
    {
      code: "UnsupportedStateProfile",
      payload: {
        kind: "nack",
        code: "UnsupportedStateProfile",
        diagnostic: "room profile is not executed",
        artifact: null,
        offeredVersions: [],
        supportedVersions: [],
        requiredStateProfiles: ["com.example.kanban"],
        requiredOfficialRegistrySha256Hex: null,
      },
      requiredOfficialRegistrySha256Hex: null,
      requiredStateProfiles: ["com.example.kanban"],
    },
  ];
  for (const testCase of cases) {
    const document = ArcaDocumentSession.create({
      documentIdHex: idHex(0xf1),
      scopeIdHex: idHex(0xf2),
      actorIdHex: idHex(0xf3),
    });
    const socket = new FakeRelaySocket();
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xf4),
      document,
      webSocketFactory: () => socket,
    });
    const outcome = sync.connect("ws://fake-relay").then(
      () => null,
      (error: unknown) => error,
    );
    socket.open();
    const hello = socket.frame(0);
    await socket.deliver(relayReply(hello, testCase.payload));
    const error = await outcome;
    assert.ok(isArcaError(error), testCase.code);
    assert.equal(error.code, testCase.code, testCase.code);
    const structured = (
      error as {
        readonly nack?: {
          readonly code?: unknown;
          readonly requiredOfficialRegistrySha256Hex?: unknown;
          readonly requiredStateProfiles?: unknown;
        };
      }
    ).nack;
    assert.equal(structured?.code, testCase.code, `${testCase.code}: nack code`);
    assert.equal(
      structured?.requiredOfficialRegistrySha256Hex,
      testCase.requiredOfficialRegistrySha256Hex,
      `${testCase.code}: required official registry`,
    );
    assert.deepEqual(
      structured?.requiredStateProfiles,
      testCase.requiredStateProfiles,
      `${testCase.code}: required state profiles`,
    );
    assert.equal(sync.getSnapshot().status, "failed", testCase.code);
    assert.ok(
      sync.getSnapshot().lastError?.includes(testCase.code),
      `${testCase.code}: the failure reason names the code`,
    );
    sync.dispose();
  }
});

test("H6: a change batch whose operation 131 names an unexecuted state profile fails the session and is not admitted", async () => {
  // The vector change targets the zero document and scope (RM4.4 run 7).
  const document = ArcaDocumentSession.create({
    documentIdHex: "00".repeat(16),
    scopeIdHex: "00".repeat(16),
    actorIdHex: idHex(0xe8),
  });
  const socket = new FakeRelaySocket();
  const sync = await connectToFakeRelay(document, socket);
  const stateBefore = document.stateHashHex();
  const sentBefore = socket.sent.length;
  await socket.deliver(
    createChangeBatchFrame({
      sessionIdHex: sync.sessionIdHex,
      documentIdHex: sync.documentIdHex,
      scopeIdHex: sync.scopeIdHex,
      requestId: 1,
      changes: [loadContractRejectionBytes("unsupported-profile-131")],
    }),
  );

  const snapshot = sync.getSnapshot();
  assert.equal(snapshot.status, "failed");
  assert.ok(
    snapshot.lastError?.startsWith("UnsupportedStateProfile"),
    snapshot.lastError ?? "no lastError",
  );
  assert.equal(socket.frame(sentBefore).payload.kind, "close");
  assert.equal(document.stateHashHex(), stateBefore, "the refused change is not admitted");
  document.createRootText();
  assert.equal(socket.sent.length, sentBefore + 1, "a failed session sends nothing more");
  sync.dispose();
});

test("undoLastLocalChange keeps the undo entry when the undo fails", () => {
  const document = ArcaDocumentSession.create({
    documentIdHex: idHex(0xda),
    scopeIdHex: idHex(0xdb),
    actorIdHex: idHex(0xdc),
  });
  const { textIdHex } = createRootText(document);
  document.insertText(textIdHex, 0, "x");
  assert.equal(document.canUndoLocal(), true);
  document.free();
  assert.throws(() => document.undoLastLocalChange());
  assert.equal(document.canUndoLocal(), true);
});

test("RM4.7 T2 inline atoms: the sugar inserts the four kinds as host command 16 and reports TextInserted then InlineChanged", async () => {
  const wasmBytes = new Uint8Array(readFileSync(WEB_WASM_BIN_PATH));
  const goldens = JSON.parse(
    readFileSync(
      join(__dirname, "../../../tests/conformance/vectors/host-command-goldens.json"),
      "utf8",
    ),
  ) as { commands: Array<{ id: string; canonical_cbor_hex: string }> };
  const golden = (id: string): string =>
    goldens.commands.find((entry) => entry.id === id)!.canonical_cbor_hex;
  const textMap = (entries: ReadonlyArray<readonly [string, string]>): CborValue =>
    Cbor.map(entries.map(([key, value]) => [Cbor.text(key), Cbor.text(value)] as const));

  // The builder reproduces the golden commands of tag 16 for the same arguments.
  assert.equal(
    bytesToHex(
      encodeHostStep({
        kind: "insertInline",
        textIdHex: "11".repeat(16),
        scalarIndex: 6,
        inlineKind: "core.mention",
        value: textMap([
          ["ref", "user:1"],
          ["label", "Ada"],
        ]),
      }),
    ),
    golden("insert-inline"),
  );
  assert.equal(
    bytesToHex(
      encodeHostStep({
        kind: "insertInline",
        textIdHex: "11".repeat(16),
        scalarIndex: 0,
        inlineKind: "core.inline-equation",
        value: textMap([["tex", "E = mc^2"]]),
      }),
    ),
    golden("insert-inline-equation"),
  );

  const inlineChanged = (textIdHex: string, start: number): unknown => ({
    kind: "InlineChanged",
    kindTag: 4,
    textIdHex,
    range: { start, len: 1 },
  });
  const textInserted = (textIdHex: string, start: number): unknown => ({
    kind: "TextInserted",
    kindTag: 0,
    textIdHex,
    range: { start, len: 1 },
    text: "\uFFFC",
  });

  const runtime = ArcaRuntime.create(runtimeIds(0x71, 0x72, 0x73));
  const remote = ArcaRuntime.create(runtimeIds(0x71, 0x72, 0x74));
  try {
    const { textIdHex, commit: created } = createRootText(runtime);
    remote.applyChange(created.outboundChange);
    const typed = runtime.insertText(textIdHex, 0, "ab");
    remote.applyChange(typed.outboundChange);

    // The mention: two patches in order, and the visible text holds one U+FFFC at the gap.
    const mention = runtime.insertMention(textIdHex, 1, "user:1", "Ada");
    assert.deepEqual(mention.patches, [textInserted(textIdHex, 1), inlineChanged(textIdHex, 1)]);
    assert.equal(runtime.visibleText(textIdHex), "a\uFFFCb");
    // The change goes to a replica, which reports the same two patches and shows the same text.
    const applied = remote.applyChange(mention.outboundChange);
    assert.deepEqual(applied.patches, mention.patches);
    assert.equal(remote.visibleText(textIdHex), "a\uFFFCb");
    assert.equal(remote.stateHashHex(), runtime.stateHashHex());

    // The other three kinds, through their sugar, each as one atom.
    const date = runtime.insertDate(textIdHex, 0, "2026-11-13");
    assert.deepEqual(date.patches, [textInserted(textIdHex, 0), inlineChanged(textIdHex, 0)]);
    const equation = runtime.insertInlineEquation(textIdHex, 4, "E = mc^2");
    assert.deepEqual(equation.patches, [textInserted(textIdHex, 4), inlineChanged(textIdHex, 4)]);
    const footnote = runtime.insertFootnoteReference(textIdHex, 2, "fn-1");
    assert.deepEqual(footnote.patches, [textInserted(textIdHex, 2), inlineChanged(textIdHex, 2)]);
    assert.equal(runtime.visibleText(textIdHex), "\uFFFCa\uFFFC\uFFFCb\uFFFC");
    // The generic call with a value built from the CBOR helpers.
    const generic = runtime.insertInline(
      textIdHex,
      5,
      "core.mention",
      textMap([["ref", "user:2"]]),
    );
    assert.deepEqual(generic.patches, [textInserted(textIdHex, 5), inlineChanged(textIdHex, 5)]);

    // A deletion that covers an atom reports it before the removal.
    const removed = runtime.deleteText(textIdHex, 0, 1);
    assert.deepEqual(removed.patches, [
      inlineChanged(textIdHex, 0),
      { kind: "TextDeleted", kindTag: 1, textIdHex, range: { start: 0, len: 1 } },
    ]);

    // A typed U+FFFC is ordinary text: no InlineChanged.
    const typedAtom = runtime.insertText(textIdHex, 0, "\uFFFC");
    assert.deepEqual(typedAtom.patches, [textInserted(textIdHex, 0)]);

    // The kind and the value are checked: the class of every text catalog failure is InvalidRange.
    const invalidRange = (error: unknown) => isArcaError(error) && error.code === "InvalidRange";
    assert.throws(() => runtime.insertMention(textIdHex, 1, ""), invalidRange);
    assert.throws(() => runtime.insertFootnoteReference(textIdHex, 1, "a b"), invalidRange);
    assert.throws(() => runtime.insertDate(textIdHex, 1, ""), invalidRange);
    assert.throws(
      () => runtime.insertInline(textIdHex, 1, "core.link" as never, textMap([["ref", "u"]])),
      invalidRange,
    );
    assert.throws(() => runtime.insertMention(textIdHex, 999, "user:1"), invalidRange);

    // The closed decoder of the connector refuses what the runtime refuses.
    assert.throws(
      () =>
        decodeHostCommand(
          encodeHostStep({
            kind: "insertInline",
            textIdHex,
            scalarIndex: 0,
            inlineKind: "core.date",
            value: textMap([["ref", "u"]]),
          }),
        ),
      invalidRange,
    );

    // The document session records the commit and undoes the insertion.
    const document = ArcaDocumentSession.create(runtimeIds(0x75, 0x76, 0x77));
    try {
      const root = createRootText(document);
      document.insertText(root.textIdHex, 0, "xy");
      const viaSession = document.insertMention(root.textIdHex, 1, "user:3", "Grace");
      assert.deepEqual(viaSession.patches, [
        textInserted(root.textIdHex, 1),
        inlineChanged(root.textIdHex, 1),
      ]);
      assert.equal(document.visibleText(root.textIdHex), "x\uFFFCy");
      assert.equal(document.insertDate(root.textIdHex, 0, "today").patches.length, 2);
      assert.equal(document.insertInlineEquation(root.textIdHex, 0, "x").patches.length, 2);
      assert.equal(document.insertFootnoteReference(root.textIdHex, 0, "1").patches.length, 2);
      assert.equal(document.visibleText(root.textIdHex).split("\uFFFC").length - 1, 4);
    } finally {
      document.free();
    }

    // The worker runs the same command as a single command and reports the same patches.
    const worker = new ArcaWorkerRuntimeClient();
    try {
      await worker.initSync(wasmBytes);
      await worker.create("inline-rt", runtimeIds(0x71, 0x72, 0x78));
      const root = await worker.executeSingle("inline-rt", { kind: "createRootText" });
      const workerText = root.created[0]!.idHex;
      await worker.insertText("inline-rt", workerText, 0, "ab");
      const viaWorker = await worker.executeSingle("inline-rt", {
        kind: "insertInline",
        textIdHex: workerText,
        scalarIndex: 1,
        inlineKind: "core.mention",
        value: textMap([
          ["ref", "user:1"],
          ["label", "Ada"],
        ]),
      });
      assert.deepEqual(viaWorker.patches, [
        textInserted(workerText, 1),
        inlineChanged(workerText, 1),
      ]);
      assert.equal(await worker.visibleText("inline-rt", workerText), "a\uFFFCb");
    } finally {
      await worker.close();
    }
  } finally {
    remote.free();
    runtime.free();
  }
});

test("RM4.8 comments: a reply and a status write travel as host commands 17 and 18 and report CommentChanged", () => {
  const runtime = ArcaRuntime.create(runtimeIds(0x81, 0x82, 0x83));
  const remote = ArcaRuntime.create(runtimeIds(0x81, 0x82, 0x84));
  try {
    const { textIdHex, commit: created } = createRootText(runtime);
    remote.applyChange(created.outboundChange);
    // The thread covers the first scalar, so the root text holds two scalars before the comment.
    const typed = runtime.insertText(textIdHex, 0, "ab");
    remote.applyChange(typed.outboundChange);

    // The identity of the thread is read from the created list of the commit (ADR-0022 decision 2.1).
    const thread = runtime.createComment(textIdHex, 0, 1, "first", "ana");
    remote.applyChange(thread.outboundChange);
    assert.deepEqual(thread.created.map((identity) => identity.kind), ["comment"]);
    const commentIdHex = thread.created[0]!.idHex;

    // Each write is one change whose only patch is a CommentChanged for the thread.
    const commentChanges = (commit: CommitResult) =>
      commit.patches.map((patch) => [patch.kind, patch.commentIdHex]);
    const reply = runtime.appendComment(commentIdHex, "second", "bob");
    assert.deepEqual(commentChanges(reply), [["CommentChanged", commentIdHex]]);
    remote.applyChange(reply.outboundChange);
    assert.equal(remote.stateHashHex(), runtime.stateHashHex());

    const resolved = runtime.resolveComment(commentIdHex);
    assert.deepEqual(commentChanges(resolved), [["CommentChanged", commentIdHex]]);
    remote.applyChange(resolved.outboundChange);
    assert.equal(remote.stateHashHex(), runtime.stateHashHex());

    const reopened = runtime.reopenComment(commentIdHex);
    assert.deepEqual(commentChanges(reopened), [["CommentChanged", commentIdHex]]);
    remote.applyChange(reopened.outboundChange);
    assert.equal(remote.stateHashHex(), runtime.stateHashHex());

    // The range of the thread is the range it was created with: replies and status do not move it.
    assert.deepEqual(runtime.resolveCommentRange(commentIdHex), { startScalar: 0, endScalar: 1 });

    // An unknown thread and an empty reply are refused with InvalidRange.
    const invalidRange = (error: unknown) => isArcaError(error) && error.code === "InvalidRange";
    assert.throws(() => runtime.appendComment("5a".repeat(16), "x", "bob"), invalidRange);
    assert.throws(() => runtime.setCommentStatus("5a".repeat(16), "resolved"), invalidRange);
    // The status is a closed set: the host command encoder refuses a value outside it.
    assert.throws(() => encodeHostStep(setCommentStatusStep("07".repeat(16), "closed" as never)));
    assert.throws(() => runtime.appendComment(commentIdHex, "", "bob"), invalidRange);
  } finally {
    remote.free();
    runtime.free();
  }
});

test("C3 a host-defined block replays from the recorded host command bytes with identical changes, identities, and hashes", () => {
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
      registry_keys_cbor_hex: string;
      snapshot_blob_hex: string;
      kernel_state_hash: string;
    }>;
  };
  assert.equal(goldens.scenarios.length, 1);
  const zero = "00".repeat(16);
  for (const scenario of goldens.scenarios) {
    const idsOf = (actorIdHex: string): RuntimeIds => ({
      documentIdHex: zero,
      scopeIdHex: zero,
      actorIdHex,
    });
    const author = ArcaRuntime.create(idsOf(scenario.actor_id_hex));
    const ordered = ArcaRuntime.create(idsOf(scenario.replica_actor_id_hex));
    const reversed = ArcaRuntime.create(idsOf(scenario.replica_actor_id_hex));
    const restored = ArcaRuntime.fromSnapshot(
      hexToBytes(scenario.snapshot_blob_hex),
      scenario.replica_actor_id_hex,
    );
    try {
      // The author replays the host command bytes: every commit reports the recorded change,
      // identities, and state.
      const changes: Uint8Array[] = [];
      for (const step of scenario.steps) {
        const what = `${scenario.id}/${step.id}`;
        const commit = author.transactHostCommand(true, hexToBytes(step.host_command_cbor_hex));
        assert.equal(bytesToHex(commit.createdBytes), step.created_identities_cbor_hex, `${what} created`);
        assert.equal(bytesToHex(commit.outboundChange), step.outbound_change_cbor_hex, `${what} change`);
        assert.equal(commit.stateHashHex, step.kernel_state_hash, `${what} state`);
        changes.push(commit.outboundChange);
      }
      assert.equal(bytesToHex(author.snapshot().snapshotBlobBytes), scenario.snapshot_blob_hex);
      // The host definition resolves by its key to the recorded hash.
      assert.equal(
        author.resolveDefinition(scenario.definition_type_id, 1).definitionHashHex,
        scenario.definition_hash_hex,
      );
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
      const runtimes = [
        { who: "author", runtime: author },
        { who: "ordered replica", runtime: ordered },
        { who: "reversed replica", runtime: reversed },
        { who: "restored", runtime: restored },
      ];
      for (const { who, runtime } of runtimes) {
        assert.equal(runtime.stateHashHex(), scenario.kernel_state_hash, `${scenario.id} ${who} state`);
        assert.equal(
          bytesToHex(runtime.registryKeysBytes()),
          scenario.registry_keys_cbor_hex,
          `${scenario.id} ${who} registry keys`,
        );
        for (const text of scenario.texts) {
          assert.equal(runtime.visibleText(text.text_id_hex), text.visible_text, `${scenario.id} ${who} text`);
        }
      }
    } finally {
      author.free();
      ordered.free();
      reversed.free();
      restored.free();
    }
  }
});

test("Step 2 the read surface returns the recorded views and decodes them", () => {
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
      steps: Array<{ id: string; host_command_cbor_hex: string }>;
      texts: Array<{ text_id_hex: string; visible_text: string }>;
      reads: Array<{ id: string; query_cbor_hex: string; view_cbor_hex: string }>;
      snapshot_blob_hex: string;
      kernel_state_hash: string;
    }>;
  };
  const scenario = goldens.scenarios[0]!;
  const zero = "00".repeat(16);
  const author = ArcaRuntime.create({
    documentIdHex: zero,
    scopeIdHex: zero,
    actorIdHex: scenario.actor_id_hex,
  });
  const restored = ArcaRuntime.fromSnapshot(
    hexToBytes(scenario.snapshot_blob_hex),
    scenario.replica_actor_id_hex,
  );
  try {
    for (const step of scenario.steps) {
      author.transactHostCommand(true, hexToBytes(step.host_command_cbor_hex));
    }
    // Every recorded query returns the recorded view bytes, on a runtime that replayed the host
    // commands and on a runtime restored from the snapshot. A read changes nothing.
    assert.equal(scenario.reads.length, 10);
    for (const read of scenario.reads) {
      for (const [who, runtime] of [["author", author], ["restored", restored]] as const) {
        assert.equal(
          bytesToHex(runtime.readBytes(hexToBytes(read.query_cbor_hex))),
          read.view_cbor_hex,
          `${who} read ${read.id}`,
        );
      }
    }
    assert.equal(author.stateHashHex(), scenario.kernel_state_hash);
    assert.equal(restored.stateHashHex(), scenario.kernel_state_hash);

    // The typed reads: the tree, the fields, the texts, and the comment of the scenario.
    const [titleText, noteText] = scenario.texts.map((text) => text.text_id_hex);
    const root = author.readChildren({ kind: "scopeRoot" });
    assert.equal(root.length, 1);
    const cardIdHex = root[0]!;
    const card = author.readComponent(cardIdHex);
    assert.equal(card.componentIdHex, cardIdHex);
    assert.deepEqual(card.definition, {
      typeId: scenario.definition_type_id,
      schemaVersion: 1,
      definitionHashHex: scenario.definition_hash_hex,
    });
    assert.deepEqual(card.lifecycle, { state: "attached", target: { kind: "scopeRoot" }, index: 0 });
    assert.deepEqual([...card.fields.keys()].sort(), ["points", "status", "title"]);
    assert.deepEqual(card.fields.get("status"), {
      kind: "value",
      isSet: true,
      value: { kind: "text", value: "doing" },
    });
    assert.deepEqual(card.fields.get("points"), { kind: "value", isSet: false });
    assert.deepEqual(card.fields.get("title"), { kind: "ownedText", textIdHex: titleText });
    assert.equal(card.slots.length, 1);
    assert.equal(card.slots[0]!.slot, "notes");
    const noteIdHex = card.slots[0]!.childrenIdHex[0]!;
    const notesTarget = { kind: "slot", parentIdHex: cardIdHex, slot: "notes" } as const;
    assert.deepEqual(author.readChildren(notesTarget), [noteIdHex]);
    const note = author.readComponent(noteIdHex);
    assert.equal(note.definition.typeId, "core.paragraph");
    assert.deepEqual(note.lifecycle, { state: "attached", target: notesTarget, index: 0 });
    assert.deepEqual(note.fields.get("line_height"), {
      kind: "value",
      isSet: true,
      value: { kind: "text", value: "1.5" },
    });
    assert.deepEqual(note.fields.get("text_align"), {
      kind: "value",
      isSet: true,
      value: { kind: "text", value: "center" },
    });
    assert.deepEqual(note.fields.get("indent"), { kind: "value", isSet: false });
    assert.deepEqual(note.fields.get("text"), { kind: "ownedText", textIdHex: noteText });
    assert.deepEqual(note.slots, []);

    const title = author.readText(titleText!);
    assert.equal(title.visible, "Ship the editor");
    assert.deepEqual(title.marks, [
      { key: "core.bold", start: 0, end: 4, value: { kind: "bool", value: true } },
    ]);
    assert.deepEqual(title.inlines, []);
    assert.equal(author.readText(noteText!).visible, "First note");

    const commentIds = author.readCommentIds();
    assert.equal(commentIds.length, 1);
    const comment = author.readComment(commentIds[0]!);
    assert.equal(comment.textIdHex, titleText);
    assert.deepEqual([comment.start, comment.end], [5, 8]);
    assert.equal(comment.status, "open");
    assert.equal(comment.messages.length, 1);
    assert.equal(comment.messages[0]!.body, "check the scope");
    assert.equal(comment.messages[0]!.author, "ana");
    assert.equal(comment.messages[0]!.operationId.actorIdHex, scenario.actor_id_hex);
    assert.equal(comment.quotedContext, null);
    assert.equal(comment.createdBy, "ana");
    assert.deepEqual(author.readRootTexts(), []);

    // The typed query encoder builds the recorded query bytes.
    const typed: Record<string, ReadQuery> = {
      "root-children": { kind: "children", target: { kind: "scopeRoot" } },
      card: { kind: "component", componentIdHex: cardIdHex },
      "card-notes": { kind: "children", target: notesTarget },
      note: { kind: "component", componentIdHex: noteIdHex },
      "note-content": {
        kind: "children",
        target: { kind: "slot", parentIdHex: noteIdHex, slot: "content" },
      },
      "title-text": { kind: "text", textIdHex: titleText! },
      "note-text": { kind: "text", textIdHex: noteText! },
      "comment-ids": { kind: "commentIds" },
      comment: { kind: "comment", commentIdHex: commentIds[0]! },
      "root-texts": { kind: "rootTexts" },
    };
    for (const read of scenario.reads) {
      assert.equal(bytesToHex(encodeReadQuery(typed[read.id]!)), read.query_cbor_hex, read.id);
    }
    // The decoders read the recorded bytes without a runtime.
    const byId = new Map(scenario.reads.map((read) => [read.id, hexToBytes(read.view_cbor_hex)]));
    assert.deepEqual(decodeComponentView(byId.get("card")!), card);
    assert.deepEqual(decodeTextView(byId.get("title-text")!), title);
    assert.deepEqual(decodeCommentView(byId.get("comment")!), comment);

    // Refusals: a query outside the grammar, an unknown identity, and a view of another shape.
    const code = (expected: string) => (error: unknown) =>
      isArcaError(error) && error.code === expected;
    assert.throws(() => author.readBytes(Uint8Array.of(0x81, 0x07)), code("Structural"));
    assert.throws(() => author.readComponent("ee".repeat(16)), code("InvalidRange"));
    assert.throws(() => author.readText("ee".repeat(16)), code("InvalidRange"));
    assert.throws(() => author.readComment("ee".repeat(16)), code("InvalidRange"));
    assert.throws(() => encodeReadQuery({ kind: "component", componentIdHex: "ee" }));
    assert.throws(() => decodeComponentView(Uint8Array.of(0x80)), code("Structural"));
    assert.throws(() => decodeTextView(byId.get("card")!), code("Structural"));
    assert.throws(() => decodeCommentView(byId.get("title-text")!), code("Structural"));
  } finally {
    author.free();
    restored.free();
  }
});

test("Step 2 the read coverage scenario returns the recorded views and decodes every field kind", () => {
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
      steps: Array<{ id: string; host_command_cbor_hex: string; outbound_change_cbor_hex: string }>;
      reads: Array<{ id: string; query_cbor_hex: string; view_cbor_hex: string }>;
      snapshot_blob_hex: string;
      kernel_state_hash: string;
    }>;
  };
  assert.equal(goldens.read_scenarios.length, 2);
  const scenario = goldens.read_scenarios[0]!;
  const zero = "00".repeat(16);
  const author = ArcaRuntime.create({
    documentIdHex: zero,
    scopeIdHex: zero,
    actorIdHex: scenario.actor_id_hex,
  });
  const restored = ArcaRuntime.fromSnapshot(
    hexToBytes(scenario.snapshot_blob_hex),
    scenario.replica_actor_id_hex,
  );
  try {
    for (const step of scenario.steps) {
      const commit = author.transactHostCommand(true, hexToBytes(step.host_command_cbor_hex));
      assert.equal(bytesToHex(commit.outboundChange), step.outbound_change_cbor_hex, step.id);
    }
    assert.equal(author.stateHashHex(), scenario.kernel_state_hash);
    assert.equal(scenario.reads.length, 10);
    const view = new Map<string, Uint8Array>();
    for (const read of scenario.reads) {
      for (const [who, runtime] of [["author", author], ["restored", restored]] as const) {
        assert.equal(
          bytesToHex(runtime.readBytes(hexToBytes(read.query_cbor_hex))),
          read.view_cbor_hex,
          `${who} read ${read.id}`,
        );
      }
      view.set(read.id, hexToBytes(read.view_cbor_hex));
    }

    // A root text with an inline atom: the atom is one scalar of the visible text.
    const rootTexts = author.readRootTexts();
    assert.equal(rootTexts.length, 1);
    const text = author.readText(rootTexts[0]!);
    assert.deepEqual(text, decodeTextView(view.get("text")!));
    assert.equal(text.visible, "Hello￼ world");
    assert.equal(text.inlines.length, 1);
    assert.equal(text.inlines[0]!.index, 5);
    assert.equal(text.inlines[0]!.kind, "core.mention");

    // A dataset: an immutable register and a map with its two visible entries.
    const dataset = decodeComponentView(view.get("dataset")!);
    assert.deepEqual(author.readComponent(dataset.componentIdHex), dataset);
    assert.equal(dataset.definition.typeId, "core.dataset");
    assert.deepEqual(dataset.lifecycle, { state: "detached" });
    const cells = dataset.fields.get("cells");
    assert.ok(cells !== undefined && cells.kind === "map");
    assert.equal(cells.entries.size, 2);
    assert.deepEqual(
      [...cells.entries.values()].map((value) => value.kind).sort(),
      ["text", "uint"],
    );
    const columns = dataset.fields.get("columns");
    assert.ok(columns !== undefined && columns.kind === "value" && columns.isSet);

    // A table view: its reference names the dataset.
    const tableView = decodeComponentView(view.get("table-view")!);
    const source = tableView.fields.get("source");
    assert.ok(source !== undefined && source.kind === "reference");
    assert.equal(source.reference.targetComponentIdHex, dataset.componentIdHex);
    assert.equal(source.reference.targetScopeIdHex, zero);

    // Lifecycles: a tombstoned component, a detached one, and a root with no child.
    assert.deepEqual(decodeComponentView(view.get("tombstoned")!).lifecycle, { state: "tombstoned" });
    assert.deepEqual(decodeComponentView(view.get("detached")!).lifecycle, { state: "detached" });
    assert.deepEqual(author.readChildren({ kind: "scopeRoot" }), []);

    // A resolved comment with a reply, in display order, with a text author and a bytes author.
    const comment = decodeCommentView(view.get("comment")!);
    assert.deepEqual(author.readComment(comment.commentIdHex), comment);
    assert.deepEqual(author.readCommentIds(), [comment.commentIdHex]);
    assert.equal(comment.status, "resolved");
    assert.deepEqual([comment.start, comment.end], [0, 5]);
    assert.deepEqual(comment.messages.map((message) => message.body), ["first", "second"]);
    assert.equal(comment.messages[0]!.author, "ana");
    assert.deepEqual(comment.messages[1]!.author, Uint8Array.of(1, 2));
    assert.equal(comment.quotedContext, "Hello");
    assert.equal(decodeScopePolicyView(view.get("scope-policy")!), null);
    assert.equal(author.readScopePolicy(), null);
  } finally {
    author.free();
    restored.free();
  }
});

test("Step 2 review: the CBOR decoder keeps a leading U+FEFF and the whole negative integer range", () => {
  // R1: a text that starts with U+FEFF keeps it, so scalar indices do not shift.
  const withBom = decodeTextView(
    encodeCborValue(
      Cbor.array([
        Cbor.bytes(new Uint8Array(16).fill(0x22)),
        Cbor.text("﻿Hello"),
        Cbor.array([]),
        Cbor.array([]),
      ]),
    ),
  );
  assert.equal(withBom.visible, "﻿Hello");
  assert.equal([...withBom.visible].length, 6);
  // R2: the grammar admits every negative integer of CBOR, down to -2^64.
  for (const value of [-(2n ** 63n), -(2n ** 63n) - 1n, -(2n ** 64n)]) {
    const encoded = encodeCborValue({ kind: "nint", value });
    const decoded = decodeCborRoot(encoded);
    assert.deepEqual(decoded, { kind: "nint", value });
    assert.equal(bytesToHex(encodeCborValue(decoded)), bytesToHex(encoded));
  }
});

test("Step 2 review: the read concurrency scenario replays with a remote actor and decodes its views", () => {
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
      steps: Array<{
        id: string;
        host_command_cbor_hex?: string;
        outbound_change_cbor_hex?: string;
        remote_change_cbor_hex?: string;
        kernel_state_hash: string;
      }>;
      reads: Array<{ id: string; query_cbor_hex: string; view_cbor_hex: string }>;
      snapshot_blob_hex: string;
      kernel_state_hash: string;
    }>;
  };
  const scenario = goldens.read_scenarios.find((entry) => entry.id === "read-concurrency");
  assert.ok(scenario !== undefined);
  const zero = "00".repeat(16);
  const author = ArcaRuntime.create({
    documentIdHex: zero,
    scopeIdHex: zero,
    actorIdHex: scenario.actor_id_hex,
  });
  const restored = ArcaRuntime.fromSnapshot(
    hexToBytes(scenario.snapshot_blob_hex),
    scenario.replica_actor_id_hex,
  );
  try {
    for (const step of scenario.steps) {
      if (step.remote_change_cbor_hex !== undefined) {
        // A change of the remote actor of the scenario: the author applies it.
        author.applyChange(hexToBytes(step.remote_change_cbor_hex));
      } else {
        const commit = author.transactHostCommand(true, hexToBytes(step.host_command_cbor_hex!));
        assert.equal(bytesToHex(commit.outboundChange), step.outbound_change_cbor_hex, step.id);
      }
      assert.equal(author.stateHashHex(), step.kernel_state_hash, step.id);
    }
    assert.equal(author.stateHashHex(), scenario.kernel_state_hash);
    assert.equal(scenario.reads.length, 15);
    const view = new Map<string, Uint8Array>();
    for (const read of scenario.reads) {
      for (const [who, runtime] of [["author", author], ["restored", restored]] as const) {
        assert.equal(
          bytesToHex(runtime.readBytes(hexToBytes(read.query_cbor_hex))),
          read.view_cbor_hex,
          `${who} read ${read.id}`,
        );
      }
      view.set(read.id, hexToBytes(read.view_cbor_hex));
    }

    // A text that starts with U+FEFF keeps it; the deleted inline atom is not listed.
    const bom = decodeTextView(view.get("bom-text")!);
    const scalars = [...bom.visible];
    assert.equal(scalars[0], "﻿");
    assert.equal(scalars.length, 23);
    assert.equal(bom.inlines.length, 1);
    assert.equal(bom.inlines[0]!.index, 6);
    assert.deepEqual(bom.marks.map((mark) => mark.key), ["core.bold", "core.bold", "core.italic"]);
    assert.ok(bom.marks[0]!.start < bom.marks[1]!.start);
    assert.equal(decodeTextView(view.get("empty-text")!).visible, "");
    assert.equal(author.readRootTexts().length, 3);

    // A slot with three children: the index order is the order of attachment.
    const quote = decodeComponentView(view.get("quote")!);
    const contested = decodeComponentView(view.get("contested-paragraph")!);
    const last = decodeComponentView(view.get("last-child")!);
    assert.equal(quote.slots.length, 1);
    assert.equal(quote.slots[0]!.slot, "content");
    assert.deepEqual(quote.slots[0]!.childrenIdHex.length, 3);
    assert.equal(quote.slots[0]!.childrenIdHex[0], contested.componentIdHex);
    assert.equal(quote.slots[0]!.childrenIdHex[2], last.componentIdHex);
    assert.ok(contested.lifecycle.state === "attached" && contested.lifecycle.index === 0);
    assert.ok(last.lifecycle.state === "attached" && last.lifecycle.index === 2);
    assert.deepEqual(decodeComponentView(view.get("detached-child")!).lifecycle, { state: "detached" });
    assert.deepEqual(decodeComponentView(view.get("tombstoned-child")!).lifecycle, { state: "tombstoned" });

    // Concurrent register writes: the candidate of the greater actor wins, and a winning Clear
    // reads as unset.
    assert.deepEqual(contested.fields.get("indent"), {
      kind: "value",
      isSet: true,
      value: { kind: "uint", value: 3n },
    });
    assert.deepEqual(contested.fields.get("text_align"), { kind: "value", isSet: false });

    // A map: canonical key order (shorter keys first), without the cleared key.
    const drawing = decodeComponentView(view.get("drawing")!);
    const elements = drawing.fields.get("elements");
    assert.ok(elements !== undefined && elements.kind === "map");
    assert.deepEqual([...elements.entries.keys()], ["b", "aa", "é"]);
    // A register with an integer below -2^63, a text that starts with U+FEFF, and a deep value.
    const appState = drawing.fields.get("app_state");
    assert.ok(appState !== undefined && appState.kind === "value" && appState.isSet);
    const state = appState.value;
    assert.ok(state.kind === "map");
    const byName = new Map(
      state.value.map(([key, value]) => [key.kind === "text" ? key.value : "", value] as const),
    );
    assert.deepEqual(byName.get("n"), { kind: "nint", value: -(2n ** 63n) - 1n });
    assert.deepEqual(byName.get("bom"), { kind: "text", value: "﻿x" });
    let depth = 0;
    let cursor = byName.get("deep");
    while (cursor !== undefined && cursor.kind === "array" && cursor.value.length === 1) {
      depth += 1;
      cursor = cursor.value[0];
    }
    assert.equal(depth, 40);

    // A thread in display order with a status that two actors wrote concurrently, and a comment
    // on an empty range.
    const thread = decodeCommentView(view.get("thread")!);
    assert.equal(thread.status, "open");
    assert.deepEqual(thread.messages.map((message) => message.body), ["first", "from remote", "third"]);
    const collapsed = decodeCommentView(view.get("collapsed")!);
    assert.equal(collapsed.start, collapsed.end);
    assert.equal(author.readCommentIds().length, 2);
  } finally {
    author.free();
    restored.free();
  }
});

describe("Step 4 thin client & patch codec", () => {
  test("decodePatchListV1 decodes all 13 ADR-0022 kind vectors (including rule P-U Unrecognized for 10 and > 11) and all binary-v1-goldens patch lists", () => {
    const rawBinaryGoldens = JSON.parse(
      readFileSync(
        join(__dirname, "../../../tests/conformance/vectors/binary-v1-goldens.json"),
        "utf8",
      ),
    ) as unknown;

    const collectedHexLists: string[] = [];
    const collectPatchHex = (node: unknown): void => {
      if (Array.isArray(node)) {
        for (const item of node) {
          collectPatchHex(item);
        }
        return;
      }
      if (typeof node === "object" && node !== null) {
        for (const [k, v] of Object.entries(node)) {
          if (
            (k === "patches_cbor_hex" || k.endsWith("_patches_cbor_hex")) &&
            typeof v === "string"
          ) {
            collectedHexLists.push(v);
          } else {
            collectPatchHex(v);
          }
        }
      }
    };
    collectPatchHex(rawBinaryGoldens);
    assert.ok(
      collectedHexLists.length >= 20,
      `expected >= 20 patch lists in binary-v1-goldens.json, found ${collectedHexLists.length}`,
    );

    for (const hex of collectedHexLists) {
      const patches = decodePatchListV1(hexToBytes(hex));
      for (const p of patches) {
        assert.equal(typeof p.kind, "string");
        assert.equal(typeof p.kindTag, "number");
      }
    }

    // Verify exact parity with WASM runtime extractPatch across component + text commits.
    const runtime = ArcaRuntime.create(runtimeIds(0x91, 0x92, 0x93));
    try {
      const heading = runtime.createHeading(2, 0);
      assert.deepEqual(decodePatchListV1(heading.patchesBytes), heading.patches);
      const rootText = runtime.createRootText();
      const textIdHex = rootText.created[0]!.idHex;
      const inserted = runtime.insertText(textIdHex, 0, "Hola");
      assert.deepEqual(decodePatchListV1(inserted.patchesBytes), inserted.patches);
      const marked = runtime.setMark(textIdHex, 0, 4, "core.bold", true, "Expanding");
      assert.deepEqual(decodePatchListV1(marked.patchesBytes), marked.patches);
      const dataset = runtime.createDataset([
        { fieldId: "name", fieldType: "Text" },
        { fieldId: "score", fieldType: "Int" },
      ]);
      assert.deepEqual(decodePatchListV1(dataset.patchesBytes), dataset.patches);
      const dsId = dataset.created[0]!.idHex;
      const tv = runtime.createTableView(dsId);
      assert.deepEqual(decodePatchListV1(tv.patchesBytes), tv.patches);
      const cell = runtime.setDatasetCell(dsId, "r1", "score", 7);
      assert.deepEqual(decodePatchListV1(cell.patchesBytes), cell.patches);
    } finally {
      runtime.free();
    }

    // All 13 ADR-0022 kind vectors from collab-conformance/src/lib.rs:2430-2444 wrapped in 0x81.
    const kindVectors: ReadonlyArray<readonly [string, Patch]> = [
      [
        "8200845001010101010101010101010101010101020565616c706861",
        {
          kind: "TextInserted",
          kindTag: 0,
          textIdHex: "01".repeat(16),
          range: { start: 2, len: 5 },
          text: "alpha",
        },
      ],
      [
        "82018350020202020202020202020202020202020004",
        {
          kind: "TextDeleted",
          kindTag: 1,
          textIdHex: "02".repeat(16),
          range: { start: 0, len: 4 },
        },
      ],
      [
        "82028350030303030303030303030303030303030103",
        {
          kind: "MarksChanged",
          kindTag: 2,
          textIdHex: "03".repeat(16),
          range: { start: 1, len: 3 },
        },
      ],
      [
        "8203815004040404040404040404040404040404",
        {
          kind: "CommentChanged",
          kindTag: 3,
          commentIdHex: "04".repeat(16),
        },
      ],
      [
        "820483500e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0002",
        {
          kind: "InlineChanged",
          kindTag: 4,
          textIdHex: "0e".repeat(16),
          range: { start: 0, len: 2 },
        },
      ],
      [
        "8205835005050505050505050505050505050505810003",
        {
          kind: "ComponentInserted",
          kindTag: 5,
          componentIdHex: "05".repeat(16),
          placement: { targetKind: "ScopeRoot", index: 3 },
        },
      ],
      [
        "8206845007070707070707070707070707070707f6f601",
        {
          kind: "ComponentRemoved",
          kindTag: 6,
          componentIdHex: "07".repeat(16),
          newState: "Detached",
        },
      ],
      [
        "82078550080808080808080808080808080808088100018301500606060606060606060606060606065265617369646500",
        {
          kind: "ComponentMoved",
          kindTag: 7,
          componentIdHex: "08".repeat(16),
          oldPlacement: { targetKind: "ScopeRoot", index: 1 },
          placement: {
            targetKind: "Slot",
            parentIdHex: `${"06".repeat(15)}52`,
            slot: "aside",
            index: 0,
          },
        },
      ],
      [
        "82088250090909090909090909090909090909098282657469746c65f6826563656c6c73626162",
        {
          kind: "ComponentChanged",
          kindTag: 8,
          componentIdHex: "09".repeat(16),
          fieldPaths: [{ field: "title" }, { field: "cells", key: "ab" }],
        },
      ],
      [
        "820981500a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a",
        {
          kind: "DerivedChanged",
          kindTag: 9,
          componentIdHex: "0a".repeat(16),
        },
      ],
      [
        "820a81500f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f",
        {
          kind: "Unrecognized",
          kindTag: 10,
          rawHex: "820a81500f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f",
          targetIdHex: "0f".repeat(16),
        },
      ],
      [
        "820b81825820111111111111111111111111111111111111111111111111111111111111111158202222222222222222222222222222222222222222222222222222222222222222",
        {
          kind: "RegistryChanged",
          kindTag: 11,
          definitionHashesHex: ["11".repeat(32), "22".repeat(32)],
        },
      ],
      [
        "820c82500d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d01",
        {
          kind: "Unrecognized",
          kindTag: 12,
          rawHex: "820c82500d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d01",
          targetIdHex: "0d".repeat(16),
        },
      ],
    ];

    for (const [itemHex, expected] of kindVectors) {
      const decoded = decodePatchListV1(hexToBytes(`81${itemHex}`));
      assert.equal(decoded.length, 1);
      assert.deepEqual(decoded[0], expected);
    }

    // Rule P-U: omit targetIdHex when payload is not an array starting with a 16-byte bstr.
    const docWideArray = decodePatchListV1(hexToBytes("8182186380"));
    assert.deepEqual(docWideArray, [
      { kind: "Unrecognized", kindTag: 99, rawHex: "82186380" },
    ]);
    assert.equal("targetIdHex" in docWideArray[0]!, false);

    const docWideNonArray = decodePatchListV1(hexToBytes("81821864f6"));
    assert.deepEqual(docWideNonArray, [
      { kind: "Unrecognized", kindTag: 100, rawHex: "821864f6" },
    ]);
    assert.equal("targetIdHex" in docWideNonArray[0]!, false);

    // Malformed / flat ADR-0011 bytes throw InvalidCbor.
    const invalidCbor = (err: unknown) => isArcaError(err) && err.code === "InvalidCbor";
    assert.throws(
      () => decodePatchListV1(hexToBytes("818500501111111111111111111111111111111100016161")),
      invalidCbor,
    );
    // Coupled oldTarget/oldIndex nullability in ComponentRemoved.
    assert.throws(
      () => decodePatchListV1(hexToBytes("8182068450070707070707070707070707070707078100f601")),
      invalidCbor,
    );

    // M1: 80-byte slot name (e.g. dataset cell slot > 64 bytes) decodes cleanly; empty "" slot throws InvalidCbor.
    const longSlotName = `cell:${"a".repeat(75)}`;
    assert.equal(new TextEncoder().encode(longSlotName).byteLength, 80);
    const longSlotPatchBytes = encodeCborValue(
      Cbor.array([
        Cbor.array([
          Cbor.uint(5),
          Cbor.array([
            Cbor.bytes(hexToBytes("05".repeat(16))),
            Cbor.array([
              Cbor.uint(1),
              Cbor.bytes(hexToBytes("06".repeat(16))),
              Cbor.text(longSlotName),
            ]),
            Cbor.uint(2),
          ]),
        ]),
      ]),
    );
    assert.deepEqual(decodePatchListV1(longSlotPatchBytes), [
      {
        kind: "ComponentInserted",
        kindTag: 5,
        componentIdHex: "05".repeat(16),
        placement: {
          targetKind: "Slot",
          parentIdHex: "06".repeat(16),
          slot: longSlotName,
          index: 2,
        },
      },
    ]);

    const emptySlotPatchBytes = encodeCborValue(
      Cbor.array([
        Cbor.array([
          Cbor.uint(5),
          Cbor.array([
            Cbor.bytes(hexToBytes("05".repeat(16))),
            Cbor.array([
              Cbor.uint(1),
              Cbor.bytes(hexToBytes("06".repeat(16))),
              Cbor.text(""),
            ]),
            Cbor.uint(0),
          ]),
        ]),
      ]),
    );
    assert.throws(() => decodePatchListV1(emptySlotPatchBytes), invalidCbor);

    // M1: kind > Number.MAX_SAFE_INTEGER (0xffffffffffffffffn) decodes as Unrecognized with clamped kindTag 0xffffffff.
    const maxUint64Entry = Cbor.array([
      Cbor.uint(0xffff_ffff_ffff_ffffn),
      Cbor.array([Cbor.bytes(hexToBytes("0d".repeat(16))), Cbor.uint(1)]),
    ]);
    const maxUint64EntryHex = bytesToLowerHex(encodeCborValue(maxUint64Entry));
    const maxUint64Decoded = decodePatchListV1(
      encodeCborValue(Cbor.array([maxUint64Entry])),
    );
    assert.deepEqual(maxUint64Decoded, [
      {
        kind: "Unrecognized",
        kindTag: 0xffff_ffff,
        rawHex: maxUint64EntryHex,
        targetIdHex: "0d".repeat(16),
      },
    ]);
  });

  test("decodeWireFrame and encodeWireFrame round-trip all 25 contract-goldens frames byte-for-byte", () => {
    const contractGoldens = JSON.parse(
      readFileSync(
        join(__dirname, "../../../tests/conformance/vectors/contract-goldens.json"),
        "utf8",
      ),
    ) as {
      frames: Array<{ id: string; tag: number; canonical_cbor_hex: string }>;
    };
    assert.equal(contractGoldens.frames.length, 25);
    assert.deepEqual(
      [...contractGoldens.frames.map((f) => f.tag)].sort((a, b) => a - b),
      Array.from({ length: 25 }, (_, i) => i + 1),
    );

    for (const entry of contractGoldens.frames) {
      const frame = decodeWireFrame(hexToBytes(entry.canonical_cbor_hex));
      assert.equal(frame.frameType, entry.tag, `frame tag mismatch for ${entry.id}`);
      assert.equal(
        bytesToLowerHex(encodeWireFrame(frame)),
        entry.canonical_cbor_hex,
        `canonical round-trip mismatch for ${entry.id}`,
      );
    }

    // Verify helper constructors and malformed rejections across tags 3, 4, 6, 7, 9, 14..20.
    const docId = idHex(1);
    const scopeId = idHex(2);
    const sessId = idHex(9);
    const open = createClientOpenFrame({ documentIdHex: docId, scopeIdHex: scopeId, requestId: 1 });
    assert.equal(open.sessionIdHex, "0".repeat(32));
    assert.deepEqual(decodeWireFrame(encodeWireFrame(open)), open);

    const versionSummaryAuto = createVersionSummaryFrame({
      sessionIdHex: sessId,
      documentIdHex: docId,
      scopeIdHex: scopeId,
      requestId: 1,
      mode: "auto",
      actorMax: [{ actorIdHex: idHex(3), sequence: 1 }],
      headsHex: ["0b".repeat(32)],
    });
    assert.equal(versionSummaryAuto.frameType, ArcaWireFrameType.VersionSummary);
    assert.equal(
      bytesToLowerHex(encodeWireFrame(versionSummaryAuto)),
      contractGoldens.frames.find((f) => f.id === "version-summary")!.canonical_cbor_hex,
    );

    for (const built of [
      versionSummaryAuto,
      createVersionSummaryFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 11,
        mode: "snapshot",
        actorMax: [
          { actorIdHex: idHex(1), sequence: 2 },
          { actorIdHex: idHex(3), sequence: 5 },
        ],
        headsHex: ["01".repeat(32), "0b".repeat(32)],
      }),
      createCatchUpBatchFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 12,
        changes: [new Uint8Array([1, 2, 3])],
        done: true,
        stateHashHex: "0a".repeat(32),
      }),
      createSnapshotStartFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 13,
        generation: 1,
        snapshotBlobHashHex: "0c".repeat(32),
        totalBytes: 64,
        stateHashHex: "0a".repeat(32),
      }),
      createSnapshotChunkFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 14,
        offset: 0,
        data: new TextEncoder().encode("chunk"),
        done: true,
      }),
      createCommandExecuteFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 2,
        commandBytes: encodeHostStep({ kind: "createRootText" }),
        undoable: true,
        undoGroup: "grp",
      }),
      createCommandUndoFrame({ sessionIdHex: sessId, documentIdHex: docId, scopeIdHex: scopeId, requestId: 3 }),
      createCommandRedoFrame({ sessionIdHex: sessId, documentIdHex: docId, scopeIdHex: scopeId, requestId: 4 }),
      createCommandCloseUndoGroupFrame({ sessionIdHex: sessId, documentIdHex: docId, scopeIdHex: scopeId, requestId: 5 }),
      createReadQueryFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 6,
        queryBytes: encodeReadQuery({ kind: "rootTexts" }),
      }),
      createReadRegistryKeysFrame({ sessionIdHex: sessId, documentIdHex: docId, scopeIdHex: scopeId, requestId: 7 }),
      {
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.Nack,
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 15,
        payload: {
          kind: "nack" as const,
          code: "UnsupportedArtifactVersion",
          diagnostic: "sync-protocol-frame",
          artifact: ArcaArtifactKind.SyncProtocolFrame,
          offeredVersions: [3],
          supportedVersions: [WIRE_PROTOCOL_VERSION],
          requiredStateProfiles: [],
          requiredOfficialRegistrySha256Hex: null,
        },
        checksum: null,
      },
    ]) {
      assert.deepEqual(decodeWireFrame(encodeWireFrame(built)), built);
    }

    const invalidCbor = (err: unknown) => isArcaError(err) && err.code === "InvalidCbor";
    for (const invalidFrame of [
      // Unsorted actorMax
      {
        ...versionSummaryAuto,
        payload: {
          kind: "versionSummary" as const,
          mode: "auto" as const,
          actorMax: [
            { actorIdHex: idHex(5), sequence: 1 },
            { actorIdHex: idHex(2), sequence: 1 },
          ],
          headsHex: [],
        },
      },
      // sequence = 0 in actorMax
      {
        ...versionSummaryAuto,
        payload: {
          kind: "versionSummary" as const,
          mode: "auto" as const,
          actorMax: [{ actorIdHex: idHex(2), sequence: 0 }],
          headsHex: [],
        },
      },
      // Unsorted headsHex
      {
        ...versionSummaryAuto,
        payload: {
          kind: "versionSummary" as const,
          mode: "auto" as const,
          actorMax: [],
          headsHex: ["0b".repeat(32), "01".repeat(32)],
        },
      },
      // SnapshotStart with totalBytes = 0
      createSnapshotStartFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 1,
        generation: 1,
        snapshotBlobHashHex: "0c".repeat(32),
        totalBytes: 0,
        stateHashHex: "0a".repeat(32),
      }),
      // SnapshotChunk with empty data
      createSnapshotChunkFrame({
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: 1,
        offset: 0,
        data: new Uint8Array(0),
        done: true,
      }),
      // PatchPush with empty changeIdsHex
      {
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.PatchPush,
        sessionIdHex: sessId,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: null,
        payload: {
          kind: "patchPush" as const,
          changeIdsHex: [],
          stateHashHex: "0a".repeat(32),
          patchesBytes: Uint8Array.of(0x80),
        },
        checksum: null,
      },
    ]) {
      assert.throws(() => encodeWireFrame(invalidFrame), invalidCbor);
    }

    // Also verify decode rejects invalid mode (2), sequence = 0, totalBytes = 0, and empty chunk data on wire CBOR.
    const buildEnvelope = (tag: number, payload: CborValue): Uint8Array =>
      encodeCborValue(
        Cbor.map([
          [Cbor.text("protocol_version"), Cbor.uint(WIRE_PROTOCOL_VERSION)],
          [Cbor.text("frame_type"), Cbor.uint(tag)],
          [Cbor.text("session_id"), Cbor.bytes(hexToBytes(sessId))],
          [Cbor.text("document_id"), Cbor.bytes(hexToBytes(docId))],
          [Cbor.text("scope_id"), Cbor.bytes(hexToBytes(scopeId))],
          [Cbor.text("request_id"), Cbor.uint(1)],
          [Cbor.text("payload"), payload],
          [Cbor.text("checksum"), Cbor.null()],
        ]),
      );
    assert.throws(
      () => decodeWireFrame(buildEnvelope(3, Cbor.array([Cbor.uint(2), Cbor.array([]), Cbor.array([])]))),
      invalidCbor,
    );
    assert.throws(
      () =>
        decodeWireFrame(
          buildEnvelope(
            3,
            Cbor.array([
              Cbor.uint(0),
              Cbor.array([Cbor.array([Cbor.bytes(hexToBytes(idHex(2))), Cbor.uint(0)])]),
              Cbor.array([]),
            ]),
          ),
        ),
      invalidCbor,
    );
    assert.throws(
      () =>
        decodeWireFrame(
          buildEnvelope(
            6,
            Cbor.array([
              Cbor.uint(1),
              Cbor.bytes(hexToBytes("0c".repeat(32))),
              Cbor.uint(0),
              Cbor.bytes(hexToBytes("0a".repeat(32))),
            ]),
          ),
        ),
      invalidCbor,
    );
    assert.throws(
      () =>
        decodeWireFrame(
          buildEnvelope(7, Cbor.array([Cbor.uint(0), Cbor.bytes(new Uint8Array(0)), Cbor.bool(true)])),
        ),
      invalidCbor,
    );
    assert.equal(MAX_SNAPSHOT_CHUNK_DATA_BYTES, 16 * 1024 * 1024);

    // Verify pure-TS computeSnapshotBlobHashHex matches runtime SnapshotArtifact.snapshotBlobHashHex.
    const rt = ArcaRuntime.create(runtimeIds(0x31, 0x32, 0x33));
    try {
      const { textIdHex } = createRootText(rt);
      rt.insertText(textIdHex, 0, "domain-separated sha256 check");
      const snap = rt.snapshot();
      assert.equal(computeSnapshotBlobHashHex(snap.snapshotBlobBytes), snap.snapshotBlobHashHex);
    } finally {
      rt.free();
    }
  });

  test("@arca9/collab/client bundle and CommonJS entry contain zero WASM imports or references", async () => {
    const forbidden = /collab_wasm|WebAssembly|WasmRuntime|__arca_web_wasm/;
    const clientBundlePath = join(__dirname, "../dist/client.bundle.mjs");
    const clientBundleSource = readFileSync(clientBundlePath, "utf8");
    assert.doesNotMatch(clientBundleSource, forbidden);

    const visitedCjs = new Set<string>();
    const inspectCjsGraph = (filePath: string): void => {
      if (visitedCjs.has(filePath)) {
        return;
      }
      visitedCjs.add(filePath);
      const src = readFileSync(filePath, "utf8");
      assert.doesNotMatch(src, forbidden, `forbidden WASM reference in ${filePath}`);
      const reqRegex = /require\(["'](\.[^"']+)["']\)/g;
      let match: RegExpExecArray | null;
      while ((match = reqRegex.exec(src)) !== null) {
        const spec = match[1]!;
        const target = spec.endsWith(".js")
          ? join(filePath, "..", spec)
          : join(filePath, "..", `${spec}.js`);
        inspectCjsGraph(target);
      }
    };
    inspectCjsGraph(join(__dirname, "../dist/thin_client.js"));
    assert.ok(visitedCjs.size >= 6, "walked thin_client.js CJS dependency graph");

    const clientEsm = (await (importEsm as unknown as (u: string) => Promise<{
      ArcaThinClient: typeof ArcaThinClient;
    }>)(pathToFileURL(clientBundlePath).href));
    const instance = new clientEsm.ArcaThinClient({
      documentIdHex: idHex(1),
      scopeIdHex: idHex(2),
    });
    assert.equal(instance.getSnapshot().status, "disconnected");
  });

  test("ArcaThinClient executes host-defined-block scenario, undo/redo isolation across two thin clients, Nack error survival, disconnect rejection, and interop with embedded ArcaRelaySyncSession over live arcanine-relay", async () => {
    const documentIdHex = "00".repeat(16);
    const scopeIdHex = "00".repeat(16);
    const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);

    const thinA = new ArcaThinClient({ documentIdHex, scopeIdHex });
    const thinB = new ArcaThinClient({ documentIdHex, scopeIdHex });
    const embeddedDoc = ArcaDocumentSession.create({
      documentIdHex,
      scopeIdHex,
      actorIdHex: idHex(0x77),
    });
    const embeddedSync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x78),
      document: embeddedDoc,
    });

    const thinBRemoteEvents: ArcaThinPatchEvent[] = [];
    const thinARemoteEvents: ArcaThinPatchEvent[] = [];
    thinB.subscribePatches((ev) => {
      if (ev.source === "remote") {
        thinBRemoteEvents.push(ev);
      }
    });
    thinA.subscribePatches((ev) => {
      if (ev.source === "remote") {
        thinARemoteEvents.push(ev);
      }
    });

    const remapCbor16 = (
      bytes: Uint8Array,
      idMap: ReadonlyMap<string, string>,
    ): Uint8Array => {
      const rewrite = (val: CborValue): CborValue => {
        switch (val.kind) {
          case "bytes": {
            if (val.value.byteLength === 16) {
              const hex = bytesToLowerHex(val.value);
              const mapped = idMap.get(hex);
              if (mapped !== undefined) {
                return Cbor.bytes(hexToBytes(mapped));
              }
            }
            return val;
          }
          case "array":
            return Cbor.array(val.value.map(rewrite));
          case "map":
            return Cbor.map(
              val.value.map(([k, v]) => [rewrite(k), rewrite(v)] as const),
            );
          default:
            return val;
        }
      };
      return encodeCborValue(rewrite(decodeCborRoot(bytes)));
    };

    try {
      const [snapA, snapB] = await Promise.all([
        thinA.connect(relay.url),
        thinB.connect(relay.url),
        embeddedSync.connect(relay.url),
      ]);

      assert.equal(snapA.status, "connected");
      assert.equal(snapB.status, "connected");
      assert.ok(snapA.actorIdHex && snapA.actorIdHex.length === 32);
      assert.ok(snapB.actorIdHex && snapB.actorIdHex.length === 32);
      assert.notEqual(snapA.actorIdHex, "00".repeat(16));
      assert.notEqual(snapB.actorIdHex, "00".repeat(16));
      assert.notEqual(snapA.actorIdHex, snapB.actorIdHex);
      assert.equal(snapA.registryKeys.length, 24);
      assert.equal(snapB.registryKeys.length, 24);

      const goldens = JSON.parse(
        readFileSync(
          join(__dirname, "../../../tests/conformance/vectors/host-command-goldens.json"),
          "utf8",
        ),
      ) as {
        scenarios: Array<{
          id: string;
          actor_id_hex: string;
          definition_type_id: string;
          definition_hash_hex: string;
          steps: Array<{
            id: string;
            host_command_cbor_hex: string;
            created_identities_cbor_hex: string;
          }>;
          texts: Array<{ text_id_hex: string; visible_text: string }>;
          reads: Array<{ id: string; query_cbor_hex: string; view_cbor_hex: string }>;
          registry_keys_cbor_hex: string;
        }>;
      };
      const scenario = goldens.scenarios[0]!;
      assert.equal(scenario.id, "host-defined-block");
      assert.equal(scenario.steps.length, 7);

      const idMap = new Map<string, string>([
        [scenario.actor_id_hex, snapA.actorIdHex!],
      ]);

      for (const [idx, step] of scenario.steps.entries()) {
        const cmdBytes = remapCbor16(hexToBytes(step.host_command_cbor_hex), idMap);
        const outcome = await thinA.executeHostCommandBytes(cmdBytes, {
          undoable: true,
        });
        assert.ok(outcome.changeIdHex && outcome.changeIdHex.length === 64);
        assert.equal(outcome.canUndo, idx > 0, `step ${step.id} canUndo`);
        const expectedCreated = decodeCreatedIdentities(
          hexToBytes(step.created_identities_cbor_hex),
        );
        assert.deepEqual(
          outcome.created.map((c) => c.kindTag),
          expectedCreated.map((c) => c.kindTag),
          `step ${step.id} created kinds`,
        );
        for (let i = 0; i < expectedCreated.length; i += 1) {
          idMap.set(expectedCreated[i]!.idHex, outcome.created[i]!.idHex);
        }
        if (idx === 0) {
          const keys25 = await thinA.readRegistryKeys();
          assert.equal(keys25.length, 25);
          assert.deepEqual(
            keys25,
            decodeRegistryKeys(hexToBytes(scenario.registry_keys_cbor_hex)),
          );
        }
      }

      const expectedHashAfterScenario = thinA.getSnapshot().stateHashHex!;
      await waitForCondition(
        () =>
          thinB.getSnapshot().stateHashHex === expectedHashAfterScenario &&
          embeddedDoc.stateHashHex() === expectedHashAfterScenario,
        5000,
        "thinB and embeddedC converge after host-defined-block",
      );
      assert.ok(thinBRemoteEvents.length >= 7);
      assert.ok(embeddedSync.getSnapshot().receivedFanoutBatches >= 7);

      // Verify all 10 recorded reads byte-for-byte + typed readers on thinA.
      assert.equal(scenario.reads.length, 10);
      for (const read of scenario.reads) {
        const queryBytes = remapCbor16(hexToBytes(read.query_cbor_hex), idMap);
        const expectedViewBytes = remapCbor16(hexToBytes(read.view_cbor_hex), idMap);
        const readRes = await thinA.readBytes(queryBytes);
        assert.equal(readRes.stateHashHex, expectedHashAfterScenario);
        assert.equal(
          bytesToLowerHex(readRes.viewBytes),
          bytesToLowerHex(expectedViewBytes),
          `thinA read ${read.id} matches remapped golden bytes`,
        );
        assert.equal(
          bytesToLowerHex(readRes.viewBytes),
          bytesToLowerHex(embeddedDoc.readBytes(queryBytes)),
          `thinA read ${read.id} matches embeddedDoc bytes`,
        );
      }

      const rootChildren = await thinA.readChildren({ kind: "scopeRoot" });
      assert.equal(rootChildren.length, 1);
      const cardView = await thinA.readComponent(rootChildren[0]!);
      assert.equal(cardView.definition.typeId, scenario.definition_type_id);
      const titleTextIdHex = idMap.get(scenario.texts[0]!.text_id_hex)!;
      const noteTextIdHex = idMap.get(scenario.texts[1]!.text_id_hex)!;
      assert.equal((await thinA.readText(titleTextIdHex)).visible, "Ship the editor");
      assert.equal((await thinA.readText(noteTextIdHex)).visible, "First note");
      const commentIds = await thinA.readCommentIds();
      assert.equal(commentIds.length, 1);
      const commentView = await thinA.readComment(commentIds[0]!);
      assert.equal(commentView.status, "open");
      assert.equal(commentView.messages[0]!.body, "check the scope");
      assert.deepEqual(await thinA.readRootTexts(), []);

      // embeddedC authors a local text edit -> both thinA and thinB receive PatchPush and read updated text.
      const remoteCountBefore = thinARemoteEvents.length;
      embeddedDoc.insertText(noteTextIdHex, 10, " from embedded");
      await waitForCondition(
        () =>
          thinARemoteEvents.length > remoteCountBefore &&
          thinA.getSnapshot().stateHashHex === embeddedDoc.stateHashHex() &&
          thinB.getSnapshot().stateHashHex === embeddedDoc.stateHashHex(),
        5000,
        "thinA and thinB receive PatchPush from embeddedC",
      );
      assert.equal((await thinA.readText(noteTextIdHex)).visible, "First note from embedded");
      assert.equal((await thinB.readText(noteTextIdHex)).visible, "First note from embedded");

      // Undo/redo isolation: thinB creates paragraph + inserts "Beta" (closes undo group);
      // thinA inserts " + Alpha"; thinB.undo() removes "Beta" preserving " + Alpha"; thinB.redo() restores "Beta".
      const currentOrder = await thinB.readChildren({ kind: "scopeRoot" });
      const paraCreate = await thinB.executeStep(
        createParagraphStep(thinB.getSnapshot().registryKeys),
      );
      const paraIdHex = paraCreate.created.find((c) => c.kind === "component")!.idHex;
      const paraTextIdHex = paraCreate.created.find((c) => c.kind === "text")!.idHex;
      const neighbors = blockNeighbors(currentOrder, currentOrder.length);
      await thinB.executeStep(
        attachToScopeRootStep(paraIdHex, neighbors.before, neighbors.after),
      );
      await thinB.closeUndoGroup();
      await thinB.executeStep({
        kind: "insertText",
        textIdHex: paraTextIdHex,
        scalarIndex: 0,
        text: "Beta",
      });
      await thinB.closeUndoGroup();

      await waitForCondition(
        () => thinA.getSnapshot().stateHashHex === thinB.getSnapshot().stateHashHex,
        5000,
        "thinA observes thinB paragraph",
      );
      await thinA.executeStep({
        kind: "insertText",
        textIdHex: paraTextIdHex,
        scalarIndex: 4,
        text: " + Alpha",
      });
      assert.equal((await thinA.readText(paraTextIdHex)).visible, "Beta + Alpha");

      const undone = await thinB.undo();
      assert.equal(undone.canRedo, true);
      assert.equal((await thinB.readText(paraTextIdHex)).visible, " + Alpha");

      const redone = await thinB.redo();
      assert.equal(redone.canUndo, true);
      assert.equal((await thinB.readText(paraTextIdHex)).visible, "Beta + Alpha");

      // Invalid range delete on thinA -> rejects with InvalidRange while remaining connected.
      await assert.rejects(
        thinA.executeStep({
          kind: "deleteText",
          textIdHex: paraTextIdHex,
          startScalar: 500,
          endScalar: 600,
        }),
        (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
      );
      assert.equal(thinA.getSnapshot().status, "connected");
      assert.equal((await thinA.readText(paraTextIdHex)).visible, "Beta + Alpha");
      await thinA.executeStep({
        kind: "insertText",
        textIdHex: paraTextIdHex,
        scalarIndex: 12,
        text: "!",
      });
      assert.equal((await thinA.readText(paraTextIdHex)).visible, "Beta + Alpha!");

      // Disconnect while a request is in flight -> rejects with code === "Disconnected".
      const inFlight = thinA.readRootTexts();
      thinA.disconnect();
      await assert.rejects(
        inFlight,
        (err: unknown) => isArcaError(err) && err.code === "Disconnected",
      );
      assert.equal(thinA.getSnapshot().status, "disconnected");
    } finally {
      thinA.disconnect();
      thinB.disconnect();
      embeddedSync.dispose();
      embeddedDoc.free();
      await relay.close();
    }
  });

  test("ArcaThinClient rejects malformed responses immediately, preserves failed status across trailing Close, validates response sessionIdHex, and resets peerPresence on disconnect/reconnect", async () => {
    type Listener = (event: unknown) => void;
    class MockThinWebSocket implements WebSocketLike {
      binaryType = "arraybuffer";
      readyState = 0;
      readonly sentFrames: ArcaWireFrame[] = [];
      private readonly listeners = {
        open: new Set<Listener>(),
        message: new Set<Listener>(),
        error: new Set<Listener>(),
        close: new Set<Listener>(),
      };

      constructor(
        private readonly onSendFrame?: (
          frame: ArcaWireFrame,
          sock: MockThinWebSocket,
        ) => void,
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
        const bytes =
          data instanceof Uint8Array ? data : new Uint8Array(data);
        const frame = decodeWireFrame(bytes);
        this.sentFrames.push(frame);
        this.onSendFrame?.(frame, this);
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

      deliverFrame(frame: ArcaWireFrame): void {
        const encoded = encodeWireFrame(frame);
        for (const fn of [...this.listeners.message]) {
          fn({ data: encoded });
        }
      }
    }

    const documentIdHex = idHex(0xe1);
    const scopeIdHex = idHex(0xe2);
    const emptyRegistryKeysBytes = encodeCborValue(Cbor.array([]));

    const openMockClient = async (
      assignedActorHex: string,
      onPostOpenFrame?: (frame: ArcaWireFrame, sock: MockThinWebSocket) => void,
    ): Promise<{ client: ArcaThinClient; getSocket: () => MockThinWebSocket }> => {
      let latestSocket!: MockThinWebSocket;
      let nextActorHex = assignedActorHex;
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        webSocketFactory: () => {
          const sock = new MockThinWebSocket((frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              queueMicrotask(() => {
                s.deliverFrame({
                  protocolVersion: WIRE_PROTOCOL_VERSION,
                  frameType: ArcaWireFrameType.ServerOpen,
                  sessionIdHex: nextActorHex,
                  documentIdHex,
                  scopeIdHex,
                  requestId: frame.requestId,
                  payload: {
                    kind: "serverOpen",
                    maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
                    presence: true,
                    stateHashHex: "11".repeat(32),
                    registryKeysBytes: emptyRegistryKeysBytes,
                  },
                  checksum: null,
                });
              });
              return;
            }
            onPostOpenFrame?.(frame, s);
          });
          latestSocket = sock;
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      await client.connect("ws://mock.local");
      return {
        client,
        getSocket: () => latestSocket,
      };
    };

    // 1. Malformed patchesBytes in CommandResponse rejects executeStep immediately with InvalidCbor and transitions to failed.
    {
      const actorHex = idHex(0xa1);
      const { client } = await openMockClient(actorHex, (frame, sock) => {
        if (frame.payload.kind === "commandRequest") {
          queueMicrotask(() => {
            sock.deliverFrame({
              protocolVersion: WIRE_PROTOCOL_VERSION,
              frameType: ArcaWireFrameType.CommandResponse,
              sessionIdHex: actorHex,
              documentIdHex,
              scopeIdHex,
              requestId: frame.requestId,
              payload: {
                kind: "commandResponse",
                changeIdHex: "22".repeat(32),
                stateHashHex: "33".repeat(32),
                patchesBytes: new Uint8Array([0xff]),
                createdBytes: encodeCborValue(Cbor.array([])),
                canUndo: true,
                canRedo: false,
              },
              checksum: null,
            });
          });
        }
      });

      const stepPromise = Promise.race([
        client.executeStep({ kind: "createRootText" }),
        new Promise<never>((_, reject) =>
          setTimeout(
            () => reject(new Error("executeStep hung instead of rejecting")),
            250,
          ),
        ),
      ]);
      await assert.rejects(
        stepPromise,
        (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
      );
      assert.equal(client.getSnapshot().status, "failed");
    }

    // 2. Unsolicited Nack (SlowConsumer) followed immediately by Close keeps status === "failed".
    {
      const actorHex = idHex(0xa2);
      const { client, getSocket } = await openMockClient(actorHex);
      const sock = getSocket();
      sock.deliverFrame({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.Nack,
        sessionIdHex: actorHex,
        documentIdHex,
        scopeIdHex,
        requestId: null,
        payload: {
          kind: "nack",
          code: "SlowConsumer",
          diagnostic: "outbound queue overflow",
          artifact: null,
          offeredVersions: [],
          supportedVersions: [],
          requiredStateProfiles: [],
          requiredOfficialRegistrySha256Hex: null,
        },
        checksum: null,
      });
      sock.deliverFrame(
        createCloseFrame({
          sessionIdHex: actorHex,
          documentIdHex,
          scopeIdHex,
        }),
      );
      await new Promise((r) => setTimeout(r, 30));
      assert.equal(client.getSnapshot().status, "failed");
    }

    // 3. ReadResponse with mismatched sessionIdHex rejects pending read and fails session.
    {
      const actorHex = idHex(0xa3);
      const wrongActorHex = idHex(0xa9);
      const { client } = await openMockClient(actorHex, (frame, sock) => {
        if (frame.payload.kind === "readRequest") {
          queueMicrotask(() => {
            sock.deliverFrame({
              protocolVersion: WIRE_PROTOCOL_VERSION,
              frameType: ArcaWireFrameType.ReadResponse,
              sessionIdHex: wrongActorHex,
              documentIdHex,
              scopeIdHex,
              requestId: frame.requestId,
              payload: {
                kind: "readResponse",
                stateHashHex: "44".repeat(32),
                viewBytes: encodeCborValue(Cbor.array([])),
              },
              checksum: null,
            });
          });
        }
      });

      const readPromise = Promise.race([
        client.readRootTexts(),
        new Promise<never>((_, reject) =>
          setTimeout(
            () => reject(new Error("readRootTexts hung instead of rejecting")),
            250,
          ),
        ),
      ]);
      await assert.rejects(readPromise);
      assert.equal(client.getSnapshot().status, "failed");
    }

    // 4. PresenceUpdate sequence 5 -> disconnect() clears peerPresence -> reconnect accepts sequence 1.
    {
      const actorHex = idHex(0xa4);
      const peerHex = idHex(0xb4);
      const { client, getSocket } = await openMockClient(actorHex);
      getSocket().deliverFrame(
        createPresenceUpdateFrame({
          sessionIdHex: peerHex,
          documentIdHex,
          scopeIdHex,
          sequence: 5,
          body: new Uint8Array([1, 2, 3]),
        }),
      );
      await waitForCondition(
        () => client.getSnapshot().peerPresence[peerHex] !== undefined,
        1000,
        "peerPresence populated at sequence 5",
      );
      client.disconnect();
      assert.deepEqual(client.getSnapshot().peerPresence, {});

      await client.connect("ws://mock.local");
      getSocket().deliverFrame(
        createPresenceUpdateFrame({
          sessionIdHex: peerHex,
          documentIdHex,
          scopeIdHex,
          sequence: 1,
          body: new Uint8Array([9, 8]),
        }),
      );
      await waitForCondition(
        () => client.getSnapshot().peerPresence[peerHex] !== undefined,
        1000,
        "peerPresence accepts sequence 1 after reconnect",
      );
      assert.deepEqual(
        Array.from(client.getSnapshot().peerPresence[peerHex]!),
        [9, 8],
      );
      client.disconnect();
    }
  });
});

describe("RM5d catch-up, diverged, B-5 recovery, and live relay convergence", () => {
  test("SW7: ArcaDocumentSession.fromSnapshot populates ids automatically, exposes versionSummary and atomic replaceFromSnapshot, and syncs without explicit ids", async () => {
    const documentIdHex = idHex(0x41);
    const scopeIdHex = idHex(0x42);
    const actorA = idHex(0x43);
    const actorB = idHex(0x44);

    const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);
    const docA = ArcaDocumentSession.create({
      documentIdHex,
      scopeIdHex,
      actorIdHex: actorA,
    });
    const rootCommit = docA.createRootText();
    const textIdHex = rootCommit.created[0]!.idHex;
    const insertCommit = docA.insertText(textIdHex, 0, "Snapshot Base");
    const snapA = docA.snapshot();

    const metaFromBlob = extractSnapshotMetadata(snapA.snapshotBlobBytes);
    const metaFromState = extractCanonicalStateMetadata(snapA.canonicalStateBytes);
    assert.deepEqual(metaFromBlob, metaFromState);
    assert.equal(metaFromBlob.documentIdHex, documentIdHex);
    assert.equal(metaFromBlob.scopeIdHex, scopeIdHex);
    assert.deepEqual(metaFromBlob.actorMax, [{ actorIdHex: actorA, sequence: 2 }]);
    assert.deepEqual(metaFromBlob.headsHex, [insertCommit.changeIdHex]);
    assert.deepEqual(docA.versionSummary(), {
      actorMax: metaFromBlob.actorMax,
      headsHex: metaFromBlob.headsHex,
    });

    // Omit `ids` on fromSnapshot -> populated from snapshot metadata!
    const docB = ArcaDocumentSession.fromSnapshot(snapA.snapshotBlobBytes, actorB);
    const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x45), document: docA });
    const syncB = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x46), document: docB });

    try {
      assert.deepEqual(docB.ids, {
        documentIdHex,
        scopeIdHex,
        actorIdHex: actorB,
      });

      // Mismatched explicit ids on fromSnapshot throws
      assert.throws(() =>
        ArcaDocumentSession.fromSnapshot(snapA.snapshotBlobBytes, actorB, {
          documentIdHex: idHex(0x99),
          scopeIdHex,
          actorIdHex: actorB,
        }),
      );

      // Failed replaceFromSnapshot leaves existing runtime untouched
      assert.throws(() =>
        docB.replaceFromSnapshot(snapA.snapshotBlobBytes, [new Uint8Array([0xff])]),
      );
      assert.equal(docB.visibleText(textIdHex), "Snapshot Base");

      await syncA.connect(relay.url);
      await waitForCondition(
        () => syncA.getSnapshot().ackedChangeIdsHex.includes(insertCommit.changeIdHex),
        5000,
        "docA base flushed to relay",
      );

      await syncB.connect(relay.url);
      const editB = docB.insertText(textIdHex, 13, " + RestoredPeer");
      await waitForCondition(
        () =>
          docA.visibleText(textIdHex) === "Snapshot Base + RestoredPeer" &&
          docA.stateHashHex() === docB.stateHashHex() &&
          syncB.getSnapshot().ackedChangeIdsHex.includes(editB.changeIdHex),
        5000,
        "snapshot-restored docB syncs without explicit ids",
      );
    } finally {
      syncA.dispose();
      syncB.dispose();
      docA.free();
      docB.free();
      await relay.close();
    }
  });

  test("ArcaRelaySyncSession bounds ackedChangeIdsHex FIFO window and splits outbound ChangeBatch to honor negotiated maxFrameBytes", async () => {
    const document = ArcaDocumentSession.create(runtimeIds(0x51, 0x52, 0x53));
    const socket = new FakeRelaySocket();
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x54),
      document,
      typingDelivery: "letter",
      maxAckedChangeIds: 4,
      webSocketFactory: () => socket,
    });

    try {
      const textIdHex = document.createRootText().created[0]!.idHex;
      for (let i = 0; i < 8; i += 1) {
        document.insertText(textIdHex, i, String(i));
      }
      assert.equal(document.pendingOutboundChangeCount(), 9);

      const connected = sync.connect("ws://fake-relay");
      socket.open();
      const hello = socket.frame(0);
      await socket.deliver(
        relayReply(hello, {
          ...fakeServerHelloPayload(document),
          maxFrameBytes: 700,
        }),
      );
      await connected;

      const batchFrames = socket.sent.slice(1);
      assert.ok(batchFrames.length >= 2, `expected multiple split ChangeBatch frames, got ${batchFrames.length}`);
      for (const batchFrame of batchFrames) {
        assert.equal(batchFrame.payload.kind, "changeBatch");
        assert.ok(encodeWireFrame(batchFrame).byteLength <= 700);
      }

      const allAcked: string[] = [];
      for (const [idx, batchFrame] of batchFrames.entries()) {
        const cid = `${(idx + 1).toString(16).padStart(2, "0")}`.repeat(32);
        const cid2 = `${(idx + 0x21).toString(16).padStart(2, "0")}`.repeat(32);
        allAcked.push(cid, cid2);
        await socket.deliver(
          relayReply(batchFrame, {
            kind: "ack",
            durableIdsHex: [cid],
            existingIdsHex: [cid2],
          }),
        );
      }
      assert.equal(sync.getSnapshot().ackedChangeIdsHex.length, 4);
      assert.deepEqual(sync.getSnapshot().ackedChangeIdsHex, allAcked.slice(-4));

      // Single change exceeding negotiatedMaxFrameBytes fails session and requeues change
      document.insertText(textIdHex, 0, "X".repeat(800));
      assert.equal(sync.getSnapshot().status, "failed");
      assert.match(sync.getSnapshot().lastError ?? "", /LimitExceeded/);
      assert.equal(document.pendingOutboundChangeCount(), 1);
    } finally {
      sync.dispose();
      document.free();
    }
  });

  test("live arcanine-relay late-joiner delta catch-up and multi-chunk snapshot-plus-tail catch-up converge", async () => {
    // 1. Late-joiner delta catch-up (--catch-up-threshold-bytes 65536)
    {
      const documentIdHex = idHex(0x61);
      const scopeIdHex = idHex(0x62);
      const relay = await startLiveRelayServer(documentIdHex, scopeIdHex, [
        "--catch-up-threshold-bytes",
        "65536",
      ]);
      const docA = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0x63) });
      const docB = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0x64) });
      const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x65), document: docA });
      const syncB = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x66), document: docB });

      try {
        await syncA.connect(relay.url);
        const textIdHex = docA.createRootText().created[0]!.idHex;
        const para = docA.createParagraph(0);
        const paraTextId = para.created.find((c) => c.kind === "text")!.idHex;
        docA.insertText(textIdHex, 0, "Delta Root");
        const lastCommit = docA.insertText(paraTextId, 0, "Delta Paragraph");
        await waitForCondition(
          () => syncA.getSnapshot().ackedChangeIdsHex.includes(lastCommit.changeIdHex),
          5000,
          "docA delta edits acked",
        );

        const snapB = await syncB.connect(relay.url);
        assert.equal(snapB.status, "connected");
        assert.equal(docB.visibleText(textIdHex), "Delta Root");
        assert.equal(docB.visibleText(paraTextId), "Delta Paragraph");
        assert.equal(docB.stateHashHex(), docA.stateHashHex());
      } finally {
        syncA.dispose();
        syncB.dispose();
        docA.free();
        docB.free();
        await relay.close();
      }
    }

    // 2. Late-joiner multi-chunk snapshot-plus-tail catch-up (--snapshot-every 2 --catch-up-threshold-bytes 128, maxFrameBytes: 768)
    {
      const documentIdHex = idHex(0x67);
      const scopeIdHex = idHex(0x68);
      const relay = await startLiveRelayServer(documentIdHex, scopeIdHex, [
        "--snapshot-every",
        "2",
        "--catch-up-threshold-bytes",
        "128",
      ]);
      const docA = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0x69) });
      const docB = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0x6a) });
      const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x6b), document: docA });
      const syncB = new ArcaRelaySyncSession({
        sessionIdHex: idHex(0x6c),
        document: docB,
        maxFrameBytes: 768,
      });

      const resyncEvents: ArcaPatchStreamEvent[] = [];
      docB.subscribePatches((ev) => {
        if (ev.source === "resync") {
          resyncEvents.push(ev);
        }
      });

      try {
        await syncA.connect(relay.url);
        const textIdHex = docA.createRootText().created[0]!.idHex;
        let lastChangeId = "";
        for (let i = 1; i <= 7; i += 1) {
          lastChangeId = docA.insertText(
            textIdHex,
            docA.visibleText(textIdHex).length,
            ` [chunk-${i}-payload]`,
          ).changeIdHex;
        }
        await waitForCondition(
          () => syncA.getSnapshot().ackedChangeIdsHex.includes(lastChangeId),
          5000,
          "docA snapshot-triggering edits acked",
        );
        // Allow background snapshot persistence a brief turn to settle
        await new Promise((r) => setTimeout(r, 40));
        const tailCommit = docA.insertText(
          textIdHex,
          docA.visibleText(textIdHex).length,
          " [tail-edit]",
        );
        await waitForCondition(
          () => syncA.getSnapshot().ackedChangeIdsHex.includes(tailCommit.changeIdHex),
          5000,
          "docA tail edit acked",
        );

        const snapB = await syncB.connect(relay.url);
        assert.equal(snapB.status, "connected");
        assert.equal(resyncEvents.length, 1);
        assert.equal(docB.visibleText(textIdHex), docA.visibleText(textIdHex));
        assert.equal(docB.stateHashHex(), docA.stateHashHex());
      } finally {
        syncA.dispose();
        syncB.dispose();
        docA.free();
        docB.free();
        await relay.close();
      }
    }
  });

  test("live arcanine-relay reconnect with concurrent offline edits on BOTH peers converges under delta and snapshot-plus-tail", async () => {
    for (const [idx, relayArgs] of [
      ["--catch-up-threshold-bytes", "65536"],
      ["--snapshot-every", "2", "--catch-up-threshold-bytes", "128"],
    ].entries()) {
      const documentIdHex = idHex(0x70 + idx * 4);
      const scopeIdHex = idHex(0x71 + idx * 4);
      const relay = await startLiveRelayServer(documentIdHex, scopeIdHex, relayArgs);
      const docA = ArcaDocumentSession.create({
        documentIdHex,
        scopeIdHex,
        actorIdHex: idHex(0x72 + idx * 4),
      });
      const docB = ArcaDocumentSession.create({
        documentIdHex,
        scopeIdHex,
        actorIdHex: idHex(0x73 + idx * 4),
      });
      const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x80 + idx * 2), document: docA });
      const syncB = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x81 + idx * 2), document: docB });
      let bResyncEvents = 0;
      docB.subscribePatches((ev) => {
        if (ev.source === "resync") {
          bResyncEvents += 1;
        }
      });

      try {
        await Promise.all([syncA.connect(relay.url), syncB.connect(relay.url)]);
        const textIdHex = docA.createRootText().created[0]!.idHex;
        const baseCommit = docA.insertText(textIdHex, 0, "Base");
        await waitForCondition(
          () =>
            docB.visibleText(textIdHex) === "Base" &&
            syncA.getSnapshot().ackedChangeIdsHex.includes(baseCommit.changeIdHex),
          5000,
          `mode ${idx}: Base synced`,
        );

        // Peer B goes offline and edits locally
        syncB.disconnect();
        assert.equal(syncB.getSnapshot().status, "disconnected");
        const offlineB = docB.insertText(textIdHex, 4, " + OfflineB");

        // Meanwhile Peer A commits multiple online edits
        docA.insertText(textIdHex, 0, "OnlineA: ");
        docA.insertText(textIdHex, 9, "[1]");
        const lastOnlineA = docA.insertText(textIdHex, 12, "[2] ");
        await waitForCondition(
          () => syncA.getSnapshot().ackedChangeIdsHex.includes(lastOnlineA.changeIdHex),
          5000,
          `mode ${idx}: OnlineA edits acked`,
        );
        await new Promise((r) => setTimeout(r, 40));

        // Peer B reconnects -> catches up AND preserves + flushes offlineB!
        await syncB.connect(relay.url);
        await waitForCondition(
          () =>
            syncB.getSnapshot().ackedChangeIdsHex.includes(offlineB.changeIdHex) &&
            docA.stateHashHex() === docB.stateHashHex(),
          5000,
          `mode ${idx}: Peer A and Peer B converge after reconnect`,
        );
        assert.equal(docA.visibleText(textIdHex), "OnlineA: [1][2] Base + OfflineB");
        assert.equal(docB.visibleText(textIdHex), "OnlineA: [1][2] Base + OfflineB");
        assert.equal(docA.stateHashHex(), docB.stateHashHex());
        if (idx === 0) {
          assert.equal(
            bResyncEvents,
            0,
            "B2: below-threshold reconnect with offline edits must use non-destructive delta catch-up instead of forced snapshot",
          );
        } else {
          assert.equal(bResyncEvents, 1);
        }
      } finally {
        syncA.dispose();
        syncB.dispose();
        docA.free();
        docB.free();
        await relay.close();
      }
    }
  });

  test("SlowConsumer unsolicited Nack + Close preserves failed status and recovers cleanly on reconnect for embedded and thin clients", async () => {
    const documentIdHex = idHex(0x88);
    const scopeIdHex = idHex(0x89);
    const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);

    const docA = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0x8a) });
    const docB = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0x8b) });
    const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x8c), document: docA });

    let fakeEmbeddedSock: FakeRelaySocket | null = null;
    const syncB = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x8d),
      document: docB,
      webSocketFactory: (url) => {
        if (url === "ws://fake-slow") {
          fakeEmbeddedSock = new FakeRelaySocket();
          return fakeEmbeddedSock;
        }
        return defaultWebSocketFactory(url);
      },
    });

    const thin = new ArcaThinClient({
      documentIdHex,
      scopeIdHex,
      webSocketFactory: (url) => {
        if (url === "ws://fake-slow-thin") {
          fakeEmbeddedSock = new FakeRelaySocket();
          return fakeEmbeddedSock;
        }
        return defaultWebSocketFactory(url);
      },
    });

    try {
      await syncA.connect(relay.url);
      const textIdHex = docA.createRootText().created[0]!.idHex;
      const commitA = docA.insertText(textIdHex, 0, "Recovered After SlowConsumer");
      await waitForCondition(
        () => syncA.getSnapshot().ackedChangeIdsHex.includes(commitA.changeIdHex),
        5000,
        "docA committed to live relay",
      );

      // 1. Embedded client receives unsolicited SlowConsumer Nack + Close + socket close
      const connectB = syncB.connect("ws://fake-slow");
      fakeEmbeddedSock!.open();
      await fakeEmbeddedSock!.deliver(
        relayReply(fakeEmbeddedSock!.frame(0), fakeServerHelloPayload(docB)),
      );
      await connectB;
      assert.equal(syncB.getSnapshot().status, "connected");

      await fakeEmbeddedSock!.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.Nack,
        sessionIdHex: syncB.sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: null,
        payload: nackPayload("SlowConsumer", "outbound queue overflow"),
        checksum: null,
      });
      await fakeEmbeddedSock!.deliver(
        createCloseFrame({ sessionIdHex: syncB.sessionIdHex, documentIdHex, scopeIdHex }),
      );
      fakeEmbeddedSock!.close();
      assert.equal(syncB.getSnapshot().status, "failed");
      assert.equal(syncB.getSnapshot().lastTerminalNack?.code, "SlowConsumer");
      assert.match(syncB.getSnapshot().lastError ?? "", /SlowConsumer/);

      // Reconnect embedded client to live relay -> catches up and converges!
      await syncB.connect(relay.url);
      assert.equal(syncB.getSnapshot().status, "connected");
      assert.equal(syncB.getSnapshot().lastTerminalNack, null);
      assert.equal(docB.visibleText(textIdHex), "Recovered After SlowConsumer");
      assert.equal(docB.stateHashHex(), docA.stateHashHex());

      // 2. Thin client receives unsolicited SlowConsumer Nack + Close -> reconnects to live relay and reads state!
      const connectThin = thin.connect("ws://fake-slow-thin");
      fakeEmbeddedSock!.open();
      const thinOpen = fakeEmbeddedSock!.frame(0);
      const thinMockActor = idHex(0x8e);
      await fakeEmbeddedSock!.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.ServerOpen,
        sessionIdHex: thinMockActor,
        documentIdHex,
        scopeIdHex,
        requestId: thinOpen.requestId,
        payload: {
          kind: "serverOpen",
          maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
          presence: true,
          stateHashHex: "11".repeat(32),
          registryKeysBytes: encodeCborValue(Cbor.array([])),
        },
        checksum: null,
      });
      await connectThin;
      await fakeEmbeddedSock!.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.Nack,
        sessionIdHex: thinMockActor,
        documentIdHex,
        scopeIdHex,
        requestId: null,
        payload: nackPayload("SlowConsumer", "outbound queue overflow"),
        checksum: null,
      });
      await fakeEmbeddedSock!.deliver(
        createCloseFrame({ sessionIdHex: thinMockActor, documentIdHex, scopeIdHex }),
      );
      fakeEmbeddedSock!.close();
      assert.equal(thin.getSnapshot().status, "failed");
      assert.match(thin.getSnapshot().lastError ?? "", /SlowConsumer/);

      await thin.connect(relay.url);
      assert.equal(thin.getSnapshot().status, "connected");
      assert.equal((await thin.readText(textIdHex)).visible, "Recovered After SlowConsumer");
    } finally {
      thin.disconnect();
      syncA.dispose();
      syncB.dispose();
      docA.free();
      docB.free();
      await relay.close();
    }
  });

  test("ADR-0022 rule B-5: resynchronizeFromRoom drains rejectedChanges, restores canonical room state, requeues on pre-restore transport failure, and converges", async () => {
    const documentIdHex = idHex(0x90);
    const scopeIdHex = idHex(0x91);
    const relay = await startLiveRelayServer(documentIdHex, scopeIdHex);

    const docA = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0x92) });
    const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x93), document: docA });

    try {
      await syncA.connect(relay.url);
      const textIdHex = docA.createRootText().created[0]!.idHex;
      const baseCommit = docA.insertText(textIdHex, 0, "Canonical Room");
      await waitForCondition(
        () => syncA.getSnapshot().ackedChangeIdsHex.includes(baseCommit.changeIdHex),
        5000,
        "Canonical Room committed",
      );

      // Part 1: Policy refusal (DefinitionKeyConflict) on conflicting 131 + dependent local edit -> resynchronizeFromRoom(relay.url)
      const buildCardDef = (withLocalField: boolean): CborValue =>
        Cbor.map([
          [Cbor.text("manifest_format"), Cbor.uint(1)],
          [Cbor.text("type_id"), Cbor.text("com.example.card")],
          [Cbor.text("schema_version"), Cbor.uint(1)],
          [Cbor.text("state_profile"), Cbor.text("core.generic.v1")],
          [
            Cbor.text("fields"),
            withLocalField
              ? Cbor.map([
                  [
                    Cbor.text("badge"),
                    Cbor.map([
                      [Cbor.text("kind"), Cbor.text("local")],
                      [Cbor.text("state_class"), Cbor.text("derived")],
                      [Cbor.text("required"), Cbor.bool(false)],
                    ]),
                  ],
                ])
              : Cbor.map([]),
          ],
          [Cbor.text("slots"), Cbor.map([])],
          [Cbor.text("commands"), Cbor.array([])],
          [Cbor.text("anchors"), Cbor.array([])],
          [Cbor.text("capabilities"), Cbor.array([])],
          [Cbor.text("migration_policy"), Cbor.text("explicit_only")],
        ]);
      const initialDefCommit = docA.transactHostCommand(
        true,
        encodeHostStep({
          kind: "appendRegistryDefinitions",
          definitions: [buildCardDef(false)],
        }),
      );
      await waitForCondition(
        () => syncA.getSnapshot().ackedChangeIdsHex.includes(initialDefCommit.changeIdHex),
        5000,
        "initial com.example.card definition committed",
      );
      const conflictingDef = buildCardDef(true);
      const docPolicy = ArcaDocumentSession.fromSnapshot(docA.snapshot().snapshotBlobBytes, idHex(0x94));
      let policySock: FakeRelaySocket | null = null;
      let failNextResync = true;
      const syncPolicy = new ArcaRelaySyncSession({
        sessionIdHex: idHex(0x95),
        document: docPolicy,
        webSocketFactory: (url) => {
          if (url === "ws://fake-policy") {
            policySock = new FakeRelaySocket();
            return policySock;
          }
          if (url === "ws://unreachable-resync" && failNextResync) {
            failNextResync = false;
            const failing = new FakeRelaySocket();
            queueMicrotask(() => failing.close());
            return failing;
          }
          return defaultWebSocketFactory(url);
        },
      });

      try {
        const connectedPolicy = syncPolicy.connect("ws://fake-policy");
        policySock!.open();
        await policySock!.deliver(
          relayReply(policySock!.frame(0), fakeServerHelloPayload(docPolicy)),
        );
        await connectedPolicy;

        const c1 = docPolicy.transactHostCommand(
          true,
          encodeHostStep({ kind: "appendRegistryDefinitions", definitions: [conflictingDef] }),
        );
        const c2 = docPolicy.insertText(textIdHex, 14, " + RejectedLocal");
        await policySock!.deliver(
          relayReply(
            policySock!.frame(1),
            nackPayload("DefinitionKeyConflict", "core.paragraph@1 already exists"),
          ),
        );
        assert.equal(syncPolicy.getSnapshot().status, "failed");
        assert.equal(syncPolicy.getSnapshot().lastTerminalNack?.code, "DefinitionKeyConflict");
        assert.equal(docPolicy.pendingOutboundChangeCount(), 2);

        // Pre-restore transport failure requeues rejectedChanges so nothing is lost
        await assert.rejects(syncPolicy.resynchronizeFromRoom("ws://unreachable-resync"));
        assert.equal(docPolicy.pendingOutboundChangeCount(), 2);

        // Live resynchronizeFromRoom(relay.url) returns the 2 rejectedChanges and converges with docA
        const resyncOutcome = await syncPolicy.resynchronizeFromRoom(relay.url);
        assert.equal(resyncOutcome.rejectedChanges.length, 2);
        assert.deepEqual(
          resyncOutcome.rejectedChanges.map((b) => bytesToLowerHex(b)),
          [bytesToLowerHex(c1.outboundChange), bytesToLowerHex(c2.outboundChange)],
        );
        assert.equal(resyncOutcome.snapshot.status, "connected");
        assert.equal(resyncOutcome.snapshot.lastTerminalNack, null);
        assert.equal(docPolicy.pendingOutboundChangeCount(), 0);
        assert.equal(docPolicy.visibleText(textIdHex), "Canonical Room");
        assert.equal(docPolicy.stateHashHex(), docA.stateHashHex());
      } finally {
        syncPolicy.dispose();
        docPolicy.free();
      }

      // Part 2: 100% live arcanine-relay terminal refusal (stale actor fork + dependent local edit -> Rejected -> resynchronizeFromRoom)
      const sharedActor = idHex(0x96);
      const baseSnapBytes = docA.snapshot().snapshotBlobBytes;
      const docLiveOnline = ArcaDocumentSession.fromSnapshot(baseSnapBytes, sharedActor);
      const docLiveStale = ArcaDocumentSession.fromSnapshot(baseSnapBytes, sharedActor);
      const syncOnline = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x97), document: docLiveOnline });
      const syncStale = new ArcaRelaySyncSession({ sessionIdHex: idHex(0x98), document: docLiveStale });

      try {
        await syncOnline.connect(relay.url);
        const onlineCommit = docLiveOnline.insertText(textIdHex, 14, " + CanonicalActorSeq1");
        await waitForCondition(
          () => syncOnline.getSnapshot().ackedChangeIdsHex.includes(onlineCommit.changeIdHex),
          5000,
          "online actor seq 1 acked",
        );
        syncOnline.disconnect();

        // Stale offline replica with the same actorId authors 2 conflicting causal changes
        const stale1 = docLiveStale.insertText(textIdHex, 14, " + DoomedSeq1");
        const stale2 = docLiveStale.insertText(textIdHex, 27, " + DoomedSeq2");
        await syncStale.connect(relay.url);

        await waitForCondition(
          () => syncStale.getSnapshot().status === "failed",
          5000,
          "live relay terminally refuses stale actor fork batch",
        );
        assert.equal(syncStale.getSnapshot().lastTerminalNack?.code, "Rejected");
        assert.equal(docLiveStale.pendingOutboundChangeCount(), 2);

        const liveResync = await syncStale.resynchronizeFromRoom(relay.url);
        assert.equal(liveResync.rejectedChanges.length, 2);
        assert.deepEqual(
          liveResync.rejectedChanges.map((b) => bytesToLowerHex(b)),
          [bytesToLowerHex(stale1.outboundChange), bytesToLowerHex(stale2.outboundChange)],
        );
        assert.equal(docLiveStale.pendingOutboundChangeCount(), 0);
        assert.equal(docLiveStale.visibleText(textIdHex), "Canonical Room + CanonicalActorSeq1");
        assert.equal(docLiveStale.stateHashHex(), docA.stateHashHex());

        // Subsequent commit on recovered replica uses actor seq 2 cleanly and syncs to docA!
        const postResync = docLiveStale.insertText(textIdHex, 35, " + RecoveredSeq2");
        await waitForCondition(
          () =>
            syncStale.getSnapshot().ackedChangeIdsHex.includes(postResync.changeIdHex) &&
            docA.stateHashHex() === docLiveStale.stateHashHex(),
          5000,
          "recovered replica commits seq 2 cleanly",
        );
        assert.equal(
          docA.visibleText(textIdHex),
          "Canonical Room + CanonicalActorSeq1 + RecoveredSeq2",
        );
      } finally {
        syncOnline.dispose();
        syncStale.dispose();
        docLiveOnline.free();
        docLiveStale.free();
      }
    } finally {
      syncA.dispose();
      docA.free();
      await relay.close();
    }
  });

  test("quiescent CatchUpBatch and SnapshotStart state_hash mismatches enter diverged status, survive Close, and halt outbound sends", async () => {
    // 1. Quiescent CatchUpBatch mismatch during connect() and catchUp()
    const doc1 = ArcaDocumentSession.create(runtimeIds(0xa1, 0xa2, 0xa3));
    const sock1 = new FakeRelaySocket();
    const sync1 = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xa4),
      document: doc1,
      webSocketFactory: () => sock1,
    });

    try {
      const connectOutcome = sync1.connect("ws://fake-diverged").then(
        () => null,
        (err: unknown) => err,
      );
      sock1.open();
      const hello = sock1.frame(0);
      await sock1.deliver(
        relayReply(hello, {
          ...fakeServerHelloPayload(doc1),
          stateHashHex: "ff".repeat(32),
        }),
      );
      const vs = sock1.frame(1);
      assert.equal(vs.payload.kind, "versionSummary");
      await sock1.deliver(
        createCatchUpBatchFrame({
          sessionIdHex: sync1.sessionIdHex,
          documentIdHex: sync1.documentIdHex,
          scopeIdHex: sync1.scopeIdHex,
          requestId: vs.requestId!,
          changes: [],
          done: true,
          stateHashHex: "ff".repeat(32),
        }),
      );

      const err = await connectOutcome;
      assert.ok(isArcaError(err) && err.code === "StateHashDiverged");
      assert.equal(sync1.getSnapshot().status, "diverged");
      sock1.close();
      assert.equal(sync1.getSnapshot().status, "diverged", "trailing Close must not overwrite diverged");

      const sentBeforeLocal = sock1.sent.length;
      doc1.createRootText();
      assert.equal(sock1.sent.length, sentBeforeLocal, "diverged session must not flush outbound changes");
    } finally {
      sync1.dispose();
      doc1.free();
    }

    // 2. SnapshotStart stateHashHex mismatch and on-demand catchUp() mismatch
    const doc2 = ArcaDocumentSession.create(runtimeIds(0xa5, 0xa6, 0xa7));
    const snapBytes = doc2.snapshot().snapshotBlobBytes;
    const blobHashHex = computeSnapshotBlobHashHex(snapBytes);
    const sock2 = new FakeRelaySocket();
    const sync2 = await connectToFakeRelay(doc2, sock2);

    try {
      const catchUpOutcome = sync2.catchUp("snapshot").then(
        () => null,
        (err: unknown) => err,
      );
      const vs2 = sock2.frame(sock2.sent.length - 1);
      assert.equal(vs2.payload.kind, "versionSummary");
      assert.equal(vs2.payload.mode, "snapshot");
      await sock2.deliver(
        createSnapshotStartFrame({
          sessionIdHex: sync2.sessionIdHex,
          documentIdHex: sync2.documentIdHex,
          scopeIdHex: sync2.scopeIdHex,
          requestId: vs2.requestId!,
          generation: 1,
          snapshotBlobHashHex: blobHashHex,
          totalBytes: snapBytes.byteLength,
          stateHashHex: "ee".repeat(32),
        }),
      );
      await sock2.deliver(
        createSnapshotChunkFrame({
          sessionIdHex: sync2.sessionIdHex,
          documentIdHex: sync2.documentIdHex,
          scopeIdHex: sync2.scopeIdHex,
          requestId: vs2.requestId!,
          offset: 0,
          data: snapBytes,
          done: true,
        }),
      );
      await sock2.deliver(
        createCatchUpBatchFrame({
          sessionIdHex: sync2.sessionIdHex,
          documentIdHex: sync2.documentIdHex,
          scopeIdHex: sync2.scopeIdHex,
          requestId: vs2.requestId!,
          changes: [],
          done: true,
          stateHashHex: doc2.stateHashHex(),
        }),
      );

      const err2 = await catchUpOutcome;
      assert.ok(isArcaError(err2) && err2.code === "StateHashDiverged");
      assert.equal(sync2.getSnapshot().status, "diverged");
    } finally {
      sync2.dispose();
      doc2.free();
    }
  });

  test("embedded snapshot catch-up bounds the announced byte length", async () => {
    const snapshotLimit = 64 * 1024 * 1024;
    for (const [totalBytes, expectedCode] of [
      [snapshotLimit, "InvalidCbor"],
      [snapshotLimit + 1, "LimitExceeded"],
    ] as const) {
      const doc = ArcaDocumentSession.create(runtimeIds(0xa5, 0xa6, 0xa7));
      const socket = new FakeRelaySocket();
      let retriesScheduled = 0;
      const sync = await connectToFakeRelay(doc, socket, {
        autoReconnect: true,
        retryScheduler: () => {
          retriesScheduled++;
          return () => {};
        },
      });

      try {
        const outcome = sync.catchUp("snapshot").then(
          () => null,
          (error: unknown) => error,
        );
        const summary = socket.frame(socket.sent.length - 1);
        const localChange = doc.createRootText();
        const localHash = doc.stateHashHex();
        const identity = {
          sessionIdHex: sync.sessionIdHex,
          documentIdHex: sync.documentIdHex,
          scopeIdHex: sync.scopeIdHex,
          requestId: summary.requestId!,
        };
        await socket.deliver(
          createSnapshotStartFrame({
            ...identity,
            generation: 1,
            snapshotBlobHashHex: "00".repeat(32),
            totalBytes,
            stateHashHex: localHash,
          }),
        );

        assert.equal(
          sync.getSnapshot().status,
          totalBytes === snapshotLimit ? "connected" : "failed",
        );
        // No snapshot chunks are sent. Only the accepted announcement can reach this incomplete-stream check.
        await socket.deliver(
          createCatchUpBatchFrame({
            ...identity,
            changes: [],
            done: true,
            stateHashHex: localHash,
          }),
        );
        const error = await outcome;
        assert.ok(isArcaError(error) && error.code === expectedCode);
        assert.equal(sync.getSnapshot().status, "failed");
        assert.equal(doc.stateHashHex(), localHash);
        assert.deepEqual(doc.drainOutboundChanges(), [localChange.outboundChange]);
        assert.equal(retriesScheduled, 0);
      } finally {
        sync.dispose();
        doc.free();
      }
    }
  });

  test("arcanine-relay --provider filesystem recovers snapshots and tail changes across process restart", async () => {
    const tempDir = mkdtempSync(join(tmpdir(), "arcanine-rm5d-ts-fs-"));
    const documentIdHex = idHex(0xb8);
    const scopeIdHex = idHex(0xb9);
    const fsArgs = [
      "--provider",
      "filesystem",
      "--data-dir",
      tempDir,
      "--snapshot-every",
      "2",
    ];

    let relay1 = await startLiveRelayServer(documentIdHex, scopeIdHex, fsArgs);
    const docA = ArcaDocumentSession.create({ documentIdHex, scopeIdHex, actorIdHex: idHex(0xba) });
    const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0xbb), document: docA });
    let textIdHex = "";
    let expectedHash = "";

    try {
      await syncA.connect(relay1.url);
      textIdHex = docA.createRootText().created[0]!.idHex;
      docA.insertText(textIdHex, 0, "Durable");
      docA.insertText(textIdHex, 7, " Across");
      const finalCommit = docA.insertText(textIdHex, 14, " Restart");
      await waitForCondition(
        () => syncA.getSnapshot().ackedChangeIdsHex.includes(finalCommit.changeIdHex),
        5000,
        "filesystem relay acked commits",
      );
      await new Promise((r) => setTimeout(r, 40));
      expectedHash = docA.stateHashHex();
      syncA.disconnect();
      await relay1.close();

      // Restart fresh arcanine-relay process on the same --data-dir
      const relay2 = await startLiveRelayServer(documentIdHex, scopeIdHex, fsArgs);
      const docRecovered = ArcaDocumentSession.create({
        documentIdHex,
        scopeIdHex,
        actorIdHex: idHex(0xbc),
      });
      const syncRecovered = new ArcaRelaySyncSession({
        sessionIdHex: idHex(0xbd),
        document: docRecovered,
      });
      try {
        await syncRecovered.connect(relay2.url);
        assert.equal(docRecovered.visibleText(textIdHex), "Durable Across Restart");
        assert.equal(docRecovered.stateHashHex(), expectedHash);
      } finally {
        syncRecovered.dispose();
        docRecovered.free();
        await relay2.close();
      }
    } finally {
      syncA.dispose();
      docA.free();
      await relay1.close();
      rmSync(tempDir, { recursive: true, force: true });
    }
  });
});

describe("RM5 fix pass: B2, M2, M3, m1, m2", () => {
  test("B2: computeChangeIdHex, extractSnapshotCoverage, non-destructive replaceFromSnapshot, and quiescent mixed-ahead divergence detection", async () => {
    const computeChangeIdHex = CollabModule.computeChangeIdHex;
    const extractSnapshotCoverage = CollabModule.extractSnapshotCoverage;
    assert.equal(typeof computeChangeIdHex, "function", "computeChangeIdHex must be exported");
    assert.equal(
      typeof extractSnapshotCoverage,
      "function",
      "extractSnapshotCoverage must be exported",
    );

    // Verify client bundle also re-exports computeChangeIdHex & extractSnapshotCoverage with zero WASM/Node builtins
    const clientExports = require("./thin_client") as Record<string, unknown>;
    assert.equal(typeof clientExports.computeChangeIdHex, "function");
    assert.equal(typeof clientExports.extractSnapshotCoverage, "function");

    const docId = idHex(0xc1);
    const scopeId = idHex(0xc2);
    const actorA = idHex(0xc3);
    const actorB = idHex(0xc4);
    const forkActor = idHex(0xc5);

    const docBase = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: actorA,
    });
    const docFork1 = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: forkActor,
    });
    const docFork2 = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: forkActor,
    });

    try {
      const rootCommit = docBase.createRootText();
      const textIdHex = rootCommit.created[0]!.idHex;
      const baseInsert = docBase.insertText(textIdHex, 0, "Hello");
      assert.equal(
        computeChangeIdHex!(rootCommit.outboundChange),
        rootCommit.changeIdHex,
      );
      assert.equal(
        computeChangeIdHex!(baseInsert.outboundChange),
        baseInsert.changeIdHex,
      );

      // Produce a quarantined actor fork in docBase to verify quarantinedHex extraction
      docFork1.applyChange(rootCommit.outboundChange);
      docFork2.applyChange(rootCommit.outboundChange);
      const forkC1 = docFork1.insertText(textIdHex, 0, "F1");
      const forkC2 = docFork2.insertText(textIdHex, 0, "F2");
      docBase.applyChange(forkC1.outboundChange);
      docBase.applyChange(forkC2.outboundChange);

      const covWithFork = extractSnapshotCoverage!(
        docBase.snapshot().snapshotBlobBytes,
      );
      assert.equal(covWithFork.actorClock.get(`${actorA}:1`), rootCommit.changeIdHex);
      assert.equal(covWithFork.actorClock.get(`${actorA}:2`), baseInsert.changeIdHex);
      const loserHex =
        forkC1.changeIdHex > forkC2.changeIdHex
          ? forkC1.changeIdHex
          : forkC2.changeIdHex;
      assert.equal(covWithFork.quarantinedHex.has(loserHex), true);

      // Non-destructive replaceFromSnapshot must reject before swapping runtime when pre-existing
      // committed actorClock entries are missing or expected hashes mismatch!
      const serverDoc = ArcaDocumentSession.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: actorA,
      });
      const localDoc = ArcaDocumentSession.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: actorB,
      });
      try {
        const srvRoot = serverDoc.createRootText();
        const srvTextId = srvRoot.created[0]!.idHex;
        const srvBase = serverDoc.insertText(srvTextId, 0, "ServerBase");
        localDoc.applyChange(srvRoot.outboundChange);
        localDoc.applyChange(srvBase.outboundChange);
        // Simulate an already-flushed/drained committed change on localDoc that server snapshot lacks:
        localDoc.insertText(srvTextId, 10, " + LocalCommitted");
        localDoc.drainOutboundChanges();
        const localHashBefore = localDoc.stateHashHex();
        const localTextBefore = localDoc.visibleText(srvTextId);

        const replaceFn = localDoc.replaceFromSnapshot.bind(localDoc) as unknown as (
          snap: Uint8Array,
          tail?: readonly Uint8Array[],
          local?: readonly Uint8Array[],
          opts?: {
            readonly expectedSnapshotStateHashHex?: string;
            readonly expectedTailStateHashHex?: string;
            readonly requireNonDestructive?: boolean;
          },
        ) => unknown;

        assert.throws(
          () =>
            replaceFn(serverDoc.snapshot().snapshotBlobBytes, [], [], {
              requireNonDestructive: true,
            }),
          (err: unknown) => isArcaError(err) && err.code === "StateHashDiverged",
        );
        assert.equal(localDoc.stateHashHex(), localHashBefore);
        assert.equal(localDoc.visibleText(srvTextId), localTextBefore);

        assert.throws(
          () =>
            replaceFn(serverDoc.snapshot().snapshotBlobBytes, [], [], {
              expectedSnapshotStateHashHex: "aa".repeat(32),
            }),
          (err: unknown) => isArcaError(err) && err.code === "StateHashDiverged",
        );
        assert.equal(localDoc.stateHashHex(), localHashBefore);

        // Over FakeRelaySocket, non-resync snapshot catch-up that would drop localDoc's committed history enters "diverged" without clobbering localDoc!
        const fakeSock = new FakeRelaySocket();
        const syncLocal = new ArcaRelaySyncSession({
          sessionIdHex: idHex(0xc6),
          document: localDoc,
          webSocketFactory: () => fakeSock,
        });
        try {
          const snapBytes = serverDoc.snapshot().snapshotBlobBytes;
          const connectP = syncLocal.connect("ws://fake-b2-snap").then(
            () => null,
            (e: unknown) => e,
          );
          fakeSock.open();
          const hello = fakeSock.frame(0);
          await fakeSock.deliver(
            relayReply(hello, {
              ...fakeServerHelloPayload(localDoc),
              stateHashHex: serverDoc.stateHashHex(),
            }),
          );
          const vs = fakeSock.frame(1);
          await fakeSock.deliver(
            createSnapshotStartFrame({
              sessionIdHex: syncLocal.sessionIdHex,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: vs.requestId!,
              generation: 1,
              snapshotBlobHashHex: computeSnapshotBlobHashHex(snapBytes),
              totalBytes: snapBytes.byteLength,
              stateHashHex: serverDoc.stateHashHex(),
            }),
          );
          await fakeSock.deliver(
            createSnapshotChunkFrame({
              sessionIdHex: syncLocal.sessionIdHex,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: vs.requestId!,
              offset: 0,
              data: snapBytes,
              done: true,
            }),
          );
          await fakeSock.deliver(
            createCatchUpBatchFrame({
              sessionIdHex: syncLocal.sessionIdHex,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: vs.requestId!,
              changes: [],
              done: true,
              stateHashHex: serverDoc.stateHashHex(),
            }),
          );
          const connectErr = await connectP;
          assert.ok(isArcaError(connectErr) && connectErr.code === "StateHashDiverged");
          assert.equal(syncLocal.getSnapshot().status, "diverged");
          assert.equal(localDoc.visibleText(srvTextId), localTextBefore);
        } finally {
          syncLocal.dispose();
        }
      } finally {
        serverDoc.free();
        localDoc.free();
      }

      // pendingQuiescentCheck: delta catch-up while pendingOutboundChangeCount > 0 triggers post-Ack catchUp("auto") and catches mixed-ahead divergence!
      const qDoc = ArcaDocumentSession.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: idHex(0xc7),
      });
      const qSock = new FakeRelaySocket();
      const qSync = new ArcaRelaySyncSession({
        sessionIdHex: idHex(0xc8),
        document: qDoc,
        webSocketFactory: () => qSock,
      });
      try {
        const pendingLocal = qDoc.createRootText();
        assert.equal(qDoc.pendingOutboundChangeCount(), 1);
        const qConnect = qSync.connect("ws://fake-b2-quiescent");
        qSock.open();
        const hello = qSock.frame(0);
        await qSock.deliver(
          relayReply(hello, {
            ...fakeServerHelloPayload(qDoc),
            stateHashHex: "bb".repeat(32),
          }),
        );
        const vs1 = qSock.frame(1);
        assert.equal(vs1.payload.kind, "versionSummary");
        await qSock.deliver(
          createCatchUpBatchFrame({
            sessionIdHex: qSync.sessionIdHex,
            documentIdHex: docId,
            scopeIdHex: scopeId,
            requestId: vs1.requestId!,
            changes: [],
            done: true,
            stateHashHex: "bb".repeat(32),
          }),
        );
        await qConnect;
        assert.equal(qSync.getSnapshot().status, "connected");
        // Outbound ChangeBatch was flushed right after catch-up:
        const flushedBatch = qSock.frame(2);
        assert.equal(flushedBatch.payload.kind, "changeBatch");
        // Deliver Ack -> session becomes quiescent -> must immediately emit follow-up VersionSummary!
        await qSock.deliver(
          relayReply(flushedBatch, {
            kind: "ack",
            durableIdsHex: [pendingLocal.changeIdHex],
            existingIdsHex: [],
          }),
        );
        assert.ok(
          qSock.sent.length >= 4,
          "quiescent Ack after non-quiescent delta catch-up must trigger follow-up VersionSummary",
        );
        const vs2 = qSock.frame(3);
        assert.equal(vs2.payload.kind, "versionSummary");
        await qSock.deliver(
          createCatchUpBatchFrame({
            sessionIdHex: qSync.sessionIdHex,
            documentIdHex: docId,
            scopeIdHex: scopeId,
            requestId: vs2.requestId!,
            changes: [],
            done: true,
            stateHashHex: "cc".repeat(32),
          }),
        );
        assert.equal(qSync.getSnapshot().status, "diverged");
      } finally {
        qSync.dispose();
        qDoc.free();
      }
    } finally {
      docBase.free();
      docFork1.free();
      docFork2.free();
    }
  });

  test("M2: replaceFromSnapshot re-validates, clamps, and evicts deleted-text trackedSelections without throwing InvalidRange", () => {
    const docId = idHex(0xd0);
    const scopeId = idHex(0xd1);
    const docCanon = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0xd2),
    });
    const docLocal = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0xd3),
    });

    try {
      const rootCommit = docCanon.createRootText();
      const sharedTextId = rootCommit.created[0]!.idHex;
      const baseInsert = docCanon.insertText(sharedTextId, 0, "Hello world");

      docLocal.applyChange(rootCommit.outboundChange);
      docLocal.applyChange(baseInsert.outboundChange);

      // Author unaccepted local tail + an ephemeral local-only root text on docLocal
      docLocal.insertText(sharedTextId, 11, " + LocalTail");
      const ephemeralTextId = docLocal.createRootText().created[0]!.idHex;
      docLocal.insertText(ephemeralTextId, 0, "LocalOnly");

      // Anchor selections on atoms that will NOT exist after restoring docCanon's snapshot!
      docLocal.setTrackedSelectionScalar(sharedTextId, {
        startScalar: 14,
        endScalar: 23,
      });
      docLocal.setTrackedSelectionScalar(ephemeralTextId, {
        startScalar: 0,
        endScalar: 9,
      });

      // Canon advances with a prefix "⚡"
      docCanon.insertText(sharedTextId, 0, "⚡");
      docLocal.replaceFromSnapshot(docCanon.snapshot().snapshotBlobBytes);

      // Ephemeral text was evicted -> returns {0, 0} instead of throwing InvalidRange!
      assert.deepEqual(docLocal.trackedSelectionScalar(ephemeralTextId), {
        startScalar: 0,
        endScalar: 0,
      });
      // Shared text ("⚡Hello world", 12 scalars) selection clamped from [14, 23] to [12, 12] with valid anchors!
      assert.deepEqual(docLocal.trackedSelectionScalar(sharedTextId), {
        startScalar: 12,
        endScalar: 12,
      });
    } finally {
      docCanon.free();
      docLocal.free();
    }
  });

  test("M3: bufferedFanout apply error during catch-up rejects Promise and post-handshake inbound error fails closed", async () => {
    // 1. Corrupt change in bufferedFanout during catch-up rejects connect() and fails session
    {
      const doc = ArcaDocumentSession.create(runtimeIds(0xe1, 0xe2, 0xe3));
      const sock = new FakeRelaySocket();
      const sync = new ArcaRelaySyncSession({
        sessionIdHex: idHex(0xe4),
        document: doc,
        webSocketFactory: () => sock,
      });
      try {
        const connectOutcome = sync.connect("ws://fake-m3-fanout").then(
          () => null,
          (err: unknown) => err,
        );
        sock.open();
        const hello = sock.frame(0);
        await sock.deliver(
          relayReply(hello, {
            ...fakeServerHelloPayload(doc),
            stateHashHex: "11".repeat(32),
          }),
        );
        const vs = sock.frame(1);
        await sock.deliver(
          createPresenceUpdateFrame({
            sessionIdHex: idHex(0xe5),
            documentIdHex: sync.documentIdHex,
            scopeIdHex: sync.scopeIdHex,
            sequence: 1,
            body: new Uint8Array([7]),
          }),
        );
        await sock.deliver(
          createChangeBatchFrame({
            sessionIdHex: sync.sessionIdHex,
            documentIdHex: sync.documentIdHex,
            scopeIdHex: sync.scopeIdHex,
            requestId: 50,
            changes: [new Uint8Array([0xff, 0x00])],
          }),
        );
        await sock.deliver(
          createCatchUpBatchFrame({
            sessionIdHex: sync.sessionIdHex,
            documentIdHex: sync.documentIdHex,
            scopeIdHex: sync.scopeIdHex,
            requestId: vs.requestId!,
            changes: [],
            done: true,
            stateHashHex: doc.stateHashHex(),
          }),
        );
        let timer: ReturnType<typeof setTimeout> | null = null;
        const caughtErr = await Promise.race([
          connectOutcome,
          new Promise<never>((_, reject) => {
            timer = setTimeout(
              () => reject(new Error("connect() hung on bufferedFanout error")),
              250,
            );
          }),
        ]);
        if (timer !== null) {
          clearTimeout(timer);
        }
        assert.ok(isArcaError(caughtErr));
        assert.equal(sync.getSnapshot().status, "failed");
        assert.equal(sock.readyState, 3);
        assert.deepEqual(sync.getSnapshot().peerPresence, {});
      } finally {
        sync.dispose();
        doc.free();
      }
    }

    // 2. Post-handshake malformed binary frame tears down socket, clears presence, requeues in-flight, and sets status === "failed"
    {
      const doc = ArcaDocumentSession.create(runtimeIds(0xe6, 0xe7, 0xe8));
      const sock = new FakeRelaySocket();
      const sync = await connectToFakeRelay(doc, sock);
      try {
        await sock.deliver(
          createPresenceUpdateFrame({
            sessionIdHex: idHex(0xe9),
            documentIdHex: sync.documentIdHex,
            scopeIdHex: sync.scopeIdHex,
            sequence: 1,
            body: new Uint8Array([1, 2]),
          }),
        );
        doc.createRootText();
        assert.equal(sync.getSnapshot().inFlightRequestCount, 1);

        await sock.deliverRaw(new Uint8Array([0xff]));
        assert.equal(sync.getSnapshot().status, "failed");
        assert.equal(sock.readyState, 3);
        assert.deepEqual(sync.getSnapshot().peerPresence, {});
        assert.equal(sync.getSnapshot().inFlightRequestCount, 0);
        assert.equal(doc.pendingOutboundChangeCount(), 1);
      } finally {
        sync.dispose();
        doc.free();
      }
    }
  });

  test("m1: post-handshake inbound frame with mismatched document_id or scope_id fails closed", async () => {
    for (const wrongField of ["document", "scope"] as const) {
      const doc = ArcaDocumentSession.create(runtimeIds(0xf1, 0xf2, 0xf3));
      const sock = new FakeRelaySocket();
      const sync = await connectToFakeRelay(doc, sock);
      try {
        await sock.deliver(
          createPresenceUpdateFrame({
            sessionIdHex: idHex(0xf4),
            documentIdHex: sync.documentIdHex,
            scopeIdHex: sync.scopeIdHex,
            sequence: 1,
            body: new Uint8Array([5]),
          }),
        );
        doc.createRootText();
        assert.equal(sync.getSnapshot().inFlightRequestCount, 1);

        await sock.deliver(
          createPingFrame({
            sessionIdHex: sync.sessionIdHex,
            documentIdHex:
              wrongField === "document" ? idHex(0x99) : sync.documentIdHex,
            scopeIdHex:
              wrongField === "scope" ? idHex(0x98) : sync.scopeIdHex,
            requestId: 77,
          }),
        );
        assert.equal(sync.getSnapshot().status, "failed");
        assert.equal(sock.readyState, 3);
        assert.deepEqual(sync.getSnapshot().peerPresence, {});
        assert.equal(sync.getSnapshot().inFlightRequestCount, 0);
        assert.equal(doc.pendingOutboundChangeCount(), 1);
      } finally {
        sync.dispose();
        doc.free();
      }
    }
  });

  test("m2: draining non-empty bufferedFanout at end of catch-up updates quiescent serverStateHashHex", async () => {
    const docId = idHex(0xf5);
    const scopeId = idHex(0xf6);
    const docAuthor = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0xf7),
    });
    const docClient = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0xf8),
    });
    const sock = new FakeRelaySocket();
    const syncClient = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xf9),
      document: docClient,
      webSocketFactory: () => sock,
    });

    try {
      const c1 = docAuthor.createRootText();
      const textIdHex = c1.created[0]!.idHex;
      const baseHashAfterC1 = docAuthor.stateHashHex();
      const c2 = docAuthor.insertText(textIdHex, 0, "Buffered Fanout Text");
      const hashAfterC2 = docAuthor.stateHashHex();

      const connectP = syncClient.connect("ws://fake-m2");
      sock.open();
      const hello = sock.frame(0);
      await sock.deliver(
        relayReply(hello, {
          ...fakeServerHelloPayload(docClient),
          stateHashHex: baseHashAfterC1,
        }),
      );
      const vs = sock.frame(1);
      // Concurrent fan-out arrives while catch-up is active
      await sock.deliver(
        createChangeBatchFrame({
          sessionIdHex: syncClient.sessionIdHex,
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: 88,
          changes: [c2.outboundChange],
        }),
      );
      await sock.deliver(
        createCatchUpBatchFrame({
          sessionIdHex: syncClient.sessionIdHex,
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: vs.requestId!,
          changes: [c1.outboundChange],
          done: true,
          stateHashHex: baseHashAfterC1,
        }),
      );
      const snap = await connectP;
      assert.equal(docClient.visibleText(textIdHex), "Buffered Fanout Text");
      assert.equal(snap.serverStateHashHex, hashAfterC2);
      assert.equal(syncClient.getSnapshot().serverStateHashHex, docClient.stateHashHex());
    } finally {
      syncClient.dispose();
      docAuthor.free();
      docClient.free();
    }
  });
});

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
            resolve({ url: wsUrl, close: cleanup });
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

describe("RM12c WASM-free Plate.js v53 bridge", () => {
  test("manifestJsonToCborValue, flattenClassicPlateLists, and nestClassicPlateLists handle nested lists, start offsets, task checkboxes, Unicode emoji scalars, and non-integer rejections", () => {
    // Verify client and root exports are identical function references
    assert.equal(clientManifestJsonToCborValue, manifestJsonToCborValue);
    assert.equal(clientFlattenLists, flattenClassicPlateLists);
    assert.equal(clientNestLists, nestClassicPlateLists);
    assert.equal(clientImportPlate, importPlateDocumentToThinClient);
    assert.equal(clientExportPlate, exportThinClientToPlateDocument);
    assert.equal(typeof CollabModule.manifestJsonToCborValue, "function");
    assert.equal(typeof CollabModule.flattenClassicPlateLists, "function");
    assert.equal(typeof CollabModule.nestClassicPlateLists, "function");
    assert.equal(typeof CollabModule.importPlateDocumentToThinClient, "function");
    assert.equal(typeof CollabModule.exportThinClientToPlateDocument, "function");

    // Type-surface smoke check on public Plate bridge interfaces
    const _primitiveCheck: PlateJsonPrimitive = null;
    const _leafCheck: PlateTextLeaf = { text: "ok", bold: true };
    const _descCheck: PlateDescendant = _leafCheck;
    const _fmtCheck: PlateListExportFormat = "classic";
    void _primitiveCheck;
    void _descCheck;
    void _fmtCheck;

    const sampleJson: PlateJsonValue = {
      z_flag: true,
      a_null: null,
      count: -42,
      items: ["alpha", 0, false],
      skipped: undefined,
    };
    const cborVal = manifestJsonToCborValue(sampleJson);
    const decodedCbor = decodeCborRoot(encodeCborValue(cborVal));
    assert.equal(decodedCbor.kind, "map");
    assert.equal(decodedCbor.value.length, 4);

    for (const badNum of [1.5, -0.25, Number.NaN, Number.POSITIVE_INFINITY]) {
      assert.throws(
        () => manifestJsonToCborValue(badNum),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "InvalidArgument" &&
          /decimal|ADR-0023/i.test(err.message),
      );
    }

    const classicNodes: PlateElement[] = [
      {
        type: "p",
        children: [{ text: "Intro 🚀 paragraph" }],
      },
      {
        type: "ul",
        children: [
          {
            type: "li",
            children: [
              { type: "lic", children: [{ text: "🚀 Top bullet" }] },
              {
                type: "ol",
                start: 4,
                children: [
                  {
                    type: "li",
                    children: [
                      { type: "lic", children: [{ text: "🎯 Step four", bold: true }] },
                    ],
                  },
                  {
                    type: "li",
                    children: [{ type: "lic", children: [{ text: "Step five" }] }],
                  },
                ],
              },
            ],
          },
          {
            type: "li",
            checked: true,
            children: [{ type: "lic", children: [{ text: "Done task" }] }],
          },
          {
            type: "li",
            checked: false,
            children: [{ type: "lic", children: [{ text: "Pending task" }] }],
          },
        ],
      },
      {
        type: "action_item",
        checked: true,
        children: [{ text: "Action item check" }],
      },
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 0,
        children: [{ text: "Explicit indent zero preserved" }],
      },
    ];

    const flattened = flattenClassicPlateLists(classicNodes);
    assert.deepEqual(flattened, [
      {
        type: "p",
        children: [{ text: "Intro 🚀 paragraph" }],
      },
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 1,
        children: [{ text: "🚀 Top bullet" }],
      },
      {
        type: "p",
        listType: "numbered",
        listStyleType: "decimal",
        indent: 2,
        listStart: 4,
        children: [{ text: "🎯 Step four", bold: true }],
      },
      {
        type: "p",
        listType: "numbered",
        listStyleType: "decimal",
        indent: 2,
        children: [{ text: "Step five" }],
      },
      {
        type: "p",
        listType: "task",
        listStyleType: "todo",
        indent: 1,
        checked: true,
        children: [{ text: "Done task" }],
      },
      {
        type: "p",
        listType: "task",
        listStyleType: "todo",
        indent: 1,
        checked: false,
        children: [{ text: "Pending task" }],
      },
      {
        type: "p",
        listType: "task",
        listStyleType: "todo",
        indent: 1,
        checked: true,
        children: [{ text: "Action item check" }],
      },
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 0,
        children: [{ text: "Explicit indent zero preserved" }],
      },
    ]);
    // Idempotence on already-flat indent-list nodes
    assert.deepEqual(flattenClassicPlateLists(flattened), flattened);

    // Classic list round-trip on the nested ul + intro paragraph slice
    const classicRoundTripSlice = classicNodes.slice(0, 2);
    assert.deepEqual(
      nestClassicPlateLists(flattenClassicPlateLists(classicRoundTripSlice)),
      classicRoundTripSlice,
    );

    // ADR-0023 decision 3: non-list-capable flow block inside li is rejected, never dropped
    assert.throws(
      () =>
        flattenClassicPlateLists([
          {
            type: "ul",
            children: [
              {
                type: "li",
                children: [
                  {
                    type: "table",
                    children: [],
                  },
                ],
              },
            ],
          },
        ]),
      (err: unknown) => isArcaError(err) && err.code === "InvalidArgument",
    );
  });

  test("plate_v53_bridge_imports_and_exports_irrumpe_document_and_custom_blocks", async () => {
    // 1. Bundle & CJS closure zero-WASM + zero-Node-builtin check
    const forbiddenWasm = /collab_wasm|WebAssembly|WasmRuntime|__arca_web_wasm/;
    const forbiddenNode = /['"]node:[^'"]+['"]|\bBuffer\b/;
    const clientBundlePath = join(__dirname, "../dist/client.bundle.mjs");
    const browserBundlePath = join(__dirname, "../dist/browser.bundle.mjs");
    const clientBundleSrc = readFileSync(clientBundlePath, "utf8");
    assert.doesNotMatch(clientBundleSrc, forbiddenWasm);
    assert.doesNotMatch(clientBundleSrc, forbiddenNode);

    const plateJsSrc = readFileSync(join(__dirname, "../dist/plate_bridge.js"), "utf8");
    assert.doesNotMatch(plateJsSrc, forbiddenWasm);
    assert.doesNotMatch(plateJsSrc, forbiddenNode);

    const clientBundleExports = (await (importEsm as unknown as (
      u: string,
    ) => Promise<Record<string, unknown>>)(pathToFileURL(clientBundlePath).href));
    const browserBundleExports = (await (importEsm as unknown as (
      u: string,
    ) => Promise<Record<string, unknown>>)(pathToFileURL(browserBundlePath).href));
    for (const fnName of [
      "manifestJsonToCborValue",
      "flattenClassicPlateLists",
      "nestClassicPlateLists",
      "importPlateDocumentToThinClient",
      "exportThinClientToPlateDocument",
    ]) {
      assert.equal(typeof clientBundleExports[fnName], "function", `client.bundle.mjs exports ${fnName}`);
      assert.equal(typeof browserBundleExports[fnName], "function", `browser.bundle.mjs exports ${fnName}`);
    }

    // 2. Live arcanine-relay --multi-room --max-rooms 8 E2E test
    const relay = await startMultiRoomLiveRelayServer(["--max-rooms", "8"]);
    const doc1 = idHex(0xa1);
    const scope1 = idHex(0xb1);
    const doc2 = idHex(0xa2);
    const scope2 = idHex(0xb2);

    const importerClient = new ArcaThinClient({ documentIdHex: doc1, scopeIdHex: scope1 });
    const readerClient = new ArcaThinClient({ documentIdHex: doc1, scopeIdHex: scope1 });
    const otherDocClient = new ArcaThinClient({ documentIdHex: doc2, scopeIdHex: scope2 });

    const pageBreakAdapter: CustomPlateBlockAdapter = {
      plateType: "page_break",
      arcaTypeId: "irrumpe.page-break",
      schemaVersion: 1,
      manifest: {
        manifest_format: 1,
        type_id: "irrumpe.page-break",
        schema_version: 1,
        state_profile: "core.generic.v1",
        fields: {},
        slots: {},
        commands: [
          { name: "create", runtime_command: "CreateComponent", atomic: true },
          { name: "attach", runtime_command: "AttachComponent", atomic: true },
          { name: "move", runtime_command: "MoveComponent", atomic: true },
          { name: "detach", runtime_command: "DetachComponent", atomic: true },
          { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
          { name: "restore", runtime_command: "RestoreComponent", atomic: true },
        ],
        anchors: [],
        capabilities: [],
        migration_policy: "explicit_only",
      },
      toArca: (): CustomPlateBlockImportPlan => ({
        typeId: "irrumpe.page-break",
        schemaVersion: 1,
      }),
      fromArca: () => ({
        type: "page_break",
        children: [{ text: "" }],
      }),
    };

    const bookmarkAdapter: CustomPlateBlockAdapter = {
      plateType: "bookmark",
      arcaTypeId: "irrumpe.bookmark",
      schemaVersion: 1,
      manifest: {
        manifest_format: 1,
        type_id: "irrumpe.bookmark",
        schema_version: 1,
        state_profile: "core.generic.v1",
        fields: {
          title: {
            kind: "profile_state",
            state_class: "replicated",
            required: false,
            immutable: false,
            value_schema: { type: "text", max_bytes: 512 },
          },
          url: {
            kind: "profile_state",
            state_class: "replicated",
            required: true,
            immutable: false,
            value_schema: { type: "text", max_bytes: 2048 },
          },
        },
        slots: {},
        commands: [
          { name: "create", runtime_command: "CreateComponent", atomic: true },
          { name: "attach", runtime_command: "AttachComponent", atomic: true },
          { name: "move", runtime_command: "MoveComponent", atomic: true },
          { name: "detach", runtime_command: "DetachComponent", atomic: true },
          { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
          { name: "restore", runtime_command: "RestoreComponent", atomic: true },
          { name: "set_field", runtime_command: "SetField", atomic: true },
        ],
        anchors: [],
        capabilities: [],
        migration_policy: "explicit_only",
      },
      toArca: (element): CustomPlateBlockImportPlan => {
        const fields: Array<readonly [string, CborValue]> = [
          ["url", Cbor.text(String(element.url ?? ""))],
        ];
        if (typeof element.title === "string") {
          fields.push(["title", Cbor.text(element.title)]);
        }
        return {
          typeId: "irrumpe.bookmark",
          schemaVersion: 1,
          initialFields: fields,
        };
      },
      fromArca: ({ component }) => {
        const urlField = component.fields.get("url");
        const titleField = component.fields.get("title");
        const url =
          urlField?.kind === "value" && urlField.isSet && urlField.value.kind === "text"
            ? urlField.value.value
            : "";
        const title =
          titleField?.kind === "value" && titleField.isSet && titleField.value.kind === "text"
            ? titleField.value.value
            : undefined;
        return {
          type: "bookmark",
          url,
          ...(title !== undefined ? { title } : {}),
          children: [{ text: "" }],
        };
      },
    };

    const customBlocks = [pageBreakAdapter, bookmarkAdapter] as const;

    const classicListBlock: PlateElement = {
      type: "ul",
      children: [
        {
          type: "li",
          children: [
            { type: "lic", children: [{ text: "Parent bullet" }] },
            {
              type: "ol",
              start: 3,
              children: [
                {
                  type: "li",
                  children: [{ type: "lic", children: [{ text: "Nested step 3" }] }],
                },
                {
                  type: "li",
                  children: [{ type: "lic", children: [{ text: "Nested step 4" }] }],
                },
              ],
            },
          ],
        },
        {
          type: "li",
          checked: true,
          children: [{ type: "lic", children: [{ text: "Checked task item" }] }],
        },
      ],
    };

    const irrumpeInputDoc: PlateElement[] = [
      {
        type: "h1",
        textAlign: "center",
        lineHeight: 1.5,
        children: [{ text: "Irrumpe Specification 🚀" }],
      },
      {
        type: "p",
        indent: 1,
        textIndent: -1,
        children: [
          { text: "🚀 " },
          {
            text: "BoldRed",
            bold: true,
            underline: true,
            strikethrough: true,
            highlight: true,
            color: "#E11D48",
            backgroundColor: "#FFF1F2",
            fontSize: "14px",
            fontFamily: "Inter",
          },
          { text: " " },
          { text: "fn()", code: true, kbd: true },
          { text: " x" },
          { text: "2", superscript: true },
          { text: "y", subscript: true },
          { text: " " },
          {
            type: "a",
            url: "https://irrumpe.app",
            target: "_blank",
            children: [{ text: "Irrumpe", italic: true }],
          },
          { text: " by " },
          {
            type: "mention",
            kind: "user",
            id: "42",
            title: "Pancho",
            children: [{ text: "" }],
          },
          { text: " on " },
          {
            type: "date",
            date: "2026-11-18",
            children: [{ text: "" }],
          },
          { text: " eq " },
          {
            type: "inline_equation",
            texExpression: "x^2 + y^2",
            children: [{ text: "" }],
          },
          { text: " ref" },
          {
            type: "footnote_ref",
            identifier: "fn-1",
            children: [{ text: "" }],
          },
        ],
      },
      classicListBlock,
      {
        type: "blockquote",
        children: [{ type: "p", children: [{ text: "Quoted design principle" }] }],
      },
      {
        type: "callout",
        variant: "info",
        icon: "💡",
        backgroundColor: "#FFF8E1",
        children: [{ type: "p", children: [{ text: "Zero WASM in browser client" }] }],
      },
      {
        type: "toggle",
        summary: [{ text: "Toggle summary" }],
        children: [{ type: "p", children: [{ text: "Toggle body paragraph" }] }],
      },
      {
        type: "code_block",
        lang: "rust",
        children: [
          { type: "code_line", children: [{ text: "fn main() {" }] },
          { type: "code_line", children: [{ text: "    println!(\"arca\"); }" }] },
        ],
      },
      {
        type: "column_group",
        children: [
          {
            type: "column",
            width: "50%",
            children: [{ type: "p", children: [{ text: "Left column" }] }],
          },
          {
            type: "column",
            width: "50%",
            children: [{ type: "p", children: [{ text: "Right column" }] }],
          },
        ],
      },
      {
        type: "table",
        marginLeft: 12,
        colSizes: [200, 320],
        children: [
          {
            type: "tr",
            size: 36,
            children: [
              {
                type: "th",
                background: "#F3F4F6",
                children: [{ type: "p", children: [{ text: "Service" }] }],
              },
              {
                type: "th",
                background: "#F3F4F6",
                children: [{ type: "p", children: [{ text: "Status" }] }],
              },
            ],
          },
          {
            type: "tr",
            children: [
              {
                type: "td",
                children: [{ type: "p", children: [{ text: "arcanine-relay" }] }],
              },
              {
                type: "td",
                children: [{ type: "p", children: [{ text: "online" }] }],
              },
            ],
          },
        ],
      },
      {
        type: "img",
        url: "https://irrumpe.app/diagram.png",
        width: 480,
        align: "center",
        caption: [{ text: "Architecture diagram", italic: true }],
        children: [{ text: "" }],
      },
      {
        type: "media_embed",
        url: "https://player.example.com/v/1",
        sourceKind: "iframe",
        children: [{ text: "" }],
      },
      {
        type: "equation",
        texExpression: "\\sum_{i=1}^n i",
        children: [{ text: "" }],
      },
      {
        type: "excalidraw",
        appState: { viewBackgroundColor: "#ffffff", gridSize: 20 },
        elements: [{ id: "rect-1", type: "rectangle", index: "a0", width: 100 }],
        children: [{ text: "" }],
      },
      {
        type: "footnote_definition",
        identifier: "fn-1",
        children: [{ type: "p", children: [{ text: "Footnote body text." }] }],
      },
      {
        type: "hr",
        children: [{ text: "" }],
      },
      {
        type: "toc",
        children: [{ text: "" }],
      },
      {
        type: "page_break",
        children: [{ text: "" }],
      },
      {
        type: "bookmark",
        url: "https://arcanine.dev/spec",
        title: "ArcaNine Spec",
        children: [{ text: "" }],
      },
    ];

    try {
      await Promise.all([
        importerClient.connect(relay.url),
        readerClient.connect(relay.url),
        otherDocClient.connect(relay.url),
      ]);

      assert.equal(importerClient.getSnapshot().registryKeys.length, 24);
      assert.equal(otherDocClient.getSnapshot().registryKeys.length, 24);

      const importOptions: PlateImportOptions = {
        maxStepsPerTransaction: 6,
        customBlocks,
      };
      const importResult: PlateImportResult = await importPlateDocumentToThinClient(
        importerClient,
        irrumpeInputDoc,
        importOptions,
      );

      assert.ok(
        importResult.transactionCount >= 8,
        `expected multi-batch chunking with maxStepsPerTransaction: 6, got ${importResult.transactionCount}`,
      );
      assert.equal(importerClient.getSnapshot().canUndo, false);
      assert.equal(importerClient.getSnapshot().registryKeys.length, 26);
      assert.ok(importResult.stateHashHex && importResult.stateHashHex.length === 64);
      // 18 blocks in irrumpeInputDoc where classicListBlock expands to 4 flat root blocks => 21 root blocks
      assert.equal(importResult.rootComponentIdsHex.length, 21);

      await waitForCondition(
        () => readerClient.getSnapshot().stateHashHex === importResult.stateHashHex,
        5000,
        "readerClient converges to imported document stateHashHex",
      );

      const exportClassicOptions: PlateExportOptions = {
        listFormat: "classic",
        customBlocks,
      };
      const exportedClassic = await exportThinClientToPlateDocument(
        readerClient,
        exportClassicOptions,
      );

      const expectedFormattedParagraph: PlateElement = {
        ...irrumpeInputDoc[1]!,
        children: irrumpeInputDoc[1]!.children.map((child) =>
          "type" in child && child.type === "mention"
            ? {
                type: "mention",
                ref: "user:42",
                label: "Pancho",
                value: "Pancho",
                kind: "user",
                id: "42",
                title: "Pancho",
                children: [{ text: "" }],
              }
            : child,
        ),
      };

      const expectedClassicDoc: PlateElement[] = [
        irrumpeInputDoc[0]!,
        expectedFormattedParagraph,
        ...irrumpeInputDoc.slice(2),
      ];
      assert.deepEqual(exportedClassic, expectedClassicDoc);

      const exportedIndent = await exportThinClientToPlateDocument(readerClient, {
        listFormat: "indent",
        customBlocks,
      });
      const expectedIndentDoc: PlateElement[] = [
        irrumpeInputDoc[0]!,
        expectedFormattedParagraph,
        ...flattenClassicPlateLists([classicListBlock]),
        ...irrumpeInputDoc.slice(3),
      ];
      assert.deepEqual(exportedIndent, expectedIndentDoc);

      // Verify complete isolation of otherDocClient on (doc2, scope2)
      assert.equal(otherDocClient.getSnapshot().registryKeys.length, 24);
      const otherExportedBefore = await exportThinClientToPlateDocument(otherDocClient);
      assert.deepEqual(otherExportedBefore, []);

      const otherImport = await importPlateDocumentToThinClient(
        otherDocClient,
        [{ type: "p", children: [{ text: "Isolated Room 2" }] }],
        { undoable: true },
      );
      assert.equal(otherImport.rootComponentIdsHex.length, 1);
      assert.equal(otherDocClient.getSnapshot().canUndo, true);
      assert.notEqual(
        otherDocClient.getSnapshot().stateHashHex,
        readerClient.getSnapshot().stateHashHex,
      );
      assert.deepEqual(await exportThinClientToPlateDocument(otherDocClient), [
        { type: "p", children: [{ text: "Isolated Room 2" }] },
      ]);
      // Room 1 remains untouched
      assert.equal(readerClient.getSnapshot().stateHashHex, importResult.stateHashHex);
    } finally {
      importerClient.disconnect();
      readerClient.disconnect();
      otherDocClient.disconnect();
      await relay.close();
    }
  });

  test("M3 nestClassicPlateLists preserves exact nesting depth on skipped indents [1, 3, 2] and [2, 1]", () => {
    const skipped132: PlateElement[] = [
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 1,
        children: [{ text: "Depth 1" }],
      },
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 3,
        children: [{ text: "Depth 3" }],
      },
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 2,
        children: [{ text: "Depth 2" }],
      },
    ];

    const nested132 = nestClassicPlateLists(skipped132);
    assert.deepEqual(nested132, [
      {
        type: "ul",
        children: [
          {
            type: "li",
            children: [
              { type: "lic", children: [{ text: "Depth 1" }] },
              {
                type: "ul",
                children: [
                  {
                    type: "li",
                    children: [
                      { type: "lic", children: [{ text: "" }] },
                      {
                        type: "ul",
                        children: [
                          {
                            type: "li",
                            children: [{ type: "lic", children: [{ text: "Depth 3" }] }],
                          },
                        ],
                      },
                    ],
                  },
                  {
                    type: "li",
                    children: [{ type: "lic", children: [{ text: "Depth 2" }] }],
                  },
                ],
              },
            ],
          },
        ],
      },
    ]);

    const reflattened132 = flattenClassicPlateLists(nested132);
    const byText132 = new Map(
      reflattened132
        .map((el) => [
          (el.children[0] as PlateTextLeaf | undefined)?.text ?? "",
          el.indent,
        ] as const)
        .filter(([txt]) => txt.length > 0),
    );
    assert.equal(byText132.get("Depth 1"), 1);
    assert.equal(byText132.get("Depth 3"), 3);
    assert.equal(byText132.get("Depth 2"), 2);

    const skipped21: PlateElement[] = [
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 2,
        children: [{ text: "Starts at 2" }],
      },
      {
        type: "p",
        listType: "bulleted",
        listStyleType: "disc",
        indent: 1,
        children: [{ text: "Back to 1" }],
      },
    ];

    const nested21 = nestClassicPlateLists(skipped21);
    assert.deepEqual(nested21, [
      {
        type: "ul",
        children: [
          {
            type: "li",
            children: [
              { type: "lic", children: [{ text: "" }] },
              {
                type: "ul",
                children: [
                  {
                    type: "li",
                    children: [{ type: "lic", children: [{ text: "Starts at 2" }] }],
                  },
                ],
              },
            ],
          },
          {
            type: "li",
            children: [{ type: "lic", children: [{ text: "Back to 1" }] }],
          },
        ],
      },
    ]);

    const reflattened21 = flattenClassicPlateLists(nested21);
    const byText21 = new Map(
      reflattened21
        .map((el) => [
          (el.children[0] as PlateTextLeaf | undefined)?.text ?? "",
          el.indent,
        ] as const)
        .filter(([txt]) => txt.length > 0),
    );
    assert.equal(byText21.get("Starts at 2"), 2);
    assert.equal(byText21.get("Back to 1"), 1);
  });

  test("B2 and m2 importPlateDocumentToThinClient validates entire tree upfront with zero durable room writes on invalid inputs", async () => {
    const relay = await startMultiRoomLiveRelayServer(["--max-rooms", "16"]);
    const atomicProbeAdapter: CustomPlateBlockAdapter = {
      plateType: "atomic_probe",
      arcaTypeId: "irrumpe.atomic-probe",
      schemaVersion: 1,
      manifest: {
        manifest_format: 1,
        type_id: "irrumpe.atomic-probe",
        schema_version: 1,
        state_profile: "core.generic.v1",
        fields: {},
        slots: {},
        commands: [
          { name: "create", runtime_command: "CreateComponent", atomic: true },
          { name: "attach", runtime_command: "AttachComponent", atomic: true },
          { name: "move", runtime_command: "MoveComponent", atomic: true },
          { name: "detach", runtime_command: "DetachComponent", atomic: true },
          { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
          { name: "restore", runtime_command: "RestoreComponent", atomic: true },
        ],
        anchors: [],
        capabilities: [],
        migration_policy: "explicit_only",
      },
      toArca: (): CustomPlateBlockImportPlan => ({
        typeId: "irrumpe.atomic-probe",
        schemaVersion: 1,
      }),
      fromArca: () => ({
        type: "atomic_probe",
        children: [{ text: "" }],
      }),
    };

    const invalidCases: Array<{
      readonly label: string;
      readonly doc: readonly PlateElement[];
    }> = [
      {
        label: "invalid nested Wave 1 child inside blockquote alongside Wave 0 p + custom 131 block",
        doc: [
          { type: "p", children: [{ text: "Wave 0 paragraph" }] },
          { type: "atomic_probe", children: [{ text: "" }] },
          {
            type: "blockquote",
            children: [{ type: "unknown_widget", children: [{ text: "bad" }] }],
          },
        ],
      },
      {
        label: "invalid nested Wave 2 child inside callout > blockquote",
        doc: [
          { type: "p", children: [{ text: "Wave 0 paragraph" }] },
          {
            type: "callout",
            children: [
              {
                type: "blockquote",
                children: [{ type: "unknown_deep_widget", children: [{ text: "bad" }] }],
              },
            ],
          },
        ],
      },
      {
        label: "misplaced column at root",
        doc: [
          { type: "p", children: [{ text: "ok" }] },
          { type: "column", children: [{ type: "p", children: [{ text: "misplaced" }] }] },
        ],
      },
      {
        label: "misplaced tr at root",
        doc: [
          { type: "p", children: [{ text: "ok" }] },
          { type: "tr", children: [{ type: "td", children: [{ text: "cell" }] }] },
        ],
      },
      {
        label: "misplaced td at root",
        doc: [
          { type: "p", children: [{ text: "ok" }] },
          { type: "td", children: [{ text: "cell" }] },
        ],
      },
      {
        label: "column_group with non-column child",
        doc: [
          {
            type: "column_group",
            children: [{ type: "p", children: [{ text: "not a column" }] }],
          },
        ],
      },
      {
        label: "column_group with > 5 columns (6 columns)",
        doc: [
          {
            type: "column_group",
            children: Array.from({ length: 6 }, (_, i) => ({
              type: "column",
              children: [{ type: "p", children: [{ text: `Col ${i}` }] }],
            })),
          },
        ],
      },
      {
        label: "table with non-tr child",
        doc: [
          {
            type: "table",
            children: [{ type: "p", children: [{ text: "not a row" }] }],
          },
        ],
      },
      {
        label: "tr with non-td/th child",
        doc: [
          {
            type: "table",
            children: [
              {
                type: "tr",
                children: [{ type: "p", children: [{ text: "not a cell" }] }],
              },
            ],
          },
        ],
      },
      {
        label: "toggle with disallowed summary block (blockquote)",
        doc: [
          {
            type: "toggle",
            summary: {
              type: "blockquote",
              children: [{ type: "p", children: [{ text: "bad summary" }] }],
            } as unknown as PlateJsonValue,
            children: [{ type: "p", children: [{ text: "body" }] }],
          },
        ],
      },
      {
        label: "toggle with > 1 block elements in summary array",
        doc: [
          {
            type: "toggle",
            summary: [
              { type: "p", children: [{ text: "one" }] },
              { type: "p", children: [{ text: "two" }] },
            ],
            children: [{ type: "p", children: [{ text: "body" }] }],
          },
        ],
      },
      {
        label: "external synthetic __arca_table_column element",
        doc: [
          { type: "p", children: [{ text: "ok" }] },
          { type: "__arca_table_column", children: [] },
        ],
      },
      {
        label: "non-ASCII callout.backgroundColor",
        doc: [
          {
            type: "callout",
            backgroundColor: "🔥",
            children: [{ type: "p", children: [{ text: "body" }] }],
          },
        ],
      },
      {
        label: "non-ASCII table cell background",
        doc: [
          {
            type: "table",
            children: [
              {
                type: "tr",
                children: [
                  {
                    type: "td",
                    background: "🔥",
                    children: [{ type: "p", children: [{ text: "cell" }] }],
                  },
                ],
              },
            ],
          },
        ],
      },
      {
        label: "invalid footnote_definition.identifier containing space",
        doc: [
          {
            type: "footnote_definition",
            identifier: "bad id",
            children: [{ type: "p", children: [{ text: "note" }] }],
          },
        ],
      },
      {
        label: "invalid footnote_ref.identifier containing space",
        doc: [
          {
            type: "p",
            children: [
              { text: "See " },
              { type: "footnote_ref", identifier: "bad id", children: [{ text: "" }] },
            ],
          },
        ],
      },
      {
        label: "listLevels > 9 items",
        doc: [
          {
            type: "p",
            listType: "numbered",
            listLevels: Array.from({ length: 10 }, () => ({ start: 1 })),
            children: [{ text: "too many levels" }],
          },
        ],
      },
      {
        label: "table with > 256 columns",
        doc: [
          {
            type: "table",
            colSizes: Array.from({ length: 257 }, () => 100),
            children: [{ text: "" }],
          },
        ],
      },
      {
        label: "img url > 2048 UTF-8 bytes",
        doc: [
          {
            type: "img",
            url: `https://example.com/${"a".repeat(2050)}`,
            children: [{ text: "" }],
          },
        ],
      },
      {
        label: "file name > 255 UTF-8 bytes",
        doc: [
          {
            type: "file",
            name: `${"n".repeat(256)}.pdf`,
            children: [{ text: "" }],
          },
        ],
      },
      {
        label: "callout variant > 64 UTF-8 bytes",
        doc: [
          {
            type: "callout",
            variant: "v".repeat(65),
            children: [{ type: "p", children: [{ text: "body" }] }],
          },
        ],
      },
      {
        label: "paragraph lineHeight > 16 UTF-8 bytes",
        doc: [
          {
            type: "p",
            lineHeight: `1.${"2".repeat(20)}`,
            children: [{ text: "body" }],
          },
        ],
      },
      {
        label: "m2 string heading.level",
        doc: [
          { type: "atomic_probe", children: [{ text: "" }] },
          {
            type: "heading",
            level: "9" as unknown as number,
            children: [{ text: "Bad level" }],
          },
        ],
      },
    ];

    const client = new ArcaThinClient({
      documentIdHex: idHex(0xc1),
      scopeIdHex: idHex(0xd1),
    });
    try {
      await client.connect(relay.url);
      const initialStateHashHex = client.getSnapshot().stateHashHex;
      assert.ok(initialStateHashHex && initialStateHashHex.length === 64);
      assert.equal(client.getSnapshot().registryKeys.length, 24);

      for (const { label, doc } of invalidCases) {
        await assert.rejects(
          () =>
            importPlateDocumentToThinClient(client, doc, {
              customBlocks: [atomicProbeAdapter],
            }),
          (err: unknown) => isArcaError(err) && err.code === "InvalidArgument",
          `expected InvalidArgument on ${label}`,
        );
        assert.equal(
          client.getSnapshot().stateHashHex,
          initialStateHashHex,
          `room stateHashHex must remain unchanged after rejected '${label}'`,
        );
        assert.equal(
          client.getSnapshot().registryKeys.length,
          24,
          `0 operation-131 definitions may be appended on rejected '${label}'`,
        );
        assert.deepEqual(
          await client.readChildren({ kind: "scopeRoot" }),
          [],
          `scopeRoot must remain empty after rejected '${label}'`,
        );
      }
    } finally {
      client.disconnect();
      await relay.close();
    }
  });

  test("M2 exportThinClientToPlateDocument guarantees children.length >= 1 on bodyless details, empty column-group, and rowless table and round-trips", async () => {
    const relay = await startMultiRoomLiveRelayServer(["--max-rooms", "8"]);
    const clientA = new ArcaThinClient({
      documentIdHex: idHex(0xc2),
      scopeIdHex: idHex(0xd2),
    });
    const clientB = new ArcaThinClient({
      documentIdHex: idHex(0xc3),
      scopeIdHex: idHex(0xd3),
    });
    try {
      await Promise.all([clientA.connect(relay.url), clientB.connect(relay.url)]);
      const keys = clientA.getSnapshot().registryKeys;

      // Create bodyless core.details@1 (summary only), empty core.column-group@1, and rowless core.table@1.
      const createRes = await clientA.executeTransaction([
        {
          kind: "createComponent",
          definition: resolveDefinition(keys, "core.details", 1),
          initialFields: [],
          references: [],
        },
        {
          kind: "createComponent",
          definition: resolveDefinition(keys, "core.paragraph", 1),
          initialFields: [],
          references: [],
        },
        {
          kind: "createComponent",
          definition: resolveDefinition(keys, "core.column-group", 1),
          initialFields: [],
          references: [],
        },
        {
          kind: "createComponent",
          definition: resolveDefinition(keys, "core.table", 1),
          initialFields: [],
          references: [],
        },
      ]);

      const detailsId = createRes.created[0]!.idHex;
      const summaryParaId = createRes.created[1]!.idHex;
      const summaryTextId = createRes.created[2]!.idHex;
      const colGroupId = createRes.created[3]!.idHex;
      const tableId = createRes.created[4]!.idHex;

      const rootOrder: string[] = [];
      const attachRoot = (compId: string) => {
        const { before, after } = blockNeighbors(rootOrder, rootOrder.length);
        rootOrder.push(compId);
        return {
          kind: "attachComponent" as const,
          componentIdHex: compId,
          target: { kind: "scopeRoot" as const },
          before,
          after,
        };
      };
      const sumNeighbors = blockNeighbors([], 0);
      await clientA.executeTransaction([
        attachRoot(detailsId),
        {
          kind: "attachComponent",
          componentIdHex: summaryParaId,
          target: { kind: "slot", parentIdHex: detailsId, slot: "summary" },
          before: sumNeighbors.before,
          after: sumNeighbors.after,
        },
        {
          kind: "insertText",
          textIdHex: summaryTextId,
          scalarIndex: 0,
          text: "Summary without body",
        },
        attachRoot(colGroupId),
        attachRoot(tableId),
      ]);

      const exportedA = await exportThinClientToPlateDocument(clientA);
      assert.equal(exportedA.length, 3);
      for (const block of exportedA) {
        assert.ok(
          block.children.length >= 1,
          `Slate/Plate element '${block.type}' must have children.length >= 1`,
        );
      }
      assert.deepEqual(exportedA, [
        {
          type: "toggle",
          summary: [{ text: "Summary without body" }],
          children: [{ text: "" }],
        },
        {
          type: "column_group",
          children: [{ text: "" }],
        },
        {
          type: "table",
          children: [{ text: "" }],
        },
      ]);

      // Round-trip into fresh room on clientB and verify structure + re-export match identically.
      const reimported = await importPlateDocumentToThinClient(clientB, exportedA);
      assert.equal(reimported.rootComponentIdsHex.length, 3);
      const exportedB = await exportThinClientToPlateDocument(clientB);
      assert.deepEqual(exportedB, exportedA);
    } finally {
      clientA.disconnect();
      clientB.disconnect();
      await relay.close();
    }
  });

  test("m1 excalidraw sub-1e-12 floats and empty media_type blobs import and export cleanly", async () => {
    const relay = await startMultiRoomLiveRelayServer(["--max-rooms", "8"]);
    const client = new ArcaThinClient({
      documentIdHex: idHex(0xc4),
      scopeIdHex: idHex(0xd4),
    });
    const shaHex = "ab".repeat(32);
    const inputDoc: PlateElement[] = [
      {
        type: "excalidraw",
        appState: { zoom: 1e-13 },
        elements: [
          {
            id: "el-tiny-angle",
            type: "rectangle",
            index: "a0",
            angle: 1e-13,
          },
        ],
        files: {
          "file-1": {
            sha256: shaHex,
            byte_length: 0,
            media_type: "",
          },
        },
        children: [{ text: "" }],
      },
      {
        type: "img",
        blob: {
          sha256: shaHex,
          byte_length: 12,
          media_type: "",
        },
        children: [{ text: "" }],
      },
    ];

    try {
      await client.connect(relay.url);
      const imported = await importPlateDocumentToThinClient(client, inputDoc);
      assert.equal(imported.rootComponentIdsHex.length, 2);

      const exported = await exportThinClientToPlateDocument(client);
      assert.deepEqual(exported, [
        {
          type: "excalidraw",
          appState: { zoom: "0.0000000000001" },
          elements: [
            {
              id: "el-tiny-angle",
              type: "rectangle",
              index: "a0",
              angle: "0.0000000000001",
            },
          ],
          files: {
            "file-1": {
              sha256: shaHex,
              byte_length: 0,
              media_type: "",
            },
          },
          children: [{ text: "" }],
        },
        {
          type: "img",
          blob: {
            sha256: shaHex,
            byte_length: 12,
            media_type: "",
          },
          children: [{ text: "" }],
        },
      ]);
    } finally {
      client.disconnect();
      await relay.close();
    }
  });
});

describe("RM4.11c: extractSnapshotCoverage compact actor_clock streams", () => {
  test("parses regenerated v4 goldens and rejects malformed actor-clock-stream shapes", () => {
    const extractSnapshotCoverage = CollabModule.extractSnapshotCoverage;
    const computeChangeIdHex = CollabModule.computeChangeIdHex;
    const structuralError = (err: unknown): boolean =>
      isArcaError(err) && err.code === "Structural";

    const blockGoldens = loadBlockKernelGoldens();
    const populatedConflict = blockGoldens.cases.find(
      (entry) => entry.id === "populated-conflict-v4",
    );
    assert.ok(populatedConflict, "missing populated-conflict-v4 golden");
    const conflictCov = extractSnapshotCoverage(
      hexToBytes(populatedConflict.snapshot_blob_hex),
    );
    assert.equal(conflictCov.actorClock.size, 3);
    assert.equal(conflictCov.quarantinedHex.size, 0);
    assert.equal(
      conflictCov.actorClock.get(`${"01".repeat(16)}:1`),
      "8f80e125efe54c81c981527f585b43e2eba84a648db1dfdea6f99ff281c18f99",
    );
    assert.equal(
      conflictCov.actorClock.get(`${"02".repeat(16)}:1`),
      "748cf2d63fe126796a2bdc364ba5aa74d606862696af9d072ee7a63159f7def0",
    );
    assert.equal(
      conflictCov.actorClock.get(`${"ff".repeat(16)}:1`),
      "9d80c0eadfd3244b3214ae45bfcd774ea3365054583ebafc4573e49e2328ff51",
    );

    const placedHierarchy = blockGoldens.cases.find(
      (entry) => entry.id === "placed-hierarchy-and-lifecycle-v4",
    );
    assert.ok(placedHierarchy, "missing placed-hierarchy-and-lifecycle-v4 golden");
    const placedCov = extractSnapshotCoverage(
      hexToBytes(placedHierarchy.snapshot_blob_hex),
    );
    assert.equal(placedCov.actorClock.size, 3);
    assert.equal(
      placedCov.actorClock.get(`${"01".repeat(16)}:1`),
      "bf24271ae78a3a9be2257105d3e4079d39993f084d52f7890211ee2fe06166fa",
    );
    assert.equal(
      placedCov.actorClock.get(`${"01".repeat(16)}:2`),
      "fe0fa0d536ad616e0733eb1972eff196d1c1f7447c00cf6d374d23de36f25702",
    );
    assert.equal(
      placedCov.actorClock.get(`${"02".repeat(16)}:1`),
      "3ddb8ca85b3c224d56f2b91fbd9a13a385af1f98854c8fa85615ac95a4088ab6",
    );

    const hostGoldens = JSON.parse(
      readFileSync(
        join(
          __dirname,
          "../../../tests/conformance/vectors/host-command-goldens.json",
        ),
        "utf8",
      ),
    ) as {
      scenarios: Array<{
        id: string;
        actor_id_hex: string;
        snapshot_blob_hex: string;
        steps: Array<{ outbound_change_cbor_hex: string }>;
      }>;
    };
    const hostDefined = hostGoldens.scenarios.find(
      (entry) => entry.id === "host-defined-block",
    );
    assert.ok(hostDefined, "missing host-defined-block scenario");
    const hostCov = extractSnapshotCoverage(
      hexToBytes(hostDefined.snapshot_blob_hex),
    );
    assert.equal(hostCov.actorClock.size, hostDefined.steps.length);
    assert.equal(hostCov.quarantinedHex.size, 0);
    for (const [idx, step] of hostDefined.steps.entries()) {
      const expectedCid = computeChangeIdHex(
        hexToBytes(step.outbound_change_cbor_hex),
      );
      assert.equal(
        hostCov.actorClock.get(`${hostDefined.actor_id_hex}:${idx + 1}`),
        expectedCid,
      );
    }

    const baseBlob = decodeCborRoot(hexToBytes(populatedConflict.snapshot_blob_hex));
    assert.equal(baseBlob.kind, "map");
    const withActorClock = (actorClockValue: CborValue): Uint8Array =>
      encodeCborValue(
        Cbor.map(
          baseBlob.value.map(([k, v]) =>
            k.kind === "text" && k.value === "actor_clock"
              ? ([k, actorClockValue] as const)
              : ([k, v] as const),
          ),
        ),
      );

    const actor1 = Cbor.bytes(new Uint8Array(16).fill(0x01));
    const actor2 = Cbor.bytes(new Uint8Array(16).fill(0x02));
    const cid1 = new Uint8Array(32).fill(0xa1);
    const cid2 = new Uint8Array(32).fill(0xa2);
    const cid3 = new Uint8Array(32).fill(0xa3);
    const cid12 = new Uint8Array(64);
    cid12.set(cid1, 0);
    cid12.set(cid2, 32);
    const cid23 = new Uint8Array(64);
    cid23.set(cid2, 0);
    cid23.set(cid3, 32);

    // Non-contiguous multi-span stream (gap at seq 2: [1..1], [3..4]) is valid.
    const gappedCov = extractSnapshotCoverage(
      withActorClock(
        Cbor.array([
          Cbor.array([
            actor1,
            Cbor.array([
              Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)]),
              Cbor.array([Cbor.uint(3), Cbor.bytes(cid23)]),
            ]),
            Cbor.array([]),
          ]),
        ]),
      ),
    );
    assert.equal(gappedCov.actorClock.size, 3);
    assert.equal(gappedCov.actorClock.get(`${"01".repeat(16)}:1`), "a1".repeat(32));
    assert.equal(gappedCov.actorClock.get(`${"01".repeat(16)}:3`), "a2".repeat(32));
    assert.equal(gappedCov.actorClock.get(`${"01".repeat(16)}:4`), "a3".repeat(32));

    // Negative rejections:
    // 1. Empty spans []
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([Cbor.array([actor1, Cbor.array([]), Cbor.array([])])]),
          ),
        ),
      structuralError,
    );
    // 2. change_ids byte length 31 (not a multiple of 32) and 0
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([
                  Cbor.array([Cbor.uint(1), Cbor.bytes(new Uint8Array(31).fill(0xbb))]),
                ]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(new Uint8Array(0))])]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    // 3. Adjacent non-coalesced spans [[1, c1], [2, c2]]
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([
                  Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)]),
                  Cbor.array([Cbor.uint(2), Cbor.bytes(cid2)]),
                ]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    // 4. Unsorted actors ([actor2, actor1]) and duplicate stream actors ([actor1, actor1])
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor2,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid2)])]),
                Cbor.array([]),
              ]),
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([]),
              ]),
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(3), Cbor.bytes(cid2)])]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    // 5. Duplicate sequence / overlapping spans [[1, concat(c1, c2)], [2, c3]] and start_seq === 0
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([
                  Cbor.array([Cbor.uint(1), Cbor.bytes(cid12)]),
                  Cbor.array([Cbor.uint(2), Cbor.bytes(cid3)]),
                ]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(0), Cbor.bytes(cid1)])]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    // 6. Malformed dep_overrides (seq === 0, non-bool include_prev, 31-byte extra_dep)
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([Cbor.array([Cbor.uint(0), Cbor.bool(false), Cbor.array([])])]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.uint(0), Cbor.array([])])]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClock(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([
                  Cbor.array([
                    Cbor.uint(1),
                    Cbor.bool(false),
                    Cbor.array([Cbor.bytes(new Uint8Array(31).fill(0xcc))]),
                  ]),
                ]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
  });

  test("enforces BigInt u64 sequence arithmetic (M1) and full ADR-0025 actor_clock invariants (M2)", () => {
    const extractSnapshotCoverage = CollabModule.extractSnapshotCoverage;
    const structuralError = (err: unknown): boolean =>
      isArcaError(err) && err.code === "Structural";

    const blockGoldens = loadBlockKernelGoldens();
    const populatedConflict = blockGoldens.cases.find(
      (entry) => entry.id === "populated-conflict-v4",
    );
    assert.ok(populatedConflict, "missing populated-conflict-v4 golden");
    const baseBlob = decodeCborRoot(hexToBytes(populatedConflict.snapshot_blob_hex));
    assert.equal(baseBlob.kind, "map");

    const withActorClockAndQuarantined = (
      actorClockValue: CborValue,
      quarantinedIds?: readonly Uint8Array[],
    ): Uint8Array => {
      let canonicalStateBytes: Uint8Array | null = null;
      if (quarantinedIds !== undefined) {
        const rawStateEntry = baseBlob.value.find(
          ([k]) => k.kind === "text" && k.value === "canonical_state",
        );
        assert.ok(rawStateEntry && rawStateEntry[1].kind === "bytes");
        const stateMap = decodeCborRoot(rawStateEntry[1].value);
        assert.equal(stateMap.kind, "map");
        canonicalStateBytes = encodeCborValue(
          Cbor.map(
            stateMap.value.map(([sk, sv]) =>
              sk.kind === "text" && sk.value === "quarantined"
                ? ([sk, Cbor.array(quarantinedIds.map((id) => Cbor.bytes(id)))] as const)
                : ([sk, sv] as const),
            ),
          ),
        );
      }
      return encodeCborValue(
        Cbor.map(
          baseBlob.value.map(([k, v]) => {
            if (k.kind === "text" && k.value === "actor_clock") {
              return [k, actorClockValue] as const;
            }
            if (
              canonicalStateBytes !== null &&
              k.kind === "text" &&
              k.value === "canonical_state"
            ) {
              return [k, Cbor.bytes(canonicalStateBytes)] as const;
            }
            return [k, v] as const;
          }),
        ),
      );
    };

    const actor1Hex = "01".repeat(16);
    const actor1 = Cbor.bytes(new Uint8Array(16).fill(0x01));
    const actor2 = Cbor.bytes(new Uint8Array(16).fill(0x02));
    const cid1 = new Uint8Array(32).fill(0xa1);
    const cid2 = new Uint8Array(32).fill(0xa2);
    const cid3 = new Uint8Array(32).fill(0xa3);
    const cid4 = new Uint8Array(32).fill(0xa4);
    const cid12 = new Uint8Array(64);
    cid12.set(cid1, 0);
    cid12.set(cid2, 32);
    const cid123 = new Uint8Array(96);
    cid123.set(cid1, 0);
    cid123.set(cid2, 32);
    cid123.set(cid3, 64);

    // M1: startSeq = 2^53 - 1 (9007199254740991n) with count = 2 and count = 3 must succeed
    // with exact BigInt decimal keys (no IEEE-754 rounding collision at 2^53).
    const maxSafeCov2 = extractSnapshotCoverage(
      withActorClockAndQuarantined(
        Cbor.array([
          Cbor.array([
            actor1,
            Cbor.array([Cbor.array([Cbor.uint(9007199254740991n), Cbor.bytes(cid12)])]),
            Cbor.array([]),
          ]),
        ]),
      ),
    );
    assert.equal(maxSafeCov2.actorClock.size, 2);
    assert.equal(
      maxSafeCov2.actorClock.get(`${actor1Hex}:9007199254740991`),
      "a1".repeat(32),
    );
    assert.equal(
      maxSafeCov2.actorClock.get(`${actor1Hex}:9007199254740992`),
      "a2".repeat(32),
    );

    const maxSafeCov3 = extractSnapshotCoverage(
      withActorClockAndQuarantined(
        Cbor.array([
          Cbor.array([
            actor1,
            Cbor.array([Cbor.array([Cbor.uint(9007199254740991n), Cbor.bytes(cid123)])]),
            Cbor.array([
              Cbor.array([
                Cbor.uint(9007199254740993n),
                Cbor.bool(true),
                Cbor.array([Cbor.bytes(cid4)]),
              ]),
            ]),
          ]),
          Cbor.array([
            actor2,
            Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid4)])]),
            Cbor.array([]),
          ]),
        ]),
      ),
    );
    assert.equal(maxSafeCov3.actorClock.size, 4);
    assert.equal(
      maxSafeCov3.actorClock.get(`${actor1Hex}:9007199254740993`),
      "a3".repeat(32),
    );

    const u64MaxCov = extractSnapshotCoverage(
      withActorClockAndQuarantined(
        Cbor.array([
          Cbor.array([
            actor1,
            Cbor.array([
              Cbor.array([Cbor.uint(0xffff_ffff_ffff_ffffn), Cbor.bytes(cid1)]),
            ]),
            Cbor.array([]),
          ]),
        ]),
      ),
    );
    assert.equal(
      u64MaxCov.actorClock.get(`${actor1Hex}:18446744073709551615`),
      "a1".repeat(32),
    );

    // u64 overflow: startSeq = 0xffff_ffff_ffff_ffffn with count = 2 must throw!
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([
                  Cbor.array([Cbor.uint(0xffff_ffff_ffff_ffffn), Cbor.bytes(cid12)]),
                ]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
  });

  test("enforces full ADR-0025 actor_clock, dep_overrides, and quarantine_overlap invariants (M2)", () => {
    const extractSnapshotCoverage = CollabModule.extractSnapshotCoverage;
    const structuralError = (err: unknown): boolean =>
      isArcaError(err) && err.code === "Structural";

    const blockGoldens = loadBlockKernelGoldens();
    const populatedConflict = blockGoldens.cases.find(
      (entry) => entry.id === "populated-conflict-v4",
    );
    assert.ok(populatedConflict, "missing populated-conflict-v4 golden");
    const baseBlob = decodeCborRoot(hexToBytes(populatedConflict.snapshot_blob_hex));
    assert.equal(baseBlob.kind, "map");

    const withActorClockAndQuarantined = (
      actorClockValue: CborValue,
      quarantinedIds?: readonly Uint8Array[],
    ): Uint8Array => {
      let canonicalStateBytes: Uint8Array | null = null;
      if (quarantinedIds !== undefined) {
        const rawStateEntry = baseBlob.value.find(
          ([k]) => k.kind === "text" && k.value === "canonical_state",
        );
        assert.ok(rawStateEntry && rawStateEntry[1].kind === "bytes");
        const stateMap = decodeCborRoot(rawStateEntry[1].value);
        assert.equal(stateMap.kind, "map");
        canonicalStateBytes = encodeCborValue(
          Cbor.map(
            stateMap.value.map(([sk, sv]) =>
              sk.kind === "text" && sk.value === "quarantined"
                ? ([sk, Cbor.array(quarantinedIds.map((id) => Cbor.bytes(id)))] as const)
                : ([sk, sv] as const),
            ),
          ),
        );
      }
      return encodeCborValue(
        Cbor.map(
          baseBlob.value.map(([k, v]) => {
            if (k.kind === "text" && k.value === "actor_clock") {
              return [k, actorClockValue] as const;
            }
            if (
              canonicalStateBytes !== null &&
              k.kind === "text" &&
              k.value === "canonical_state"
            ) {
              return [k, Cbor.bytes(canonicalStateBytes)] as const;
            }
            return [k, v] as const;
          }),
        ),
      );
    };

    const actor1 = Cbor.bytes(new Uint8Array(16).fill(0x01));
    const actor2 = Cbor.bytes(new Uint8Array(16).fill(0x02));
    const cid1 = new Uint8Array(32).fill(0xa1);
    const cid2 = new Uint8Array(32).fill(0xa2);
    const cid3 = new Uint8Array(32).fill(0xa3);
    const cid12 = new Uint8Array(64);
    cid12.set(cid1, 0);
    cid12.set(cid2, 32);

    // M2-1: Duplicate ChangeId within a span, across spans, and across actors.
    const dupSpan = new Uint8Array(64);
    dupSpan.set(cid1, 0);
    dupSpan.set(cid1, 32);
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(dupSpan)])]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([
                  Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)]),
                  Cbor.array([Cbor.uint(3), Cbor.bytes(cid1)]),
                ]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([]),
              ]),
              Cbor.array([
                actor2,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );

    // M2-2: dep_overrides seq outside stream spans (in gap or past end).
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([
                  Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)]),
                  Cbor.array([Cbor.uint(3), Cbor.bytes(cid2)]),
                ]),
                Cbor.array([
                  Cbor.array([
                    Cbor.uint(2),
                    Cbor.bool(false),
                    Cbor.array([Cbor.bytes(cid3)]),
                  ]),
                ]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );

    // M2-3: > 256 direct dependencies (257 extra_deps, or 256 extra_deps + include_prev = true).
    const deps256 = Array.from({ length: 256 }, (_, idx) => {
      const b = new Uint8Array(32);
      b[0] = 0x10;
      b[30] = (idx >> 8) & 0xff;
      b[31] = idx & 0xff;
      return Cbor.bytes(b);
    });
    const deps257 = [
      ...deps256,
      Cbor.bytes(
        (() => {
          const b = new Uint8Array(32);
          b[0] = 0x11;
          return b;
        })(),
      ),
    ];
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bool(false), Cbor.array(deps257)])]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid12)])]),
                Cbor.array([Cbor.array([Cbor.uint(2), Cbor.bool(true), Cbor.array(deps256)])]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );

    // M2-4: Unsorted or duplicate extra_deps.
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([
                  Cbor.array([
                    Cbor.uint(1),
                    Cbor.bool(false),
                    Cbor.array([Cbor.bytes(cid3), Cbor.bytes(cid2)]),
                  ]),
                ]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([
                  Cbor.array([
                    Cbor.uint(1),
                    Cbor.bool(false),
                    Cbor.array([Cbor.bytes(cid2), Cbor.bytes(cid2)]),
                  ]),
                ]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );

    // M2-5: include_prev = true at span start (seq 1, and seq 3 starting a gapped span).
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([
                  Cbor.array([
                    Cbor.uint(1),
                    Cbor.bool(true),
                    Cbor.array([Cbor.bytes(cid2)]),
                  ]),
                ]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([
                  Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)]),
                  Cbor.array([Cbor.uint(3), Cbor.bytes(cid2)]),
                ]),
                Cbor.array([
                  Cbor.array([
                    Cbor.uint(3),
                    Cbor.bool(true),
                    Cbor.array([Cbor.bytes(cid1)]),
                  ]),
                ]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );

    // M2-6: Redundant default overrides ([1, false, []] at span start and [2, true, []] in span).
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bool(false), Cbor.array([])])]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid12)])]),
                Cbor.array([Cbor.array([Cbor.uint(2), Cbor.bool(true), Cbor.array([])])]),
              ]),
            ]),
          ),
        ),
      structuralError,
    );

    // M2-7: prev_in_span inside extra_deps (with include_prev true or false).
    for (const includePrev of [true, false]) {
      assert.throws(
        () =>
          extractSnapshotCoverage(
            withActorClockAndQuarantined(
              Cbor.array([
                Cbor.array([
                  actor1,
                  Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid12)])]),
                  Cbor.array([
                    Cbor.array([
                      Cbor.uint(2),
                      Cbor.bool(includePrev),
                      Cbor.array([Cbor.bytes(cid1)]),
                    ]),
                  ]),
                ]),
              ]),
            ),
          ),
        structuralError,
      );
    }

    // M2-8: quarantine_overlap (ChangeId present in both actorClock and quarantined).
    assert.throws(
      () =>
        extractSnapshotCoverage(
          withActorClockAndQuarantined(
            Cbor.array([
              Cbor.array([
                actor1,
                Cbor.array([Cbor.array([Cbor.uint(1), Cbor.bytes(cid1)])]),
                Cbor.array([]),
              ]),
            ]),
            [cid1],
          ),
        ),
      structuralError,
    );
  });
});

describe("RM10c: sealed documents, clean-genesis successors, and reapply plans", () => {
  test("reapply_plan.ts round-trips all 17 step kinds, lineage links, parseDocumentSealedDiagnostic, wire frames 21..=25 + CommandRequest[4], and rejects invalid plan shapes", () => {
    assert.equal(SUCCESSOR_REAPPLY_PLAN_VERSION, 1);

    const predDoc = idHex(0x11);
    const predScope = idHex(0x12);
    const succDoc = idHex(0x21);
    const succScope = idHex(0x22);
    const predHash = "aa".repeat(32);
    const sealedHash = "bb".repeat(32);
    const head1 = "01".repeat(32);
    const head2 = "02".repeat(32);
    const concreteTextId = idHex(0x31);
    const concreteCompId = idHex(0x32);
    const concreteColId = idHex(0x33);

    // PredecessorLink & DocumentSeal round-trips + ascending head enforcement
    const predLink: ArcaPredecessorLink = {
      predecessorDocumentIdHex: predDoc,
      predecessorScopeIdHex: predScope,
      predecessorStateHashHex: predHash,
      predecessorHeadsHex: [head1, head2],
    };
    const predBytes = encodePredecessorLink(predLink);
    assert.deepEqual(decodePredecessorLink(predBytes), predLink);
    assert.deepEqual(encodePredecessorLink(decodePredecessorLink(predBytes)), predBytes);

    const sealLink: ArcaDocumentSeal = {
      successorDocumentIdHex: succDoc,
      successorScopeIdHex: succScope,
      sealedStateHashHex: sealedHash,
      sealedHeadsHex: [head1, head2],
    };
    const sealBytes = encodeDocumentSeal(sealLink);
    assert.deepEqual(decodeDocumentSeal(sealBytes), sealLink);
    assert.deepEqual(encodeDocumentSeal(decodeDocumentSeal(sealBytes)), sealBytes);

    assert.throws(
      () =>
        encodePredecessorLink({
          ...predLink,
          predecessorHeadsHex: [head2, head1],
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        encodeDocumentSeal({
          ...sealLink,
          sealedHeadsHex: [head1, head1],
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );

    // parseDocumentSealedDiagnostic checks
    assert.deepEqual(
      parseDocumentSealedDiagnostic(
        `successor_document_id=${succDoc};successor_scope_id=${succScope};sealed_state_hash=${sealedHash}`,
      ),
      {
        successorDocumentIdHex: succDoc,
        successorScopeIdHex: succScope,
        sealedStateHashHex: sealedHash,
      },
    );
    assert.deepEqual(
      parseDocumentSealedDiagnostic(
        `successor_document_id=${succDoc.toUpperCase()};successor_scope_id=${succScope.toUpperCase()}`,
      ),
      {
        successorDocumentIdHex: succDoc,
        successorScopeIdHex: succScope,
        sealedStateHashHex: null,
      },
    );
    assert.equal(parseDocumentSealedDiagnostic("invalid diagnostic"), null);
    assert.equal(parseDocumentSealedDiagnostic(`successor_document_id=${succDoc}`), null);

    // Valid text-anchor v1 bound to concreteTextId: [text_id, [0], [2, [[actor, 1, 0], 2]], 1]
    const validAnchorCbor = encodeCborValue(
      Cbor.array([
        Cbor.bytes(hexToBytes(concreteTextId)),
        Cbor.array([Cbor.uint(0)]),
        Cbor.array([
          Cbor.uint(2),
          Cbor.array([
            Cbor.array([Cbor.bytes(hexToBytes(idHex(0x44))), Cbor.uint(1), Cbor.uint(0)]),
            Cbor.uint(2),
          ]),
        ]),
        Cbor.uint(1),
      ]),
    );

    // All 17 step kinds in a single canonical plan
    const allSteps: ArcaReapplyStep[] = [
      // 0: tag 8 appendRegistryDefinitions
      {
        kind: "appendRegistryDefinitions",
        definitions: [
          Cbor.map([
            [Cbor.text("slots"), Cbor.map([])],
            [Cbor.text("fields"), Cbor.map([])],
            [Cbor.text("anchors"), Cbor.array([])],
            [Cbor.text("type_id"), Cbor.text("example.custom")],
            [Cbor.text("commands"), Cbor.array([])],
            [Cbor.text("capabilities"), Cbor.array([])],
            [Cbor.text("state_profile"), Cbor.text("core.generic.v1")],
            [Cbor.text("schema_version"), Cbor.uint(1)],
            [Cbor.text("manifest_format"), Cbor.uint(1)],
            [Cbor.text("migration_policy"), Cbor.text("explicit_only")],
          ]),
        ],
      },
      // 1: tag 15 createRootText (creates Text at slot 0)
      { kind: "createRootText" },
      // 2: tag 6 createComponent (creates Component at slot 0, OwnedText at slot 1)
      {
        kind: "createComponent",
        definition: {
          typeId: "core.table",
          schemaVersion: 1,
          definitionHashHex: "38".repeat(32),
        },
        initialFields: [["caption", Cbor.text("Q4")]],
        references: [
          [
            "source",
            {
              targetScopeIdHex: succScope,
              targetComponent: { kind: "concrete", idHex: concreteCompId },
            },
          ],
        ],
      },
      // 3: tag 6 createComponent (column component at slot 0, referencing step 2 slot 0)
      {
        kind: "createComponent",
        definition: {
          typeId: "core.table-column",
          schemaVersion: 1,
          definitionHashHex: "7c".repeat(32),
        },
        initialFields: [],
        references: [
          [
            "table",
            {
              targetScopeIdHex: succScope,
              targetComponent: { kind: "created", stepIndex: 2, slot: 0 },
            },
          ],
        ],
      },
      // 4: tag 9 attachComponent (scopeRoot)
      {
        kind: "attachComponent",
        component: { kind: "created", stepIndex: 2, slot: 0 },
        target: { kind: "scopeRoot" },
        before: { kind: "start" },
        after: { kind: "component", component: { kind: "concrete", idHex: concreteCompId } },
      },
      // 5: tag 9 attachComponent (component slot)
      {
        kind: "attachComponent",
        component: { kind: "created", stepIndex: 3, slot: 0 },
        target: {
          kind: "slot",
          parent: { kind: "created", stepIndex: 2, slot: 0 },
          slot: "columns",
        },
        before: { kind: "start" },
        after: { kind: "end" },
      },
      // 6: tag 10 moveComponent (cellSlot)
      {
        kind: "moveComponent",
        component: { kind: "concrete", idHex: concreteCompId },
        target: {
          kind: "cellSlot",
          parent: { kind: "created", stepIndex: 2, slot: 0 },
          key: { kind: "created", stepIndex: 3, slot: 0 },
        },
        before: { kind: "start" },
        after: { kind: "end" },
      },
      // 7: tag 7 setField (none, literal, and column keys; set and clear)
      {
        kind: "setField",
        component: { kind: "created", stepIndex: 2, slot: 0 },
        field: "title",
        key: { kind: "none" },
        value: { kind: "set", value: Cbor.text("Updated") },
      },
      // 8: tag 7 setField (column key + clear)
      {
        kind: "setField",
        component: { kind: "created", stepIndex: 2, slot: 0 },
        field: "cell_attributes",
        key: { kind: "column", column: { kind: "created", stepIndex: 3, slot: 0 } },
        value: { kind: "clear" },
      },
      // 9: tag 7 setField (literal key)
      {
        kind: "setField",
        component: { kind: "concrete", idHex: concreteCompId },
        field: "cells",
        key: { kind: "literal", key: "r1:c1" },
        value: { kind: "set", value: Cbor.int(42) },
      },
      // 10: tag 1 insertText (seedAnchor on concrete text)
      {
        kind: "insertText",
        text: { kind: "concrete", idHex: concreteTextId },
        pos: { kind: "seedAnchor", intraGapOffset: 2, anchorCbor: validAnchorCbor },
        content: "seeded insertion",
      },
      // 11: tag 1 insertText (scalar on created owned text slot 1 of step 2)
      {
        kind: "insertText",
        text: { kind: "created", stepIndex: 2, slot: 1 },
        pos: { kind: "scalar", scalarIndex: 0 },
        content: "owned text hello",
      },
      // 12: tag 2 deleteText
      {
        kind: "deleteText",
        text: { kind: "concrete", idHex: concreteTextId },
        span: {
          start: { kind: "seedAnchor", intraGapOffset: 0, anchorCbor: validAnchorCbor },
          end: { kind: "scalar", scalarIndex: 4 },
        },
      },
      // 13: tag 3 setMark
      {
        kind: "setMark",
        text: { kind: "created", stepIndex: 1, slot: 0 },
        span: {
          start: { kind: "scalar", scalarIndex: 0 },
          end: { kind: "scalar", scalarIndex: 5 },
        },
        key: "core.link",
        value: Cbor.map([
          [Cbor.text("url"), Cbor.text("https://arcanine.test")],
          [Cbor.text("target"), Cbor.text("_blank")],
        ]),
        boundaryMode: "Explicit",
      },
      // 14: tag 4 clearMark
      {
        kind: "clearMark",
        text: { kind: "created", stepIndex: 1, slot: 0 },
        span: {
          start: { kind: "scalar", scalarIndex: 0 },
          end: { kind: "scalar", scalarIndex: 5 },
        },
        key: "core.bold",
        boundaryMode: "Fixed",
      },
      // 15: tag 16 insertInline
      {
        kind: "insertInline",
        text: { kind: "concrete", idHex: concreteTextId },
        pos: { kind: "seedAnchor", intraGapOffset: 1, anchorCbor: validAnchorCbor },
        inlineKind: "core.mention",
        value: mentionValue("user:ada", "Ada"),
      },
      // 16: tag 5 createComment (creates Comment at slot 0)
      {
        kind: "createComment",
        text: { kind: "concrete", idHex: concreteTextId },
        span: {
          start: { kind: "seedAnchor", intraGapOffset: 0, anchorCbor: validAnchorCbor },
          end: { kind: "seedAnchor", intraGapOffset: 2, anchorCbor: validAnchorCbor },
        },
        body: "Please verify",
        createdBy: "alice",
        quotedContext: "He",
      },
      // 17: tag 17 appendComment (targeting step 16 slot 0, binary author)
      {
        kind: "appendComment",
        comment: { kind: "created", stepIndex: 16, slot: 0 },
        body: "Verified!",
        author: new Uint8Array([1, 2, 3, 4]),
      },
      // 18: tag 18 setCommentStatus
      {
        kind: "setCommentStatus",
        comment: { kind: "created", stepIndex: 16, slot: 0 },
        status: "resolved",
      },
      // 19: tag 11 detachComponent
      {
        kind: "detachComponent",
        component: { kind: "concrete", idHex: concreteColId },
      },
      // 20: tag 12 tombstoneComponent
      {
        kind: "tombstoneComponent",
        component: { kind: "concrete", idHex: concreteColId },
      },
      // 21: tag 13 restoreComponent
      {
        kind: "restoreComponent",
        component: { kind: "concrete", idHex: concreteColId },
        target: { kind: "scopeRoot" },
        before: { kind: "component", component: { kind: "created", stepIndex: 2, slot: 0 } },
        after: { kind: "end" },
      },
    ];

    const fullPlan: ArcaSuccessorReapplyPlan = {
      planFormatVersion: SUCCESSOR_REAPPLY_PLAN_VERSION,
      predecessorDocumentIdHex: predDoc,
      predecessorScopeIdHex: predScope,
      predecessorStateHashHex: predHash,
      successorDocumentIdHex: succDoc,
      successorScopeIdHex: succScope,
      sourceChangeIdsHex: [head1, head2],
      steps: allSteps,
      skipped: [
        { sourceIndex: 0, operationIndex: null, reason: "noOp", detail: "already applied" },
        { sourceIndex: 1, operationIndex: 0, reason: "targetTombstoned", detail: "tombstoned" },
        { sourceIndex: 1, operationIndex: 1, reason: "targetMissing", detail: "missing" },
        { sourceIndex: 2, operationIndex: null, reason: "unresolvedDependencies", detail: "deps" },
        { sourceIndex: 3, operationIndex: null, reason: "quarantinedFork", detail: "fork" },
        { sourceIndex: 4, operationIndex: 2, reason: "invalidInput", detail: "invalid" },
      ],
    };

    const encodedPlan = encodeSuccessorReapplyPlan(fullPlan);
    const decodedPlan = decodeSuccessorReapplyPlan(encodedPlan);
    assert.deepEqual(decodedPlan, fullPlan);
    assert.deepEqual(encodeSuccessorReapplyPlan(decodedPlan), encodedPlan);

    // Also round-trip the golden plan inside contract-goldens.json#frames tag 25!
    const contractGoldens = JSON.parse(
      readFileSync(
        join(__dirname, "../../../tests/conformance/vectors/contract-goldens.json"),
        "utf8",
      ),
    ) as {
      frames: Array<{ id: string; tag: number; canonical_cbor_hex: string }>;
    };
    const tag25Entry = contractGoldens.frames.find((f) => f.tag === 25)!;
    const tag25Frame = decodeWireFrame(hexToBytes(tag25Entry.canonical_cbor_hex));
    assert.equal(tag25Frame.payload.kind, "planReapplyResponse");
    const goldenPlan = decodeSuccessorReapplyPlan(tag25Frame.payload.planBytes);
    assert.deepEqual(encodeSuccessorReapplyPlan(goldenPlan), tag25Frame.payload.planBytes);

    // Negative validation rejections
    const baseEmptyPlan: ArcaSuccessorReapplyPlan = {
      planFormatVersion: 1,
      predecessorDocumentIdHex: predDoc,
      predecessorScopeIdHex: predScope,
      predecessorStateHashHex: predHash,
      successorDocumentIdHex: succDoc,
      successorScopeIdHex: succScope,
      sourceChangeIdsHex: [],
      steps: [],
      skipped: [],
    };

    // 1. Wrong planFormatVersion
    assert.throws(
      () => encodeSuccessorReapplyPlan({ ...baseEmptyPlan, planFormatVersion: 2 }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );

    // 1b. B5 + M4: 5-way grammar & Structural error-class parity on tag 8 & tag 6
    const buildRawPlanBytesWithSteps = (rawSteps: readonly CborValue[]): Uint8Array =>
      encodeCborValue(
        Cbor.array([
          Cbor.uint(1),
          Cbor.bytes(hexToBytes(predDoc)),
          Cbor.bytes(hexToBytes(predScope)),
          Cbor.bytes(hexToBytes(predHash)),
          Cbor.bytes(hexToBytes(succDoc)),
          Cbor.bytes(hexToBytes(succScope)),
          Cbor.array([]),
          Cbor.array(rawSteps),
          Cbor.array([]),
        ]),
      );

    // Step [8, [[{}]]] and [8, [{}]] rejected at decode & encode as Structural
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [{ kind: "appendRegistryDefinitions", definitions: [Cbor.map([])] }],
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        decodeSuccessorReapplyPlan(
          buildRawPlanBytesWithSteps([
            Cbor.array([Cbor.uint(8), Cbor.array([Cbor.array([Cbor.map([])])])]),
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        decodeSuccessorReapplyPlan(
          buildRawPlanBytesWithSteps([Cbor.array([Cbor.uint(8), Cbor.array([Cbor.map([])])])]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );

    // Step [6, [["Card", 1, h32], {}, {}]] accepted at decode & encode; "" and 129 'a's rejected
    const cardPlanBytes = buildRawPlanBytesWithSteps([
      Cbor.array([
        Cbor.uint(6),
        Cbor.array([
          Cbor.array([Cbor.text("Card"), Cbor.uint(1), Cbor.bytes(new Uint8Array(32).fill(0x77))]),
          Cbor.map([]),
          Cbor.map([]),
        ]),
      ]),
    ]);
    const decodedCardPlan = decodeSuccessorReapplyPlan(cardPlanBytes);
    assert.deepEqual(encodeSuccessorReapplyPlan(decodedCardPlan), cardPlanBytes);
    for (const badTypeId of ["", "a".repeat(129)]) {
      assert.throws(
        () =>
          decodeSuccessorReapplyPlan(
            buildRawPlanBytesWithSteps([
              Cbor.array([
                Cbor.uint(6),
                Cbor.array([
                  Cbor.array([
                    Cbor.text(badTypeId),
                    Cbor.uint(1),
                    Cbor.bytes(new Uint8Array(32).fill(0x77)),
                  ]),
                  Cbor.map([]),
                  Cbor.map([]),
                ]),
              ]),
            ]),
          ),
        (err: unknown) => isArcaError(err) && err.code === "Structural",
      );
    }

    // Step [6, [["core.paragraph", 4294967296, h32], {}, {}]], 31-byte hash, and 0 for initial_fields -> Structural
    assert.throws(
      () =>
        decodeSuccessorReapplyPlan(
          buildRawPlanBytesWithSteps([
            Cbor.array([
              Cbor.uint(6),
              Cbor.array([
                Cbor.array([
                  Cbor.text("core.paragraph"),
                  Cbor.uint(4294967296n),
                  Cbor.bytes(new Uint8Array(32).fill(0x77)),
                ]),
                Cbor.map([]),
                Cbor.map([]),
              ]),
            ]),
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        decodeSuccessorReapplyPlan(
          buildRawPlanBytesWithSteps([
            Cbor.array([
              Cbor.uint(6),
              Cbor.array([
                Cbor.array([
                  Cbor.text("core.paragraph"),
                  Cbor.uint(1),
                  Cbor.bytes(new Uint8Array(31).fill(0x77)),
                ]),
                Cbor.map([]),
                Cbor.map([]),
              ]),
            ]),
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        decodeSuccessorReapplyPlan(
          buildRawPlanBytesWithSteps([
            Cbor.array([
              Cbor.uint(6),
              Cbor.array([
                Cbor.array([
                  Cbor.text("core.paragraph"),
                  Cbor.uint(1),
                  Cbor.bytes(new Uint8Array(32).fill(0x77)),
                ]),
                Cbor.uint(0),
                Cbor.map([]),
              ]),
            ]),
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    // 2. Same predecessor and successor (doc, scope)
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          successorDocumentIdHex: predDoc,
          successorScopeIdHex: predScope,
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
    );
    // 3. Self and forward Created step references
    for (const badStepIdx of [0, 1]) {
      assert.throws(
        () =>
          encodeSuccessorReapplyPlan({
            ...baseEmptyPlan,
            steps: [
              {
                kind: "insertText",
                text: { kind: "created", stepIndex: badStepIdx, slot: 0 },
                pos: { kind: "scalar", scalarIndex: 0 },
                content: "x",
              },
              { kind: "createRootText" },
            ],
          }),
        (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
      );
    }
    // 4. Created pointing to non-creating step
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "detachComponent",
              component: { kind: "concrete", idHex: concreteCompId },
            },
            {
              kind: "insertText",
              text: { kind: "created", stepIndex: 0, slot: 0 },
              pos: { kind: "scalar", scalarIndex: 0 },
              content: "x",
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    // 5. Invalid slot != 0 on CreateRootText and CreateComment
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            { kind: "createRootText" },
            {
              kind: "insertText",
              text: { kind: "created", stepIndex: 0, slot: 1 },
              pos: { kind: "scalar", scalarIndex: 0 },
              content: "x",
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "createComment",
              text: { kind: "concrete", idHex: concreteTextId },
              span: {
                start: { kind: "scalar", scalarIndex: 0 },
                end: { kind: "scalar", scalarIndex: 1 },
              },
              body: "hi",
              createdBy: "u",
              quotedContext: null,
            },
            {
              kind: "appendComment",
              comment: { kind: "created", stepIndex: 0, slot: 1 },
              body: "reply",
              author: "u",
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    // 6. SeedAnchor on symbolic Created text or mismatched inner textId
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            { kind: "createRootText" },
            {
              kind: "insertText",
              text: { kind: "created", stepIndex: 0, slot: 0 },
              pos: { kind: "seedAnchor", intraGapOffset: 0, anchorCbor: validAnchorCbor },
              content: "x",
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidAnchor",
    );
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "insertText",
              text: { kind: "concrete", idHex: idHex(0x99) },
              pos: { kind: "seedAnchor", intraGapOffset: 0, anchorCbor: validAnchorCbor },
              content: "x",
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidAnchor",
    );
    // 7. Invalid mark & invalid inline
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "setMark",
              text: { kind: "concrete", idHex: concreteTextId },
              span: {
                start: { kind: "scalar", scalarIndex: 0 },
                end: { kind: "scalar", scalarIndex: 1 },
              },
              key: "core.bold",
              value: Cbor.bool(false),
              boundaryMode: "Fixed",
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
    );
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "insertInline",
              text: { kind: "concrete", idHex: concreteTextId },
              pos: { kind: "scalar", scalarIndex: 0 },
              inlineKind: "core.footnote-reference",
              value: footnoteReferenceValue("bad space"),
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
    );
    // 8. Empty comment body & empty insertText
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "createComment",
              text: { kind: "concrete", idHex: concreteTextId },
              span: {
                start: { kind: "scalar", scalarIndex: 0 },
                end: { kind: "scalar", scalarIndex: 1 },
              },
              body: "",
              createdBy: "u",
              quotedContext: null,
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
    );
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "insertText",
              text: { kind: "concrete", idHex: concreteTextId },
              pos: { kind: "scalar", scalarIndex: 0 },
              content: "",
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "EmptyInsertRun",
    );
    // 9. before == after on placement
    assert.throws(
      () =>
        encodeSuccessorReapplyPlan({
          ...baseEmptyPlan,
          steps: [
            {
              kind: "attachComponent",
              component: { kind: "concrete", idHex: concreteCompId },
              target: { kind: "scopeRoot" },
              before: { kind: "start" },
              after: { kind: "start" },
            },
          ],
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
    );

    // Wire frame builders 21..=25 + CommandRequest[4]
    const sessId = idHex(0x09);
    const framesToCheck: ArcaWireFrame[] = [
      createSealRequestFrame({
        sessionIdHex: sessId,
        documentIdHex: predDoc,
        scopeIdHex: predScope,
        requestId: 11,
        successorDocumentIdHex: succDoc,
        successorScopeIdHex: succScope,
      }),
      createLineageRequestFrame({
        sessionIdHex: sessId,
        documentIdHex: predDoc,
        scopeIdHex: predScope,
        requestId: 12,
      }),
      createScopeLineageFrame({
        sessionIdHex: sessId,
        documentIdHex: predDoc,
        scopeIdHex: predScope,
        requestId: null,
        predecessor: predLink,
        seal: sealLink,
      }),
      createPlanReapplyChangesFrame({
        sessionIdHex: sessId,
        documentIdHex: predDoc,
        scopeIdHex: predScope,
        requestId: 13,
        changes: [new Uint8Array([1, 2, 3])],
      }),
      createPlanReapplyCommandsFrame({
        sessionIdHex: sessId,
        documentIdHex: predDoc,
        scopeIdHex: predScope,
        requestId: 14,
        commands: [new Uint8Array([4, 5, 6])],
      }),
      createPlanReapplyResponseFrame({
        sessionIdHex: sessId,
        documentIdHex: predDoc,
        scopeIdHex: predScope,
        requestId: 15,
        planBytes: encodedPlan,
      }),
      createCommandExecuteReapplyPlanFrame({
        sessionIdHex: sessId,
        documentIdHex: succDoc,
        scopeIdHex: succScope,
        requestId: 16,
        planBytes: encodedPlan,
        undoable: true,
        undoGroup: "reapply-group",
      }),
    ];
    for (const f of framesToCheck) {
      const wire = encodeWireFrame(f);
      assert.deepEqual(decodeWireFrame(wire), f);
    }
  });

  test("offline ArcaRuntime and ArcaDocumentSession seal, seedSuccessor, compile refused changes/commands, and applyReapplyPlan without offset drift under concurrent peer edits", () => {
    const doc1 = idHex(0x51);
    const scope1 = idHex(0x52);
    const doc2 = idHex(0x53);
    const actor1 = idHex(0x61);
    const actorOffline = idHex(0x62);
    const actorSucc = idHex(0x63);
    const actorPeer = idHex(0x64);

    const session1 = ArcaDocumentSession.create({
      documentIdHex: doc1,
      scopeIdHex: scope1,
      actorIdHex: actor1,
    });
    let offlineSession: ArcaDocumentSession | null = null;
    let succSession: ArcaDocumentSession | null = null;
    let peerSuccSession: ArcaDocumentSession | null = null;

    try {
      assert.equal(session1.isSealed(), false);
      assert.equal(session1.sealInfo(), null);
      assert.equal(session1.genesisPredecessorLink(), null);

      const oldTextId = session1.createRootText().created[0]!.idHex;
      session1.insertText(oldTextId, 0, "Hello world");

      // Create a live paragraph and a tombstoned paragraph to verify GC on seedSuccessor
      const livePara = session1.createParagraph(0);
      const liveParaId = livePara.created.find((c) => c.kind === "component")!.idHex;
      const deadPara = session1.createParagraph(1);
      const deadParaId = deadPara.created.find((c) => c.kind === "component")!.idHex;
      session1.transactHostCommand(
        true,
        encodeHostStep({ kind: "tombstoneComponent", componentIdHex: deadParaId }),
      );

      // Fork offline session before sealing to author a refused change
      const preSealBlob = session1.snapshot().snapshotBlobBytes;
      offlineSession = ArcaDocumentSession.fromSnapshot(preSealBlob, actorOffline);
      const refusedChange = offlineSession.insertText(oldTextId, 5, " brave").outboundChange;

      const refusedCmd = encodeHostStep({
        kind: "insertText",
        textIdHex: oldTextId,
        scalarIndex: 11,
        text: "!",
      });

      const seal = session1.sealDocument(doc2, scope1);
      assert.equal(session1.isSealed(), true);
      assert.deepEqual(session1.sealInfo(), seal);
      assert.equal(seal.successorDocumentIdHex, doc2);
      assert.equal(seal.successorScopeIdHex, scope1);
      assert.equal(seal.sealedStateHashHex, session1.stateHashHex());

      // Mutations fail with DocumentSealed while reads continue working
      assert.throws(
        () => session1.insertText(oldTextId, 0, "blocked"),
        (err: unknown) => isArcaError(err) && err.code === "DocumentSealed",
      );
      assert.equal(session1.visibleText(oldTextId), "Hello world");
      assert.deepEqual(session1.readChildren({ kind: "scopeRoot" }), [liveParaId]);

      // Seed clean-genesis successor
      const seeded = session1.seedSuccessor(doc2, scope1, actorSucc);
      succSession = seeded.session;
      assert.equal(seeded.predecessor.predecessorDocumentIdHex, doc1);
      assert.equal(seeded.predecessor.predecessorScopeIdHex, scope1);
      assert.equal(seeded.seedChanges.length >= 1, true);
      assert.deepEqual(succSession.genesisPredecessorLink(), seeded.predecessor);

      // Tombstoned paragraph is garbage-collected; live paragraph and root text are preserved
      assert.equal(succSession.readChildren({ kind: "scopeRoot" }).length, 1);
      const newTextId = succSession.readRootTexts()[0]!;
      assert.equal(succSession.visibleText(newTextId), "Hello world");

      // Plan both refused changes and refused commands
      const changePlan = session1.planRefusedChangesReapplication(doc2, scope1, [refusedChange]);
      const cmdPlan = session1.planRefusedCommandsReapplication(doc2, scope1, [refusedCmd]);
      assert.equal(changePlan.plan.steps.length, 1);
      assert.equal(cmdPlan.plan.steps.length, 1);

      const step0 = changePlan.plan.steps[0]!;
      assert.equal(step0.kind, "insertText");
      assert.equal(step0.pos.kind, "seedAnchor");
      assert.equal(succSession.resolveAnchor(step0.pos.anchorCbor), 5);

      // Concurrent peer prepends "[PEER] " at index 0 in successor BEFORE re-application!
      peerSuccSession = ArcaDocumentSession.fromSnapshot(
        succSession.snapshot().snapshotBlobBytes,
        actorPeer,
      );
      const peerCommit = peerSuccSession.insertText(newTextId, 0, "[PEER] ");
      succSession.applyChange(peerCommit.outboundChange);
      assert.equal(succSession.visibleText(newTextId), "[PEER] Hello world");

      // Anchor shifts automatically from 5 -> 12!
      assert.equal(succSession.resolveAnchor(step0.pos.anchorCbor), 12);

      // Apply both reapply plans with zero scalar offset drift!
      const commits1 = succSession.applyReapplyPlan(changePlan.plan);
      assert.equal(commits1.length, 1);
      const commits2 = succSession.applyReapplyPlan(cmdPlan.planBytes, {
        undoable: true,
        undoGroup: "reapply-cmd",
      });
      assert.equal(commits2.length, 1);
      assert.equal(succSession.visibleText(newTextId), "[PEER] Hello brave world!");
      assert.equal(succSession.pendingOutboundChangeCount(), 2);
    } finally {
      peerSuccSession?.free();
      succSession?.free();
      offlineSession?.free();
      session1.free();
    }
  });

  test("live arcanine-relay --multi-room --provider filesystem E2E covers --seal-policy triggered & anytime, live ScopeLineage push, DocumentSealed refusal retention, durable restart, concurrent successor edits, and thin undo/redo", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "arcanine-rm10c-ts-"));
    const doc1 = idHex(0x71);
    const scope1 = idHex(0x72);
    const doc2 = idHex(0x73);
    const doc3 = idHex(0x74);
    const doc4 = idHex(0x75);

    const docA = ArcaDocumentSession.create({
      documentIdHex: doc1,
      scopeIdHex: scope1,
      actorIdHex: idHex(0x81),
    });
    const docB = ArcaDocumentSession.create({
      documentIdHex: doc1,
      scopeIdHex: scope1,
      actorIdHex: idHex(0x82),
    });
    const syncA = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x81),
      document: docA,
    });
    const syncB = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x82),
      document: docB,
    });
    const thin1 = new ArcaThinClient({ documentIdHex: doc1, scopeIdHex: scope1 });
    const thinLate = new ArcaThinClient({ documentIdHex: doc1, scopeIdHex: scope1 });

    let relay1 = await startMultiRoomLiveRelayServer([
      "--provider",
      "filesystem",
      "--data-dir",
      dataDir,
      "--seal-policy",
      "triggered",
      "--max-rooms",
      "16",
    ]);
    let relay2: { readonly url: string; readonly close: () => Promise<void> } | null = null;
    let docSucc: ArcaDocumentSession | null = null;
    let syncSucc: ArcaRelaySyncSession | null = null;
    let docCatchUp: ArcaDocumentSession | null = null;
    let syncCatchUp: ArcaRelaySyncSession | null = null;
    const thinSucc = new ArcaThinClient({ documentIdHex: doc2, scopeIdHex: scope1 });
    const thinPeerSucc = new ArcaThinClient({ documentIdHex: doc2, scopeIdHex: scope1 });
    const thinAnytime = new ArcaThinClient({ documentIdHex: doc3, scopeIdHex: scope1 });

    try {
      await syncA.connect(relay1.url);
      await syncB.connect(relay1.url);
      await thin1.connect(relay1.url);

      // 1. Healthy room rejects premature sealDocument under --seal-policy triggered
      const initLineage = await thin1.queryLineage();
      assert.deepEqual(initLineage, { predecessor: null, seal: null });
      await assert.rejects(
        () => thin1.sealDocument(doc2, scope1),
        (err: unknown) => isArcaError(err) && err.code === "SealNotAllowed",
      );

      // 2. Seed root text "Hello world" + paragraph on (doc1, scope1)
      const oldTextId = docA.createRootText().created[0]!.idHex;
      docA.insertText(oldTextId, 0, "Hello world");
      docA.createParagraph(0);
      syncA.flushOutboundChanges();
      await waitForCondition(
        () =>
          syncA.getSnapshot().inFlightRequestCount === 0 &&
          docB.readRootTexts().length === 1 &&
          docB.visibleText(oldTextId) === "Hello world",
        5000,
        "initial text replicated to peer B",
      );

      // Verify thin client retains refusedCommands on LimitExceeded too (> 4,096 ops per single non-bulk change)
      const overOpLimitCmd = encodeHostTransaction(
        Array.from({ length: 4_097 }, () => ({
          kind: "insertText" as const,
          textIdHex: oldTextId,
          scalarIndex: 0,
          text: "x",
        })),
      );
      await assert.rejects(
        () => thin1.executeHostCommandBytes(overOpLimitCmd),
        (err: unknown) => isArcaError(err) && err.code === "LimitExceeded",
      );
      assert.equal(thin1.getSnapshot().refusedCommands.length, 1);
      thin1.clearRefusedCommands();
      assert.equal(thin1.getSnapshot().refusedCommands.length, 0);

      // Saturate 256 concurrent frontier heads on (doc1, scope1) from baseSnap so embedded syncA
      // ALSO hits a genuine FrontierHeads LimitExceeded on its 257th concurrent change!
      const baseSnap = docA.snapshot().snapshotBlobBytes;
      const barrierChanges: Uint8Array[] = [];
      for (let i = 0; i < 256; i += 1) {
        const actorHex = `99${i.toString(16).padStart(4, "0")}${"aa".repeat(13)}`;
        const tempRt = ArcaRuntime.fromSnapshot(baseSnap, actorHex);
        try {
          const c = tempRt.clearMark(oldTextId, 0, 1, "core.bold", "Fixed");
          barrierChanges.push(c.outboundChange);
        } finally {
          tempRt.free();
        }
      }
      // Author the 257th concurrent change against baseSnap before the 256 heads land!
      let braveChange: Uint8Array;
      const offlineAuthor = ArcaRuntime.fromSnapshot(baseSnap, idHex(0x88));
      try {
        braveChange = offlineAuthor.insertText(oldTextId, 5, " brave").outboundChange;
      } finally {
        offlineAuthor.free();
      }

      for (const ch of barrierChanges) {
        docB.applyChange(ch);
      }
      docB.requeueOutboundChanges(barrierChanges);
      syncB.flushOutboundChanges();
      await waitForCondition(
        () =>
          syncB.getSnapshot().inFlightRequestCount === 0 &&
          docA.stateHashHex() === docB.stateHashHex(),
        8000,
        "256 concurrent heads landed on relay and fanned out to docA",
      );

      // Now submit the 257th concurrent head via syncA -> LimitExceeded (FrontierHeads)!
      docA.requeueOutboundChanges([braveChange]);
      syncA.flushOutboundChanges();
      await waitForCondition(
        () =>
          syncA.getSnapshot().status === "failed" &&
          syncA.getSnapshot().lastTerminalNack?.code === "LimitExceeded",
        5000,
        "embedded syncA receives FrontierHeads LimitExceeded",
      );

      // Resynchronize syncA from room -> restores room state and retains lastRejectedChanges!
      const resyncRes = await syncA.resynchronizeFromRoom(relay1.url);
      assert.equal(resyncRes.rejectedChanges.length, 1);
      assert.equal(syncA.getSnapshot().lastRejectedChanges.length, 1);
      assert.equal(syncA.getSnapshot().status, "connected");
      assert.equal(docA.visibleText(oldTextId), "Hello world");

      // 3. Seal (doc1, scope1) -> (doc2, scope1) under --seal-policy triggered!
      const sealedLineage = await thin1.sealDocument(doc2, scope1);
      assert.equal(sealedLineage.predecessor, null);
      assert.equal(sealedLineage.seal?.successorDocumentIdHex, doc2);
      assert.equal(sealedLineage.seal?.successorScopeIdHex, scope1);
      assert.deepEqual(thin1.getSnapshot().lineage, sealedLineage);

      // Connected peers syncA and syncB receive live unsolicited ScopeLineage push!
      await waitForCondition(
        () =>
          syncA.getSnapshot().lineage?.seal?.successorDocumentIdHex === doc2 &&
          syncB.getSnapshot().lineage?.seal?.successorDocumentIdHex === doc2,
        5000,
        "live unsolicited ScopeLineage push received by embedded peers",
      );

      // 4. Subsequent writes fail with DocumentSealed, retaining refusedCommands and populating lineage.seal!
      await assert.rejects(
        () =>
          thin1.executeStep({
            kind: "insertText",
            textIdHex: oldTextId,
            scalarIndex: 11,
            text: "!",
          }),
        (err: unknown) => isArcaError(err) && err.code === "DocumentSealed",
      );
      assert.equal(thin1.getSnapshot().refusedCommands.length, 1);

      // Fresh late thin client with no prior lineage push learns lineage.seal from DocumentSealed Nack,
      // and reads + embedded catch-up continue working on sealed (doc1, scope1)!
      await thinLate.connect(relay1.url);
      assert.equal(thinLate.getSnapshot().lineage, null);
      await assert.rejects(
        () =>
          thinLate.executeStep({
            kind: "insertText",
            textIdHex: oldTextId,
            scalarIndex: 0,
            text: "late",
          }),
        (err: unknown) => isArcaError(err) && err.code === "DocumentSealed",
      );
      assert.equal(thinLate.getSnapshot().lineage?.seal?.successorDocumentIdHex, doc2);
      assert.equal((await thinLate.readText(oldTextId)).visible, "Hello world");

      docCatchUp = ArcaDocumentSession.create({
        documentIdHex: doc1,
        scopeIdHex: scope1,
        actorIdHex: idHex(0x85),
      });
      syncCatchUp = new ArcaRelaySyncSession({
        sessionIdHex: idHex(0x85),
        document: docCatchUp,
      });
      await syncCatchUp.connect(relay1.url);
      assert.equal(docCatchUp.visibleText(oldTextId), "Hello world");
      docCatchUp.insertText(oldTextId, 0, "late ");
      await waitForCondition(
        () =>
          syncCatchUp!.getSnapshot().status === "failed" &&
          syncCatchUp!.getSnapshot().lastTerminalNack?.code === "DocumentSealed",
        5000,
        "embedded write to sealed room receives DocumentSealed Nack",
      );
      assert.equal(
        syncCatchUp.getSnapshot().lineage?.seal?.successorDocumentIdHex,
        doc2,
      );
      await syncCatchUp.resynchronizeFromRoom(relay1.url);
      assert.equal(syncCatchUp.getSnapshot().lastRejectedChanges.length, 1);

      // 5. Plan re-application on sealed (doc1, scope1) for both embedded and thin clients!
      const embPlan = await syncA.planRejectedChangesReapplication();
      const thinPlan = await thin1.planRefusedCommandsReapplication();
      assert.equal(embPlan.plan.successorDocumentIdHex, doc2);
      assert.equal(embPlan.plan.steps.length, 1);
      assert.equal(thinPlan.plan.successorDocumentIdHex, doc2);
      assert.equal(thinPlan.plan.steps.length, 1);

      // 6. Restart arcanine-relay --multi-room --provider filesystem on the same dataDir
      //    (with --seal-policy anytime so we also verify anytime sealing)!
      syncCatchUp.dispose();
      syncCatchUp = null;
      thinLate.disconnect();
      thin1.disconnect();
      syncA.disconnect();
      syncB.disconnect();
      await relay1.close();

      relay2 = await startMultiRoomLiveRelayServer([
        "--provider",
        "filesystem",
        "--data-dir",
        dataDir,
        "--seal-policy",
        "anytime",
        "--max-rooms",
        "16",
      ]);

      // Verify durable seal lineage survived restart on (doc1, scope1)
      await thin1.connect(relay2.url);
      const recoveredSealLineage = await thin1.queryLineage();
      assert.equal(recoveredSealLineage.seal?.successorDocumentIdHex, doc2);

      // Verify --seal-policy anytime allows immediate sealing on a fresh healthy room (doc3, scope1)
      await thinAnytime.connect(relay2.url);
      const anytimeLineage = await thinAnytime.sealDocument(doc4, scope1);
      assert.equal(anytimeLineage.seal?.successorDocumentIdHex, doc4);

      // 7. Connect embedded + thin clients to successor (doc2, scope1), verify predecessor link,
      //    perform a concurrent peer edit BEFORE re-application, apply both plans, verify convergence + undo/redo!
      docSucc = ArcaDocumentSession.create({
        documentIdHex: doc2,
        scopeIdHex: scope1,
        actorIdHex: idHex(0x86),
      });
      syncSucc = new ArcaRelaySyncSession({
        sessionIdHex: idHex(0x86),
        document: docSucc,
      });
      await syncSucc.connect(relay2.url);
      await thinSucc.connect(relay2.url);
      await thinPeerSucc.connect(relay2.url);

      const succLineage = await thinSucc.queryLineage();
      assert.equal(succLineage.predecessor?.predecessorDocumentIdHex, doc1);
      assert.equal(succLineage.predecessor?.predecessorScopeIdHex, scope1);
      assert.equal((await syncSucc.queryLineage()).predecessor?.predecessorDocumentIdHex, doc1);

      const newRootTexts = await thinSucc.readRootTexts();
      assert.equal(newRootTexts.length, 1);
      const newHelloTextId = newRootTexts[0]!;
      assert.equal(docSucc.visibleText(newHelloTextId), "Hello world");

      // Concurrent peer edit in (doc2, scope1) BEFORE re-application!
      await thinPeerSucc.executeStep({
        kind: "insertText",
        textIdHex: newHelloTextId,
        scalarIndex: 0,
        text: "[LIVE] ",
      });
      await waitForCondition(
        () => docSucc!.visibleText(newHelloTextId) === "[LIVE] Hello world",
        5000,
        "concurrent edit replicated to embedded successor replica",
      );

      // Apply embedded reapply plan + flush, and execute thin reapply plan!
      docSucc.applyReapplyPlan(embPlan.plan);
      syncSucc.flushOutboundChanges();
      await waitForCondition(
        () => syncSucc!.getSnapshot().inFlightRequestCount === 0,
        5000,
        "embedded reapply plan acked",
      );

      const thinReapplyOutcome = await thinSucc.executeReapplyPlan(thinPlan.plan);
      assert.equal(thinReapplyOutcome.canUndo, true);

      await waitForCondition(
        () => docSucc!.visibleText(newHelloTextId) === "[LIVE] Hello brave world!",
        5000,
        "both reapply plans converged on successor",
      );
      assert.equal((await thinSucc.readText(newHelloTextId)).visible, "[LIVE] Hello brave world!");
      assert.equal(
        (await thinPeerSucc.readText(newHelloTextId)).visible,
        "[LIVE] Hello brave world!",
      );
      assert.equal(thinSucc.getSnapshot().stateHashHex, docSucc.stateHashHex());

      // Thin undo() and redo() of the re-applied plan!
      const undoOutcome = await thinSucc.undo();
      assert.equal(undoOutcome.canRedo, true);
      assert.equal((await thinSucc.readText(newHelloTextId)).visible, "[LIVE] Hello brave world");

      const redoOutcome = await thinSucc.redo();
      assert.equal(redoOutcome.canUndo, true);
      assert.equal((await thinSucc.readText(newHelloTextId)).visible, "[LIVE] Hello brave world!");

      syncA.clearRejectedChanges();
      assert.equal(syncA.getSnapshot().lastRejectedChanges.length, 0);
    } finally {
      thinAnytime.disconnect();
      thinPeerSucc.disconnect();
      thinSucc.disconnect();
      thinLate.disconnect();
      thin1.disconnect();
      syncSucc?.dispose();
      docSucc?.free();
      syncCatchUp?.dispose();
      docCatchUp?.free();
      syncA.dispose();
      syncB.dispose();
      docA.free();
      docB.free();
      await relay1.close();
      if (relay2) {
        await relay2.close();
      }
      rmSync(dataDir, { recursive: true, force: true });
    }
  });

  test("dist/client.bundle.mjs and dist/thin_client.js expose RM10c reapply_plan and wire_frames APIs with zero WASM or Node built-in dependencies", async () => {
    const clientBundleSource = readFileSync(
      join(__dirname, "../dist/client.bundle.mjs"),
      "utf8",
    );
    const thinCjsSource = readFileSync(join(__dirname, "../dist/thin_client.js"), "utf8");

    assert.doesNotMatch(
      clientBundleSource,
      /WebAssembly|collab_wasm|WasmRuntime|__arca_web_wasm|\brequire\s*\(|['"]node:/,
    );
    assert.doesNotMatch(
      thinCjsSource,
      /WebAssembly|collab_wasm|WasmRuntime|__arca_web_wasm|['"]node:/,
    );

    const clientEsm = (await (new Function(
      "u",
      "return import(u);",
    ) as (u: string) => Promise<Record<string, unknown>>)(
      pathToFileURL(join(__dirname, "../dist/client.bundle.mjs")).href,
    ));
    assert.equal(clientEsm.SUCCESSOR_REAPPLY_PLAN_VERSION, 1);
    assert.equal(typeof clientEsm.decodeSuccessorReapplyPlan, "function");
    assert.equal(typeof clientEsm.encodeSuccessorReapplyPlan, "function");
    assert.equal(typeof clientEsm.parseDocumentSealedDiagnostic, "function");
    assert.equal(typeof clientEsm.createSealRequestFrame, "function");
    assert.equal(typeof clientEsm.createCommandExecuteReapplyPlanFrame, "function");
  });

  test("M3 & M5: insertion-only applyReapplyPlan undo stack, PlanReapplyResponse during activeCatchUp, lineage reset on connect(), and handshake DocumentSealed diagnostic", async () => {
    const predDoc = idHex(0xb1);
    const predScope = idHex(0xb2);
    const succDoc = idHex(0xb3);
    const succScope = idHex(0xb4);
    const predHash = "aa".repeat(32);

    // 1. M3: applyReapplyPlan with non-insertion step (setMark) must NOT push onto localUndoStack,
    //    so undoLastLocalChange() undoes the prior insertion instead of throwing UnsupportedUndo!
    const succSession = ArcaDocumentSession.create({
      documentIdHex: succDoc,
      scopeIdHex: succScope,
      actorIdHex: idHex(0xb5),
    });
    try {
      const rootId = succSession.createRootText().created[0]!.idHex;
      succSession.insertText(rootId, 0, "abc");
      assert.equal(succSession.visibleText(rootId), "abc");

      const planWithSetMark: ArcaSuccessorReapplyPlan = {
        planFormatVersion: 1,
        predecessorDocumentIdHex: predDoc,
        predecessorScopeIdHex: predScope,
        predecessorStateHashHex: predHash,
        successorDocumentIdHex: succDoc,
        successorScopeIdHex: succScope,
        sourceChangeIdsHex: [],
        steps: [
          {
            kind: "setMark",
            text: { kind: "concrete", idHex: rootId },
            span: {
              start: { kind: "scalar", scalarIndex: 0 },
              end: { kind: "scalar", scalarIndex: 3 },
            },
            key: "core.bold",
            value: Cbor.bool(true),
            boundaryMode: "Fixed",
          },
        ],
        skipped: [],
      };
      succSession.applyReapplyPlan(planWithSetMark, { undoable: true });
      const undone = succSession.undoLastLocalChange();
      assert.ok(undone !== null, "prior insertText should remain undoable");
      assert.equal(succSession.visibleText(rootId), "");

      // Pure single-chunk insertion plan DOES push onto localUndoStack and undoes cleanly!
      const pureInsertPlan: ArcaSuccessorReapplyPlan = {
        ...planWithSetMark,
        steps: [
          {
            kind: "insertText",
            text: { kind: "concrete", idHex: rootId },
            pos: { kind: "scalar", scalarIndex: 0 },
            content: "xyz",
          },
        ],
      };
      succSession.applyReapplyPlan(pureInsertPlan, { undoable: true });
      assert.equal(succSession.visibleText(rootId), "xyz");
      assert.ok(succSession.undoLastLocalChange() !== null);
      assert.equal(succSession.visibleText(rootId), "");
    } finally {
      succSession.free();
    }

    // 2. M5: PlanReapplyResponse arriving during activeCatchUp resolves cleanly without protocol failure,
    //    handshake Nack("DocumentSealed") populates lineage.seal, and connect() resets stale lineage!
    const docRelay = ArcaDocumentSession.create({
      documentIdHex: predDoc,
      scopeIdHex: predScope,
      actorIdHex: idHex(0xb6),
    });
    let currentRelaySocket = new FakeRelaySocket();
    const syncRelay = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xb7),
      document: docRelay,
      webSocketFactory: () => currentRelaySocket,
    });

    try {
      // Handshake Nack("DocumentSealed") on ArcaRelaySyncSession populates lineage.seal!
      const sealedDiag = `successor_document_id=${succDoc};successor_scope_id=${succScope};sealed_state_hash=${predHash}`;
      const sealedConnectRejects = assert.rejects(syncRelay.connect("ws://fake-sealed-hello"));
      currentRelaySocket.open();
      await currentRelaySocket.deliver(
        relayReply(currentRelaySocket.frame(0), nackPayload("DocumentSealed", sealedDiag)),
      );
      await sealedConnectRejects;
      assert.deepEqual(syncRelay.getSnapshot().lineage?.seal, {
        successorDocumentIdHex: succDoc,
        successorScopeIdHex: succScope,
        sealedStateHashHex: predHash,
        sealedHeadsHex: [],
      });

      // Subsequent connect() resets stale lineage to null!
      currentRelaySocket = new FakeRelaySocket();
      const connectOk = syncRelay.connect("ws://fake-open-ok");
      assert.equal(syncRelay.getSnapshot().lineage, null);
      currentRelaySocket.open();
      await currentRelaySocket.deliver(
        relayReply(currentRelaySocket.frame(0), fakeServerHelloPayload(docRelay)),
      );
      await connectOk;
      assert.equal(syncRelay.getSnapshot().lineage, null);

      // Start planRejectedChangesReapplication, then start catchUp() so activeCatchUp !== null,
      // and deliver PlanReapplyResponse BEFORE CatchUpBatch(done: true)!
      const emptyPlan: ArcaSuccessorReapplyPlan = {
        planFormatVersion: 1,
        predecessorDocumentIdHex: predDoc,
        predecessorScopeIdHex: predScope,
        predecessorStateHashHex: predHash,
        successorDocumentIdHex: succDoc,
        successorScopeIdHex: succScope,
        sourceChangeIdsHex: [],
        steps: [],
        skipped: [],
      };
      const emptyPlanBytes = encodeSuccessorReapplyPlan(emptyPlan);
      const planPromise = syncRelay.planRejectedChangesReapplication([]);
      const planReqFrame = currentRelaySocket.frame(1);
      assert.equal(planReqFrame.frameType, ArcaWireFrameType.PlanReapplyRequest);

      const catchUpPromise = syncRelay.catchUp();
      const catchUpReqFrame = currentRelaySocket.frame(2);
      assert.equal(catchUpReqFrame.frameType, ArcaWireFrameType.VersionSummary);

      await currentRelaySocket.deliver(
        createPlanReapplyResponseFrame({
          sessionIdHex: idHex(0xb7),
          documentIdHex: predDoc,
          scopeIdHex: predScope,
          requestId: planReqFrame.requestId!,
          planBytes: emptyPlanBytes,
        }),
      );
      await currentRelaySocket.deliver(
        createCatchUpBatchFrame({
          sessionIdHex: idHex(0xb7),
          documentIdHex: predDoc,
          scopeIdHex: predScope,
          requestId: catchUpReqFrame.requestId!,
          changes: [],
          done: true,
          stateHashHex: docRelay.stateHashHex(),
        }),
      );

      const resolvedPlan = await planPromise;
      assert.deepEqual(resolvedPlan.plan, emptyPlan);
      await catchUpPromise;
      assert.equal(syncRelay.getSnapshot().status, "connected");
    } finally {
      syncRelay.dispose();
      docRelay.free();
    }

    // 3. M5 on ArcaThinClient: handshake Nack("DocumentSealed") populates lineage.seal, and connect() resets it!
    let currentThinSocket = new FakeRelaySocket();
    const thinClient = new ArcaThinClient({
      documentIdHex: predDoc,
      scopeIdHex: predScope,
      webSocketFactory: () => currentThinSocket,
    });
    try {
      const sealedDiag = `successor_document_id=${succDoc};successor_scope_id=${succScope};sealed_state_hash=${predHash}`;
      const thinSealedRejects = assert.rejects(thinClient.connect("ws://fake-thin-sealed"));
      currentThinSocket.open();
      await currentThinSocket.deliver(
        relayReply(currentThinSocket.frame(0), nackPayload("DocumentSealed", sealedDiag)),
      );
      await thinSealedRejects;
      assert.deepEqual(thinClient.getSnapshot().lineage?.seal, {
        successorDocumentIdHex: succDoc,
        successorScopeIdHex: succScope,
        sealedStateHashHex: predHash,
        sealedHeadsHex: [],
      });

      // Subsequent connect() resets stale lineage to null immediately!
      currentThinSocket = new FakeRelaySocket();
      const nextRejects = assert.rejects(thinClient.connect("ws://fake-thin-next"));
      assert.equal(thinClient.getSnapshot().lineage, null);
      currentThinSocket.close();
      await nextRejects;
    } finally {
      thinClient.disconnect();
    }
  });
});

describe("RM6c Deliverable 1: WASM v1.1 parity, structured ArcaError, identity getters, arbitrary CBOR setMark, batched applyChanges, and R0 projections", () => {
  test("ABI v1.1 handshake, capabilities, structured ArcaError diagnostics, runtime identity getters, arbitrary CBOR setMark, batched applyChanges rollback, and R0 projection stream", async () => {
    assert.equal(PROJECTION_PATCH_BATCH_VERSION, 1);

    // 1. abiVersion, checkAbiVersion, and abiCapabilities
    const ver = ArcaRuntime.abiVersion();
    assert.deepEqual(ver, { major: 1, minor: 2 });
    assert.deepEqual(ArcaRuntime.checkAbiVersion(1, 0), { major: 1, minor: 2 });
    assert.deepEqual(ArcaRuntime.checkAbiVersion(1, 1), { major: 1, minor: 2 });
    assert.deepEqual(ArcaRuntime.checkAbiVersion(1, 2), { major: 1, minor: 2 });

    assert.throws(
      () => ArcaRuntime.checkAbiVersion(1, 3),
      (err: unknown) => {
        assert.ok(isArcaError(err));
        assert.equal(err.code, "UnsupportedArtifactVersion");
        assert.equal(err.status, 17);
        assert.equal(err.subcode, 7);
        assert.equal(err.primaryValue, (1n << 16n) | 3n);
        assert.equal(err.secondaryValue, (1n << 16n) | 2n);
        const cloned = structuredClone(err);
        assert.equal(cloned.status, 17);
        assert.equal(cloned.subcode, 7);
        assert.equal(cloned.primaryValue, (1n << 16n) | 3n);
        assert.equal(cloned.secondaryValue, (1n << 16n) | 2n);
        return true;
      },
    );
    assert.throws(
      () => ArcaRuntime.checkAbiVersion(2, 0),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "UnsupportedArtifactVersion" &&
        err.status === 17 &&
        err.subcode === 7,
    );

    const caps = ArcaRuntime.abiCapabilities();
    assert.deepEqual(caps, {
      major: 1,
      minor: 2,
      defaultChangeBodyVersion: CHANGE_BODY_VERSION,
      defaultCanonicalStateEpoch: CANONICAL_STATE_EPOCH,
      defaultSnapshotFormatVersion: SNAPSHOT_BLOB_VERSION,
      defaultProtocolVersion: WIRE_PROTOCOL_VERSION,
      patchFormatVersion: 1,
      textAnchorVersion: 1,
      supportedChangeBodyMask: 1 << (CHANGE_BODY_VERSION - 1),
      supportedStateEpochMask: 1 << (CANONICAL_STATE_EPOCH - 1),
      supportedSnapshotVersionMask: 1 << (SNAPSHOT_BLOB_VERSION - 1),
      supportedProtocolVersionMask: 1 << (WIRE_PROTOCOL_VERSION - 1),
      capabilityFlags: 0x000000e5,
    });

    // 2. Structured ArcaError diagnostics on invalid hex length
    assert.throws(
      () =>
        ArcaRuntime.create({
          documentIdHex: "abcd",
          scopeIdHex: idHex(0x12),
          actorIdHex: idHex(0x13),
        }),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "InvalidHexLength" &&
        err.status === 2 &&
        err.subcode === 0 &&
        err.primaryValue === 4n &&
        err.secondaryValue === 32n,
    );

    // 3. Identity getters on new, fromSnapshot, and seedSuccessor + arbitrary CBOR setMark
    const docHex = idHex(0x21);
    const scopeHex = idHex(0x22);
    const actorHex = idHex(0x23);
    const rtA = ArcaRuntime.create({
      documentIdHex: docHex.toUpperCase(),
      scopeIdHex: scopeHex.toUpperCase(),
      actorIdHex: actorHex.toUpperCase(),
    });
    const rtB = ArcaRuntime.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: idHex(0x24),
    });

    try {
      assert.equal(rtA.documentId(), docHex);
      assert.equal(rtA.scopeId(), scopeHex);
      assert.equal(rtA.actorId(), actorHex);
      assert.equal(rtA.documentIdHex, docHex);
      assert.equal(rtA.scopeIdHex, scopeHex);
      assert.equal(rtA.actorIdHex, actorHex);

      // Initial projection cursor
      const c0 = rtA.projectionCursor();
      assert.equal(c0.instanceIdHex.length, 32);
      assert.notEqual(c0.instanceIdHex, "00".repeat(16));
      assert.equal(c0.revision, 0n);

      // Projected host command: CreateRootText
      const projCreate = rtA.transactProjectedHostCommand(
        c0.instanceIdHex,
        0n,
        true,
        encodeHostStep(createRootTextStep()),
      );
      const textIdHex = projCreate.commit.created[0]!.idHex;
      assert.equal(projCreate.patchBatch.batchVersion, 1);
      assert.equal(projCreate.patchBatch.patchFormatVersion, 1);
      assert.equal(projCreate.patchBatch.instanceIdHex, c0.instanceIdHex);
      assert.equal(projCreate.patchBatch.baseRevision, 0n);
      assert.equal(projCreate.patchBatch.revision, 1n);
      assert.deepEqual(projCreate.patchBatch.diagnostics, []);
      assert.deepEqual(
        encodeProjectionPatchBatch(projCreate.patchBatch),
        projCreate.patchBatchBytes,
      );
      assert.deepEqual(rtA.projectionCursor(), {
        instanceIdHex: c0.instanceIdHex,
        revision: 1n,
      });

      // Stale revision and mismatched instance fail closed with structured RevisionMismatch (21)
      assert.throws(
        () =>
          rtA.transactProjectedHostCommand(
            c0.instanceIdHex,
            0n,
            true,
            encodeHostStep(createRootTextStep()),
          ),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "StaleProjectionRevision" &&
          err.status === 21 &&
          err.subcode === 1 &&
          err.primaryValue === 0n &&
          err.secondaryValue === 1n,
      );
      assert.throws(
        () =>
          rtA.transactProjectedHostCommand(
            idHex(0xfe),
            1n,
            true,
            encodeHostStep(createRootTextStep()),
          ),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "ProjectionInstanceMismatch" &&
          err.status === 21 &&
          err.subcode === 2,
      );

      // Arbitrary CBOR setMark via runtime.setMark AND via transact CommandBatch!
      const ins1 = rtA.insertText(textIdHex, 0, "ArcaNine Web");
      const linkVal = Cbor.map([
        [Cbor.text("target"), Cbor.text("_blank")],
        [Cbor.text("url"), Cbor.text("https://arcanine.dev")],
      ]);
      const mark1 = rtA.setMark(textIdHex, 0, 8, "core.link", linkVal, "Fixed");
      const secondLinkVal = Cbor.map([
        [Cbor.text("url"), Cbor.text("https://arcanine.dev/docs")],
      ]);
      const mark2 = rtA.transact(true, [
        {
          kind: "setMark",
          textIdHex,
          startScalar: 9,
          endScalar: 12,
          key: "core.link",
          value: encodeCborValue(secondLinkVal),
          boundaryMode: "Expanding",
        },
      ]);

      // Out-of-catalog mark key returns structured InvalidRange (status 8)
      assert.throws(
        () =>
          rtA.setMark(
            textIdHex,
            0,
            3,
            "custom.unknown",
            Cbor.array([Cbor.null()]),
            "Fixed",
          ),
        (err: unknown) =>
          isArcaError(err) && err.code === "InvalidRange" && err.status === 8,
      );

      const textView = rtA.readText(textIdHex);
      assert.equal(textView.visible, "ArcaNine Web");
      const linkMarks = textView.marks.filter((m) => m.key === "core.link");
      assert.equal(linkMarks.length, 2);
      assert.deepEqual(linkMarks[0]!.value, decodeCborRoot(encodeCborValue(linkVal)));
      assert.deepEqual(linkMarks[1]!.value, secondLinkVal);

      // Snapshot round-trip reads IDs directly from WASM handle
      const projSnap = rtA.projectionSnapshot();
      assert.deepEqual(projSnap.cursor, rtA.projectionCursor());
      assert.equal(projSnap.artifact.kernelStateHashHex, rtA.stateHashHex());
      const restored = ArcaRuntime.fromSnapshot(projSnap.artifact.snapshotBlobBytes, idHex(0x25));
      try {
        assert.equal(restored.documentId(), docHex);
        assert.equal(restored.scopeId(), scopeHex);
        assert.equal(restored.actorId(), idHex(0x25));
        assert.equal(restored.stateHashHex(), rtA.stateHashHex());
      } finally {
        restored.free();
      }

      // Batched applyChanges + atomic all-or-nothing rollback on invalid trailing change!
      const bHashBefore = rtB.stateHashHex();
      const corruptBatch = encodeChangeBatchCbor([
        projCreate.commit.outboundChange,
        ins1.outboundChange,
        new Uint8Array([0xff, 0x00, 0x01]),
      ]);
      assert.throws(
        () => rtB.applyChanges(corruptBatch),
        (err: unknown) => isArcaError(err),
      );
      assert.equal(rtB.stateHashHex(), bHashBefore, "failed batch must roll back completely");
      assert.deepEqual(rtB.readRootTexts(), []);

      // Valid applyChangesProjected on rtB
      const bCursor0 = rtB.projectionCursor();
      assert.equal(bCursor0.revision, 0n);
      const validChanges = [
        projCreate.commit.outboundChange,
        ins1.outboundChange,
        mark1.outboundChange,
        mark2.outboundChange,
      ];
      const projApply = rtB.applyChangesProjected(validChanges);
      assert.equal(projApply.apply.acceptedChanges, 4);
      assert.equal(projApply.apply.pendingChanges, 0);
      assert.equal(projApply.apply.stateHashHex, rtA.stateHashHex());
      assert.equal(projApply.patchBatch.instanceIdHex, bCursor0.instanceIdHex);
      assert.equal(projApply.patchBatch.baseRevision, 0n);
      assert.equal(projApply.patchBatch.revision, 1n);
      assert.ok(projApply.patchBatch.patches.length > 0);
      assert.deepEqual(
        encodeProjectionPatchBatch(projApply.patchBatch),
        projApply.patchBatchBytes,
      );

      // Duplicate redelivery produces no-op batch with baseRevision === revision === 1n
      const dupApply = rtB.applyChangesProjected([ins1.outboundChange]);
      assert.equal(dupApply.patchBatch.baseRevision, 1n);
      assert.equal(dupApply.patchBatch.revision, 1n);
      assert.deepEqual(dupApply.patchBatch.patches, []);

      // validatePatchBatch classifications and ResyncRequired subcodes 3..6
      const vApply = ArcaRuntime.validatePatchBatch(
        bCursor0.instanceIdHex,
        0n,
        projApply.patchBatchBytes,
      );
      assert.deepEqual(vApply, {
        disposition: "apply",
        nextCursor: { instanceIdHex: bCursor0.instanceIdHex, revision: 1n },
      });

      const vOld = ArcaRuntime.validatePatchBatch(
        bCursor0.instanceIdHex,
        1n,
        projApply.patchBatchBytes,
      );
      assert.deepEqual(vOld, {
        disposition: "ignored_old",
        nextCursor: { instanceIdHex: bCursor0.instanceIdHex, revision: 1n },
      });

      // Subcode 3: DifferentInstance
      assert.throws(
        () =>
          ArcaRuntime.validatePatchBatch(idHex(0x99), 0n, projApply.patchBatchBytes),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "ResyncRequired" &&
          err.status === 21 &&
          err.subcode === 3,
      );

      // Subcode 4: UnsupportedVersion
      const badVerBytes = encodeCborValue(
        Cbor.array([
          Cbor.uint(2),
          Cbor.uint(1),
          Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x11)),
          Cbor.uint(0),
          Cbor.uint(0),
          Cbor.array([]),
          Cbor.array([]),
        ]),
      );
      assert.throws(
        () => ArcaRuntime.validatePatchBatch(idHex(0x11), 0n, badVerBytes),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "ResyncRequired" &&
          err.status === 21 &&
          err.subcode === 4,
      );

      // Subcode 5: InvalidBatch (baseRevision 0 -> revision 2)
      const badSpanBytes = encodeCborValue(
        Cbor.array([
          Cbor.uint(1),
          Cbor.uint(1),
          Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x11)),
          Cbor.uint(0),
          Cbor.uint(2),
          Cbor.array([]),
          Cbor.array([]),
        ]),
      );
      assert.throws(
        () => ArcaRuntime.validatePatchBatch(idHex(0x11), 0n, badSpanBytes),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "ResyncRequired" &&
          err.status === 21 &&
          err.subcode === 5,
      );

      // Subcode 6: SequenceMismatch (cursor at 0, batch baseRevision 1 -> revision 2)
      const gapBatchBytes = encodeProjectionPatchBatch({
        batchVersion: 1,
        patchFormatVersion: 1,
        instanceIdHex: bCursor0.instanceIdHex,
        baseRevision: 1n,
        revision: 2n,
        patches: projApply.patchBatch.patches,
        diagnostics: [],
      });
      assert.throws(
        () =>
          ArcaRuntime.validatePatchBatch(bCursor0.instanceIdHex, 0n, gapBatchBytes),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "ResyncRequired" &&
          err.status === 21 &&
          err.subcode === 6,
      );

      // Pure-TS patch_codec round-trip across diagnostics + Unrecognized patch + client bundle export
      const syntheticBatch = {
        batchVersion: 1,
        patchFormatVersion: 1,
        instanceIdHex: idHex(0x44),
        baseRevision: 4n,
        revision: 5n,
        patches: [
          ...projApply.patchBatch.patches,
          {
            kind: "Unrecognized" as const,
            kindTag: 99,
            rawHex: bytesToLowerHex(
              encodeCborValue(
                Cbor.array([
                  Cbor.uint(99),
                  Cbor.array([Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x55))]),
                ]),
              ),
            ),
            targetIdHex: idHex(0x55),
          },
        ],
        diagnostics: [
          { kind: "pendingDependencies" as const, count: 3 },
          {
            kind: "actorFork" as const,
            actorIdHex: idHex(0x61),
            canonicalChangeIdHex: "11".repeat(32),
            quarantinedChangeIdHex: "22".repeat(32),
          },
          {
            kind: "quarantined" as const,
            changeIdsHex: ["22".repeat(32), "33".repeat(32)],
          },
        ],
      };
      const encodedSynthetic = encodeProjectionPatchBatch(syntheticBatch);
      const decodedSynthetic = decodeProjectionPatchBatch(encodedSynthetic);
      assert.deepEqual(decodedSynthetic, syntheticBatch);
      assert.deepEqual(
        decodePatchListV1(encodePatchListV1(syntheticBatch.patches)),
        syntheticBatch.patches,
      );

      const clientEsm = (await (new Function(
        "u",
        "return import(u);",
      ) as (u: string) => Promise<Record<string, unknown>>)(
        pathToFileURL(join(__dirname, "../dist/client.bundle.mjs")).href,
      ));
      assert.equal(typeof clientEsm.decodeProjectionPatchBatch, "function");
      assert.equal(typeof clientEsm.encodeProjectionPatchBatch, "function");
      assert.equal(typeof clientEsm.encodePatchListV1, "function");
    } finally {
      rtA.free();
      rtB.free();
    }
  });
});

describe("RM6c Deliverable 2: Read queries 7 (resolveReference) & 8 (effectiveRegistry) and rootChildren", () => {
  test("encodeReadQuery, closed view decoders, ArcaRuntime, ArcaDocumentSession, ArcaWorkerRuntimeClient, and ArcaThinClient support queries 7 & 8 and rootChildren", async () => {
    // 1. encodeReadQuery for 7 and 8 + closed validation
    const compHex = idHex(0x31);
    const q7 = encodeReadQuery({
      kind: "resolveReference",
      componentIdHex: compHex,
      field: "target_ref",
    });
    assert.deepEqual(
      decodeCborRoot(q7),
      Cbor.array([
        Cbor.uint(7),
        Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x31)),
        Cbor.text("target_ref"),
      ]),
    );
    const q8 = encodeReadQuery({ kind: "effectiveRegistry" });
    assert.deepEqual(decodeCborRoot(q8), Cbor.array([Cbor.uint(8)]));

    assert.throws(
      () =>
        encodeReadQuery({
          kind: "resolveReference",
          componentIdHex: compHex,
          field: "",
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        encodeReadQuery({
          kind: "resolveReference",
          componentIdHex: compHex,
          field: "a".repeat(65),
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );

    // 2. Closed decodeReferenceResolutionView across null, 0..=4, and malformed shapes
    assert.equal(decodeReferenceResolutionView(Uint8Array.of(0xf6)), null);
    const expectedStates = [
      [0, "resolved"],
      [1, "missingLoadable"],
      [2, "tombstoned"],
      [3, "inaccessible"],
      [4, "invalidType"],
    ] as const;
    for (const [tag, state] of expectedStates) {
      const encoded = encodeCborValue(
        Cbor.array([
          Cbor.uint(tag),
          Cbor.array([
            Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x41)),
            Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x42)),
          ]),
        ]),
      );
      assert.deepEqual(decodeReferenceResolutionView(encoded), {
        state,
        targetScopeIdHex: idHex(0x41),
        targetComponentIdHex: idHex(0x42),
      });
    }
    assert.throws(
      () =>
        decodeReferenceResolutionView(
          encodeCborValue(
            Cbor.array([
              Cbor.uint(5),
              Cbor.array([
                Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x41)),
                Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x42)),
              ]),
            ]),
          ),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        decodeReferenceResolutionView(
          encodeCborValue(
            Cbor.array([
              Cbor.uint(0),
              Cbor.array([
                Cbor.bytes(Uint8Array.from({ length: 15 }, () => 0x41)),
                Cbor.bytes(Uint8Array.from({ length: 16 }, () => 0x42)),
              ]),
            ]),
          ),
        ),
      (err: unknown) => isArcaError(err) && err.code === "InvalidIdLength",
    );

    // 3. End-to-end ArcaDocumentSession + ArcaRuntime queries 7, 8, and rootChildren
    const docId = idHex(0x51);
    const scopeId = idHex(0x52);
    const session = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x53),
    });

    const customDefCbor = manifestJsonToCborValue({
      manifest_format: 1,
      type_id: "acme.card-link",
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {
        linked_para: {
          kind: "reference",
          state_class: "replicated",
          required: false,
          target_definitions: [{ type_id: "core.paragraph", schema_version: 1 }],
          integrity: "soft_loadable",
          scope_policy: "same_document",
          immutable: false,
        },
      },
      slots: {},
      commands: [
        { name: "create", runtime_command: "CreateComponent", atomic: true },
        { name: "attach", runtime_command: "AttachComponent", atomic: true },
        { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
      ],
      anchors: [],
      capabilities: [],
      migration_policy: "explicit_only",
    });

    const worker = new ArcaWorkerRuntimeClient();
    const wasmBytes = readFileSync(
      join(__dirname, "../dist/collab_wasm_bg.wasm"),
    );

    try {
      const p1 = session.createParagraph(0);
      const p1Id = p1.created.find((c) => c.kind === "component")!.idHex;
      const h1 = session.createHeading(2, 1);
      const h1Id = h1.created.find((c) => c.kind === "component")!.idHex;
      assert.deepEqual(session.rootChildren(), [p1Id, h1Id]);
      assert.deepEqual(
        session.rootChildren(),
        session.readChildren({ kind: "scopeRoot" }),
      );

      // Append custom definition (op 131)
      const appendRes = session.transactHostCommand(
        false,
        encodeHostStep({
          kind: "appendRegistryDefinitions",
          definitions: [customDefCbor],
        }),
      );
      const regEntries = session.effectiveRegistry();
      assert.equal(regEntries.length, 25);
      for (let i = 1; i < regEntries.length; i += 1) {
        assert.ok(
          regEntries[i - 1]!.definitionHashHex < regEntries[i]!.definitionHashHex,
          "effectiveRegistry entries are strictly ascending by hash",
        );
      }
      const customEntry = regEntries.find((e) => e.typeId === "acme.card-link");
      assert.ok(customEntry !== undefined);
      assert.equal(customEntry.schemaVersion, 1);
      assert.equal(customEntry.stateProfile, "core.generic.v1");
      assert.deepEqual(
        customEntry.definition,
        decodeCborRoot(encodeCborValue(customDefCbor)),
      );
      assert.deepEqual(customEntry.manifestBytes, encodeCborValue(customDefCbor));

      // Closed validation on decodeEffectiveRegistryView: reject unsorted hashes & invalid manifest maps
      const validViewBytes = session.readBytes(encodeReadQuery({ kind: "effectiveRegistry" }));
      assert.equal(decodeEffectiveRegistryView(validViewBytes).length, 25);
      assert.throws(
        () =>
          decodeEffectiveRegistryView(
            encodeCborValue(
              Cbor.array([
                Cbor.array([
                  Cbor.bytes(Uint8Array.from({ length: 32 }, () => 0xbb)),
                  customDefCbor,
                ]),
                Cbor.array([
                  Cbor.bytes(Uint8Array.from({ length: 32 }, () => 0xaa)),
                  customDefCbor,
                ]),
              ]),
            ),
          ),
        (err: unknown) => isArcaError(err) && err.code === "Structural",
      );
      assert.throws(
        () =>
          decodeEffectiveRegistryView(
            encodeCborValue(
              Cbor.array([
                Cbor.array([
                  Cbor.bytes(Uint8Array.from({ length: 32 }, () => 0xaa)),
                  Cbor.map([[Cbor.text("manifest_format"), Cbor.uint(2)]]),
                ]),
              ]),
            ),
          ),
        (err: unknown) => isArcaError(err) && err.code === "Structural",
      );

      // Create custom component with unset optional reference -> null
      const pinnedCard = session.resolveDefinition("acme.card-link", 1);
      const cUnset = session.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: pinnedCard,
          initialFields: [],
          references: [],
        }),
      );
      const unsetCardId = cUnset.created.find((c) => c.kind === "component")!.idHex;
      assert.equal(session.resolveReference(unsetCardId, "linked_para"), null);

      // Create custom component referencing p1Id -> resolved, then tombstone p1Id -> tombstoned
      const cResolved = session.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: pinnedCard,
          initialFields: [],
          references: [
            [
              "linked_para",
              { targetScopeIdHex: scopeId, targetComponentIdHex: p1Id },
            ],
          ],
        }),
      );
      const resolvedCardId = cResolved.created.find((c) => c.kind === "component")!.idHex;
      assert.deepEqual(session.resolveReference(resolvedCardId, "linked_para"), {
        state: "resolved",
        targetScopeIdHex: scopeId,
        targetComponentIdHex: p1Id,
      });

      // Missing loadable target in same scope -> "missingLoadable"
      const cMissing = session.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: pinnedCard,
          initialFields: [],
          references: [
            [
              "linked_para",
              { targetScopeIdHex: scopeId, targetComponentIdHex: idHex(0x9b) },
            ],
          ],
        }),
      );
      const missingCardId = cMissing.created.find((c) => c.kind === "component")!.idHex;
      assert.deepEqual(session.resolveReference(missingCardId, "linked_para"), {
        state: "missingLoadable",
        targetScopeIdHex: scopeId,
        targetComponentIdHex: idHex(0x9b),
      });

      // Target of undeclared definition (h1Id is core.heading, field expects core.paragraph) -> "invalidType"
      const cWrongType = session.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: pinnedCard,
          initialFields: [],
          references: [
            [
              "linked_para",
              { targetScopeIdHex: scopeId, targetComponentIdHex: h1Id },
            ],
          ],
        }),
      );
      const wrongTypeCardId = cWrongType.created.find((c) => c.kind === "component")!.idHex;
      assert.deepEqual(session.resolveReference(wrongTypeCardId, "linked_para"), {
        state: "invalidType",
        targetScopeIdHex: scopeId,
        targetComponentIdHex: h1Id,
      });

      // Foreign scope reference fails closed on create with structured InvalidComponentReference (23, 7)
      assert.throws(
        () =>
          session.transactHostCommand(
            true,
            encodeHostStep({
              kind: "createComponent",
              definition: pinnedCard,
              initialFields: [],
              references: [
                [
                  "linked_para",
                  { targetScopeIdHex: idHex(0x9a), targetComponentIdHex: p1Id },
                ],
              ],
            }),
          ),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "InvalidComponentReference" &&
          err.status === 23 &&
          err.subcode === 7,
      );

      // Tombstone p1Id and verify reference state transitions to "tombstoned"
      const tombCommit = session.transactHostCommand(
        true,
        encodeHostStep({ kind: "tombstoneComponent", componentIdHex: p1Id }),
      );
      assert.deepEqual(session.resolveReference(resolvedCardId, "linked_para"), {
        state: "tombstoned",
        targetScopeIdHex: scopeId,
        targetComponentIdHex: p1Id,
      });
      assert.deepEqual(session.rootChildren(), [h1Id]);

      // 4. ArcaWorkerRuntimeClient parity for resolveReference, effectiveRegistry, rootChildren
      await worker.initSync(wasmBytes);
      await worker.create("w-r2", {
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: idHex(0x54),
      });
      for (const ch of [
        p1.outboundChange,
        h1.outboundChange,
        appendRes.outboundChange,
        cUnset.outboundChange,
        cResolved.outboundChange,
        cMissing.outboundChange,
        cWrongType.outboundChange,
        tombCommit.outboundChange,
      ]) {
        await worker.applyChange("w-r2", ch);
      }
      assert.deepEqual(await worker.rootChildren("w-r2"), [h1Id]);
      assert.equal(await worker.resolveReference("w-r2", unsetCardId, "linked_para"), null);
      assert.deepEqual(await worker.resolveReference("w-r2", resolvedCardId, "linked_para"), {
        state: "tombstoned",
        targetScopeIdHex: scopeId,
        targetComponentIdHex: p1Id,
      });
      assert.equal((await worker.effectiveRegistry("w-r2")).length, 25);

      // 5. ArcaThinClient parity over FakeRelaySocket + client.bundle.mjs exports
      const fakeSock = new FakeRelaySocket();
      const thin = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        webSocketFactory: () => fakeSock,
      });
      const connectP = thin.connect("ws://fake-read-78");
      fakeSock.open();
      const openFrame = fakeSock.frame(0);
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.ServerOpen,
        sessionIdHex: idHex(0x55),
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: openFrame.requestId,
        checksum: null,
        payload: {
          kind: "serverOpen",
          maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
          presence: true,
          stateHashHex: session.stateHashHex(),
          registryKeysBytes: encodeCborValue(Cbor.array([])),
        },
      });
      await connectP;

      const rootChildrenP = thin.rootChildren();
      const rq1 = fakeSock.frame(1);
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.ReadResponse,
        sessionIdHex: idHex(0x55),
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: rq1.requestId,
        checksum: null,
        payload: {
          kind: "readResponse",
          stateHashHex: session.stateHashHex(),
          viewBytes: session.readBytes(
            encodeReadQuery({ kind: "children", target: { kind: "scopeRoot" } }),
          ),
        },
      });
      assert.deepEqual(await rootChildrenP, [h1Id]);

      const refP = thin.resolveReference(resolvedCardId, "linked_para");
      const rq2 = fakeSock.frame(2);
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.ReadResponse,
        sessionIdHex: idHex(0x55),
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: rq2.requestId,
        checksum: null,
        payload: {
          kind: "readResponse",
          stateHashHex: session.stateHashHex(),
          viewBytes: session.readBytes(
            encodeReadQuery({
              kind: "resolveReference",
              componentIdHex: resolvedCardId,
              field: "linked_para",
            }),
          ),
        },
      });
      assert.deepEqual(await refP, {
        state: "tombstoned",
        targetScopeIdHex: scopeId,
        targetComponentIdHex: p1Id,
      });

      const effRegP = thin.effectiveRegistry();
      const rq3 = fakeSock.frame(3);
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.ReadResponse,
        sessionIdHex: idHex(0x55),
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: rq3.requestId,
        checksum: null,
        payload: {
          kind: "readResponse",
          stateHashHex: session.stateHashHex(),
          viewBytes: validViewBytes,
        },
      });
      assert.equal((await effRegP).length, 25);
      thin.disconnect();

      const clientEsm = (await (new Function(
        "u",
        "return import(u);",
      ) as (u: string) => Promise<Record<string, unknown>>)(
        pathToFileURL(join(__dirname, "../dist/client.bundle.mjs")).href,
      ));
      assert.equal(typeof clientEsm.decodeReferenceResolutionView, "function");
      assert.equal(typeof clientEsm.decodeEffectiveRegistryView, "function");
    } finally {
      await worker.close();
      session.free();
    }
  });
});

describe("RM6c Deliverable 3: Web connector hardening WB1-WB5", () => {
  test("WB1 and WB3: ArcaDocumentSession eliminates redundant stateHashHex WASM calls and ArcaRelaySyncSession batches applyChanges and caches ackedChangeIdsHex", async () => {
    const docId = idHex(0x61);
    const scopeId = idHex(0x62);
    const docSession = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x63),
    });
    const peerSession = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x64),
    });

    const rootCommit = docSession.createRootText();
    const textIdHex = rootCommit.created[0]!.idHex;
    peerSession.applyChange(rootCommit.outboundChange);
    docSession.drainOutboundChanges();

    const fakeSock = new FakeRelaySocket();
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x65),
      document: docSession,
      typingDelivery: "letter",
      webSocketFactory: () => fakeSock,
    });

    try {
      const connectP = sync.connect("ws://fake-wb1-wb3");
      fakeSock.open();
      const helloFrame = fakeSock.frame(0);
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.ServerHello,
        sessionIdHex: sync.sessionIdHex,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: helloFrame.requestId,
        checksum: null,
        payload: {
          kind: "serverHello",
          maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
          presence: true,
          changeBodyVersion: CHANGE_BODY_VERSION,
          canonicalStateEpoch: CANONICAL_STATE_EPOCH,
          snapshotBlobVersion: SNAPSHOT_BLOB_VERSION,
          stateHashHex: docSession.stateHashHex(),
          officialRegistrySha256Hex: docSession.officialRegistrySha256Hex(),
          stateProfiles: docSession.stateProfiles(),
        },
      });
      await connectP;

      const underlyingRuntime = (docSession as unknown as { runtime: ArcaRuntime }).runtime;
      const origStateHashHex = underlyingRuntime.stateHashHex.bind(underlyingRuntime);
      let stateHashWasmCalls = 0;
      underlyingRuntime.stateHashHex = () => {
        stateHashWasmCalls += 1;
        return origStateHashHex();
      };

      const origApplyChange = docSession.applyChange.bind(docSession);
      let applyChangeCalls = 0;
      docSession.applyChange = (ch: Uint8Array) => {
        applyChangeCalls += 1;
        return origApplyChange(ch);
      };

      const origApplyChanges = docSession.applyChanges.bind(docSession);
      let applyChangesCalls = 0;
      docSession.applyChanges = (chs: readonly Uint8Array[] | Uint8Array) => {
        applyChangesCalls += 1;
        return origApplyChanges(chs);
      };

      // 1. Local commit + automatic outbound drain + sync publish makes 0 stateHashHex WASM calls
      const localCommit = docSession.insertText(textIdHex, 0, "LocalHello");
      assert.equal(localCommit.stateHashHex, null);
      assert.equal(docSession.getSnapshot().stateHashHex, null);
      assert.equal(sync.getSnapshot().localStateHashHex, null);
      assert.equal(
        stateHashWasmCalls,
        0,
        "local commit + drainOutboundChanges + sync publish must make 0 extra runtime.stateHashHex() calls",
      );
      peerSession.applyChange(localCommit.outboundChange);

      // Deliver Ack for outbound ChangeBatch
      const outboundFrame = fakeSock.frame(1);
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.Ack,
        sessionIdHex: sync.sessionIdHex,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: outboundFrame.requestId,
        checksum: null,
        payload: {
          kind: "ack",
          durableIdsHex: [localCommit.changeIdHex],
          existingIdsHex: [],
        },
      });
      const snapAfterAck = sync.getSnapshot();
      assert.deepEqual(snapAfterAck.ackedChangeIdsHex, [localCommit.changeIdHex]);
      assert.equal(Object.isFrozen(snapAfterAck.ackedChangeIdsHex), true);
      assert.equal(stateHashWasmCalls, 0);

      // 2. Unrelated publish() (presenceUpdate) reuses identical frozen ackedChangeIdsHex array reference
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.PresenceUpdate,
        sessionIdHex: idHex(0x66),
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: null,
        checksum: null,
        payload: {
          kind: "presenceUpdate",
          sequence: 1,
          body: new Uint8Array([0x01, 0x02]),
        },
      });
      const snapAfterPresence = sync.getSnapshot();
      assert.notEqual(snapAfterPresence, snapAfterAck);
      assert.equal(
        Object.is(snapAfterPresence.ackedChangeIdsHex, snapAfterAck.ackedChangeIdsHex),
        true,
        "ackedChangeIdsHex must keep === identity across unrelated publish() calls",
      );

      // 3. Multi-change ChangeBatch applies in 1 batched applyChanges call with 0 stateHashHex WASM calls
      const p1 = peerSession.insertText(textIdHex, 10, " One");
      const p2 = peerSession.insertText(textIdHex, 14, " Two");
      const p3 = peerSession.insertText(textIdHex, 18, " Three");
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.ChangeBatch,
        sessionIdHex: idHex(0x66),
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: null,
        checksum: null,
        payload: {
          kind: "changeBatch",
          changes: [p1.outboundChange, p2.outboundChange, p3.outboundChange],
        },
      });
      assert.equal(applyChangesCalls, 1, "multi-change ChangeBatch must call document.applyChanges once");
      assert.equal(applyChangeCalls, 0, "multi-change ChangeBatch must not loop document.applyChange");
      assert.equal(docSession.visibleText(textIdHex), "LocalHello One Two Three");
      assert.equal(stateHashWasmCalls, 0);

      // 4. Multi-change CatchUpBatch applies in 1 batched applyChanges call and computes stateHashHex once at the sync boundary
      const p4 = peerSession.insertText(textIdHex, 24, " Four");
      const p5 = peerSession.insertText(textIdHex, 29, " Five");
      const catchUpP = sync.catchUp("auto");
      const deltaVsFrame = fakeSock.frame(2);
      await fakeSock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.CatchUpBatch,
        sessionIdHex: sync.sessionIdHex,
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: deltaVsFrame.requestId,
        checksum: null,
        payload: {
          kind: "catchUpBatch",
          changes: [p4.outboundChange, p5.outboundChange],
          done: true,
          stateHashHex: peerSession.stateHashHex(),
        },
      });
      await catchUpP;
      assert.equal(applyChangesCalls, 2, "multi-change CatchUpBatch must call document.applyChanges once");
      assert.equal(applyChangeCalls, 0);
      assert.equal(docSession.visibleText(textIdHex), "LocalHello One Two Three Four Five");
      assert.equal(
        stateHashWasmCalls,
        1,
        "deferred mode computes stateHashHex once at the CatchUpBatch(done=true) sync boundary",
      );
      assert.equal(sync.getSnapshot().localStateHashHex, peerSession.stateHashHex());
      assert.equal(docSession.stateHashHex(), peerSession.stateHashHex());
      assert.equal(
        stateHashWasmCalls,
        1,
        "repeated stateHashHex() calls after sync boundary must hit session cache",
      );
    } finally {
      sync.dispose();
      docSession.free();
      peerSession.free();
    }
  });

  test("WB4: cbor_codec Uint8Array writer encodes nested canonical maps and large payloads and decodeCborRoot enforces 64 MiB, depth 64, and 1,048,576 value limits", () => {
    assert.equal(CBOR_MAX_INPUT_BYTES, 64 * 1024 * 1024);
    assert.equal(CBOR_MAX_NESTING_DEPTH, 64);
    assert.equal(CBOR_MAX_TOTAL_VALUES, 1_048_576);

    // Growable Uint8Array writer + single-pass nested map sorting
    const largePayload = new Uint8Array(2048);
    for (let i = 0; i < largePayload.byteLength; i += 1) {
      largePayload[i] = (i * 13 + 7) & 0xff;
    }
    const nestedMap = Cbor.map([
      [
        Cbor.text("zz_outer"),
        Cbor.map([
          [Cbor.uint(300), Cbor.bytes(largePayload)],
          [Cbor.uint(2), Cbor.bool(true)],
          [Cbor.uint(25), Cbor.null()],
        ]),
      ],
      [Cbor.text("a"), Cbor.int(-500)],
      [Cbor.text("mid"), Cbor.array([Cbor.text("hello"), Cbor.uint(0xffff_ffff_ffff_ffffn)])],
    ]);
    const encoded = encodeCborValue(nestedMap);
    assert.equal(encoded.buffer.byteLength, encoded.byteLength);
    const decoded = decodeCborRoot(encoded);
    assert.equal(decoded.kind, "map");
    assert.deepEqual(
      decoded.value.map(([k]) => (k.kind === "text" ? k.value : "")),
      ["a", "mid", "zz_outer"],
    );
    const inner = decoded.value[2]![1];
    assert.equal(inner.kind, "map");
    assert.deepEqual(
      inner.value.map(([k]) => (k.kind === "uint" ? k.value : -1n)),
      [2n, 25n, 300n],
    );
    const decodedPayload = inner.value[2]![1];
    assert.equal(decodedPayload.kind, "bytes");
    assert.deepEqual(decodedPayload.value, largePayload);

    // Duplicate map keys fail closed with InvalidCbor
    assert.throws(
      () =>
        encodeCborValue(
          Cbor.map([
            [Cbor.text("dup"), Cbor.uint(1)],
            [Cbor.text("dup"), Cbor.uint(2)],
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
    );

    // Depth 64 nested arrays (63 x 0x81 + 0x80) succeeds
    const depth64Ok = new Uint8Array(64);
    depth64Ok.fill(0x81, 0, 63);
    depth64Ok[63] = 0x80;
    const parsedDepth64 = decodeCborRoot(depth64Ok);
    assert.equal(parsedDepth64.kind, "array");

    // Depth 65 nested arrays (64 x 0x81 + 0x80) fails closed with LimitExceeded (status=15, subcode=2)
    const depth65Array = new Uint8Array(65);
    depth65Array.fill(0x81, 0, 64);
    depth65Array[64] = 0x80;
    assert.throws(
      () => decodeCborRoot(depth65Array),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "LimitExceeded" &&
        err.status === 15 &&
        err.subcode === 2 &&
        err.primaryValue === 65n &&
        err.secondaryValue === 64n,
    );

    // 64 nested arrays wrapping null (depth 65) also fails closed with LimitExceeded
    const depth65Leaf = new Uint8Array(65);
    depth65Leaf.fill(0x81, 0, 64);
    depth65Leaf[64] = 0xf6;
    assert.throws(
      () => decodeCborRoot(depth65Leaf),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "LimitExceeded" &&
        err.status === 15 &&
        err.subcode === 2,
    );

    // Input bytes > 64 MiB fails closed with LimitExceeded (status=15, subcode=1)
    const oversizedInput = new Uint8Array(CBOR_MAX_INPUT_BYTES + 1);
    assert.throws(
      () => decodeCborRoot(oversizedInput),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "LimitExceeded" &&
        err.status === 15 &&
        err.subcode === 1,
    );

    // Oversized byte-string header (80 MiB > 64 MiB) fails closed before allocation (subcode=6)
    const oversizedBstrHeader = new Uint8Array([0x5a, 0x05, 0x00, 0x00, 0x00]);
    assert.throws(
      () => decodeCborRoot(oversizedBstrHeader),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "LimitExceeded" &&
        err.status === 15 &&
        err.subcode === 6,
    );

    // Oversized array value count header (2,097,152 > 1,048,576) fails closed before allocation (subcode=3)
    const oversizedArrayHeader = new Uint8Array([0x9a, 0x00, 0x20, 0x00, 0x00]);
    assert.throws(
      () => decodeCborRoot(oversizedArrayHeader),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "LimitExceeded" &&
        err.status === 15 &&
        err.subcode === 3,
    );
  });

  test("WB5: Node worker unexpected exit and terminate reject pending requests with WorkerTerminated, and ArcaBrowserWorkerClient + attachBrowserWorkerHost execute v1.1 protocol with zero node imports", async () => {
    const wasmBytes = readFileSync(
      join(__dirname, "../dist/collab_wasm_bg.wasm"),
    );

    // 1. Unexpected Node Worker process.exit(17) rejects pending request via .on("exit", ...)
    const crashingWorker = new ArcaWorkerRuntimeClient({
      webModuleUrl: "data:text/javascript,process.exit(17);",
    });
    await assert.rejects(
      () => crashingWorker.initSync(wasmBytes),
      (err: unknown) =>
        isArcaError(err) &&
        err.code === "WorkerTerminated" &&
        err.message.includes("17"),
    );

    // 2. Calling worker.terminate() while a request is in flight rejects immediately with WorkerTerminated
    const hangingWorker = new ArcaWorkerRuntimeClient({
      webModuleUrl: "data:text/javascript,await new Promise(() => {});",
    });
    const hangingInit = hangingWorker.initSync(wasmBytes);
    await Promise.all([
      assert.rejects(
        hangingInit,
        (err: unknown) => isArcaError(err) && err.code === "WorkerTerminated",
      ),
      hangingWorker.terminate(),
    ]);

    // 3. Browser bundle purity + ArcaBrowserWorkerClient & attachBrowserWorkerHost over MessageChannel
    const browserBundlePath = join(__dirname, "../dist/browser.bundle.mjs");
    const browserBundleText = readFileSync(browserBundlePath, "utf8");
    assert.doesNotMatch(browserBundleText, /['"]node:[^'"]+['"]|\brequire\s*\(/);

    const browserBundleExports = (await (new Function(
      "u",
      "return import(u);",
    ) as (u: string) => Promise<Record<string, unknown>>)(
      pathToFileURL(browserBundlePath).href,
    ));
    assert.equal(typeof browserBundleExports.ArcaBrowserWorkerClient, "function");
    assert.equal(typeof browserBundleExports.attachBrowserWorkerHost, "function");
    assert.equal(browserBundleExports.CBOR_MAX_INPUT_BYTES, 64 * 1024 * 1024);
    assert.equal(browserBundleExports.CBOR_MAX_NESTING_DEPTH, 64);
    assert.equal(browserBundleExports.CBOR_MAX_TOTAL_VALUES, 1_048_576);

    const bundledBindings =
      browserBundleExports.bundledWebWasmBindings as WasmWebModuleBindings;
    const { port1, port2 } = new MessageChannel();
    port1.start();
    port2.start();

    const detachHost = attachBrowserWorkerHost(
      {
        postMessage: (msg, transfer) =>
          transfer && transfer.length > 0
            ? port2.postMessage(msg, transfer)
            : port2.postMessage(msg),
        addEventListener: (type, listener) =>
          port2.addEventListener(type, listener as (ev: unknown) => void),
        removeEventListener: (type, listener) =>
          port2.removeEventListener(type, listener as (ev: unknown) => void),
      },
      bundledBindings,
    );

    const browserClient = new ArcaBrowserWorkerClient({
      postMessage: (msg, transfer) =>
        transfer && transfer.length > 0
          ? port1.postMessage(msg, transfer)
          : port1.postMessage(msg),
      addEventListener: (type, listener) =>
        port1.addEventListener(type, listener as (ev: unknown) => void),
      removeEventListener: (type, listener) =>
        port1.removeEventListener(type, listener as (ev: unknown) => void),
      terminate: () => {
        port1.close();
        port2.close();
      },
    });

    const docId = idHex(0x71);
    const scopeId = idHex(0x72);
    const actorA = idHex(0x73);
    const actorB = idHex(0x74);

    try {
      await browserClient.initSync(wasmBytes);
      assert.deepEqual(await browserClient.abiVersion(), { major: 1, minor: 2 });
      assert.deepEqual(await browserClient.checkAbiVersion(1, 1), { major: 1, minor: 2 });
      const caps = await browserClient.abiCapabilities();
      assert.equal(caps.capabilityFlags, 0x000000e5);

      await browserClient.create("bw-a", {
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: actorA,
      });
      await browserClient.create("bw-b", {
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: actorB,
      });

      assert.equal(await browserClient.documentIdHex("bw-a"), docId);
      assert.equal(await browserClient.scopeIdHex("bw-a"), scopeId);
      assert.equal(await browserClient.actorIdHex("bw-a"), actorA);

      const cursor0 = await browserClient.projectionCursor("bw-a");
      assert.equal(cursor0.revision, 0n);

      const regKeys = decodeRegistryKeys(
        await browserClient.registryKeysBytes("bw-a"),
      );
      const projCommit = await browserClient.transactProjectedHostCommand(
        "bw-a",
        cursor0.instanceIdHex,
        0n,
        true,
        encodeHostStep(createParagraphStep(regKeys)),
      );
      assert.equal(projCommit.patchBatch.baseRevision, 0n);
      assert.equal(projCommit.patchBatch.revision, 1n);

      const validation = await browserClient.validatePatchBatch(
        cursor0.instanceIdHex,
        0n,
        projCommit.patchBatchBytes,
      );
      assert.equal(validation.disposition, "apply");
      assert.equal(validation.nextCursor.revision, 1n);

      const paraId = projCommit.commit.created.find((c) => c.kind === "component")!.idHex;
      const { before: bwBefore, after: bwAfter } = blockNeighbors([], 0);
      const attachCommit = await browserClient.transactHostCommand(
        "bw-a",
        true,
        encodeHostStep(attachToScopeRootStep(paraId, bwBefore, bwAfter)),
      );

      const projApply = await browserClient.applyChangesProjected("bw-b", [
        projCommit.commit.outboundChange,
        attachCommit.outboundChange,
      ]);
      assert.equal(projApply.apply.acceptedChanges, 2);
      assert.equal(projApply.patchBatch.revision, 1n);
      assert.deepEqual(await browserClient.rootChildren("bw-b"), [paraId]);
      assert.equal((await browserClient.effectiveRegistry("bw-b")).length, 24);
    } finally {
      await browserClient.close();
      detachHost();
    }

    // 4. Browser worker terminate() rejects in-flight requests immediately with WorkerTerminated
    let terminatedCalled = false;
    const stallingClient = new ArcaBrowserWorkerClient({
      postMessage() {
        // Intentionally never replies
      },
      addEventListener() {},
      removeEventListener() {},
      terminate() {
        terminatedCalled = true;
      },
    });
    const inFlight = stallingClient.abiVersion();
    stallingClient.terminate();
    assert.equal(terminatedCalled, true);
    await assert.rejects(
      () => inFlight,
      (err: unknown) => isArcaError(err) && err.code === "WorkerTerminated",
    );
  });

  test("RM6d: block-kernel-v4-goldens.json verifies all 54 items across Node ArcaRuntime, Browser ESM bundle, Web Worker client, and wire frames", async () => {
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

    function hexBytes(hex: string): Uint8Array {
      return Uint8Array.from(Buffer.from(hex, "hex"));
    }
    function bytesHex(bytes: Uint8Array): string {
      return Buffer.from(bytes).toString("hex");
    }
    function scalarToUtf16Offsets(text: string): number[] {
      const out = [0];
      let utf16 = 0;
      for (const ch of text) {
        utf16 += ch.length;
        out.push(utf16);
      }
      return out;
    }
    function cborToGoldenJson(val: CborValue): unknown {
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
    }
    function parseCarriedRegistryEntries(registryHex: string): Array<{ hashHex: string; manifestHex: string }> {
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
    }

    const actorRestore = idHex(0x79);
    const changeDoc = idHex(0x01);
    const changeScope = idHex(0x02);
    const changeActor = idHex(0x09);

    function verifySynchronousRuntimeFactory(
      label: string,
      RuntimeCtor: {
        create(ids: {
          readonly documentIdHex: string;
          readonly scopeIdHex: string;
          readonly actorIdHex: string;
        }): ArcaRuntime;
        fromSnapshot(snapshot: Uint8Array, actorIdHex: string): ArcaRuntime;
      },
    ): void {
      for (const c of goldens.cases) {
        const blobBytes = hexBytes(c.snapshot_blob_hex);
        const carried = parseCarriedRegistryEntries(c.registry_hex);
        const rt = RuntimeCtor.fromSnapshot(blobBytes, actorRestore);
        try {
          assert.equal(rt.stateHashHex(), c.kernel_state_hash, `${label}:${c.id} stateHash`);
          assert.equal(
            rt.officialRegistrySha256Hex(),
            c.registry_hash,
            `${label}:${c.id} officialRegistry`,
          );
          const snap = rt.snapshot();
          assert.equal(bytesHex(snap.snapshotBlobBytes), c.snapshot_blob_hex, `${label}:${c.id} blob`);
          assert.equal(snap.snapshotBlobHashHex, c.snapshot_blob_hash, `${label}:${c.id} blobHash`);
          assert.equal(
            bytesHex(snap.canonicalStateBytes),
            c.canonical_state_hex,
            `${label}:${c.id} canonicalState`,
          );
          assert.equal(snap.kernelStateHashHex, c.kernel_state_hash, `${label}:${c.id} kernelHash`);

          const eff = rt.effectiveRegistry();
          assert.equal(eff.length, 24 + carried.length, `${label}:${c.id} effectiveRegistry`);
          for (const entry of carried) {
            const found = eff.find((e) => e.definitionHashHex === entry.hashHex);
            assert.ok(found, `${label}:${c.id} carried ${entry.hashHex}`);
            assert.equal(bytesHex(found.manifestBytes), entry.manifestHex);
          }

          assert.ok(Array.isArray(rt.rootChildren()), `${label}:${c.id} rootChildren`);

          for (const proj of c.text_projections) {
            const tv = rt.readText(proj.text_id);
            assert.equal(tv.visible, proj.visible_text, `${label}:${c.id} visibleText`);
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
            assert.deepEqual(actualMarks, expectedMarks, `${label}:${c.id} marks`);

            const actualInlines = tv.inlines.map((inl) => ({
              utf16: offsets[inl.index]!,
              kind: inl.kind,
            }));
            const expectedInlines = proj.inline_atoms
              .filter((a) => a.visible_utf16_index !== null)
              .map((a) => ({ utf16: a.visible_utf16_index!, kind: a.kind }))
              .sort((a, b) => a.utf16 - b.utf16);
            assert.deepEqual(actualInlines, expectedInlines, `${label}:${c.id} inlines`);
          }
        } finally {
          rt.free();
        }
      }

      for (const rej of goldens.rejections) {
        assert.throws(
          () => RuntimeCtor.fromSnapshot(hexBytes(rej.snapshot_blob_hex), actorRestore),
          (err: unknown) => {
            assertExactRejectionError(err, rej.error, `${label}:rejection:${rej.id}`);
            return true;
          },
          `${label}:rejection:${rej.id}`,
        );
      }

      for (const ch of goldens.changes) {
        const changeBytes = hexBytes(ch.canonical_cbor_hex);
        assert.equal(
          computeChangeIdHex(changeBytes),
          ch.change_id,
          `${label}:change:${ch.id} change_id`,
        );
        const rt = RuntimeCtor.create({
          documentIdHex: changeDoc,
          scopeIdHex: changeScope,
          actorIdHex: changeActor,
        });
        try {
          const outcome = rt.applyChanges([changeBytes]);
          assert.equal(
            outcome.acceptedChanges + outcome.pendingChanges >= 1,
            true,
            `${label}:change:${ch.id}`,
          );
        } finally {
          rt.free();
        }
      }
    }

    function assertExactRejectionError(
      err: unknown,
      expectedError: string,
      label: string,
    ): void {
      assert.equal(isArcaError(err), true, `${label} must be ArcaError`);
      if (!isArcaError(err)) {
        return;
      }
      assert.equal(err.code, expectedError, `${label} error code`);
      switch (expectedError) {
        case "InvalidComponentPlacement":
          assert.equal(err.status, 24, `${label} status`);
          assert.equal(err.subcode, 8, `${label} subcode`);
          break;
        case "OwnershipConflict":
          assert.equal(err.status, 23, `${label} status`);
          assert.equal(err.subcode, 6, `${label} subcode`);
          break;
        case "UnsupportedComponentVersion":
          assert.equal(err.status, 23, `${label} status`);
          assert.equal(err.subcode, 2, `${label} subcode`);
          break;
        case "UnsupportedStateProfile":
          assert.equal(err.status, 23, `${label} status`);
          assert.equal(err.subcode, 3, `${label} subcode`);
          break;
        case "InvalidComponentDefinition":
          assert.equal(err.status, 23, `${label} status`);
          assert.equal(err.subcode, 4, `${label} subcode`);
          break;
        case "InvalidSnapshot":
          assert.equal(err.status, 18, `${label} status`);
          assert.equal(
            typeof err.subcode === "number" && err.subcode >= 1 && err.subcode <= 13,
            true,
            `${label} subcode`,
          );
          break;
        case "Structural":
          assert.equal(err.status, 20, `${label} status`);
          assert.equal(err.subcode, 0, `${label} subcode`);
          break;
        case "InvalidRange":
          assert.equal(err.status, 8, `${label} status`);
          assert.equal(err.subcode, 0, `${label} subcode`);
          break;
        default:
          assert.fail(`${label} unexpected expectedError ${expectedError}`);
      }
    }

    // 1. Node ArcaRuntime
    verifySynchronousRuntimeFactory("node", ArcaRuntime);

    // 2. Browser ESM bundle runtime host
    const wasmBytes = readFileSync(
      join(__dirname, "../dist/collab_wasm_bg.wasm"),
    );
    const browserBundlePath = join(__dirname, "../dist/browser.bundle.mjs");
    const browserExports = (await (new Function("u", "return import(u);") as (
      u: string,
    ) => Promise<{
      ArcaWebRuntimeHost: typeof ArcaWebRuntimeHost;
      bundledWebWasmBindings: WasmWebModuleBindings;
    }>)(pathToFileURL(browserBundlePath).href));
    const webHost = new browserExports.ArcaWebRuntimeHost(
      browserExports.bundledWebWasmBindings,
    );
    webHost.initSync(wasmBytes);
    verifySynchronousRuntimeFactory("browser-bundle", webHost);

    // 3. Web Worker client (ArcaWorkerRuntimeClient)
    const worker = new ArcaWorkerRuntimeClient();
    try {
      await worker.initSync(wasmBytes);
      for (const c of goldens.cases) {
        const handleId = `case-${c.id}`;
        const blobBytes = hexBytes(c.snapshot_blob_hex);
        const carried = parseCarriedRegistryEntries(c.registry_hex);
        await worker.fromSnapshot(handleId, blobBytes, actorRestore);
        try {
          assert.equal(await worker.stateHashHex(handleId), c.kernel_state_hash);
          const snap = await worker.snapshot(handleId);
          assert.equal(bytesHex(snap.snapshotBlobBytes), c.snapshot_blob_hex);
          assert.equal(snap.snapshotBlobHashHex, c.snapshot_blob_hash);
          assert.equal(bytesHex(snap.canonicalStateBytes), c.canonical_state_hex);
          assert.equal(snap.kernelStateHashHex, c.kernel_state_hash);

          const eff = await worker.effectiveRegistry(handleId);
          assert.equal(eff.length, 24 + carried.length);
          for (const entry of carried) {
            const found = eff.find((e) => e.definitionHashHex === entry.hashHex);
            assert.ok(found, `worker:${c.id} carried ${entry.hashHex}`);
            assert.equal(bytesHex(found.manifestBytes), entry.manifestHex);
          }
          assert.ok(Array.isArray(await worker.rootChildren(handleId)));
          for (const proj of c.text_projections) {
            const tv = decodeTextView(
              await worker.readBytes(
                handleId,
                encodeReadQuery({ kind: "text", textIdHex: proj.text_id }),
              ),
            );
            assert.equal(tv.visible, proj.visible_text);
            assert.equal(await worker.visibleText(handleId, proj.text_id), proj.visible_text);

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
            assert.deepEqual(actualMarks, expectedMarks, `worker:${c.id} marks`);

            const actualInlines = tv.inlines.map((inl) => ({
              utf16: offsets[inl.index]!,
              kind: inl.kind,
            }));
            const expectedInlines = proj.inline_atoms
              .filter((a) => a.visible_utf16_index !== null)
              .map((a) => ({ utf16: a.visible_utf16_index!, kind: a.kind }))
              .sort((a, b) => a.utf16 - b.utf16);
            assert.deepEqual(actualInlines, expectedInlines, `worker:${c.id} inlines`);
          }
        } finally {
          await worker.freeRuntime(handleId, { evictHandle: true });
        }
      }
      for (const rej of goldens.rejections) {
        await assert.rejects(
          () => worker.fromSnapshot(`rej-${rej.id}`, hexBytes(rej.snapshot_blob_hex), actorRestore),
          (err: unknown) => {
            assertExactRejectionError(err, rej.error, `worker:rejection:${rej.id}`);
            return true;
          },
        );
      }
      for (const ch of goldens.changes) {
        const changeBytes = hexBytes(ch.canonical_cbor_hex);
        assert.equal(
          computeChangeIdHex(changeBytes),
          ch.change_id,
          `worker:change:${ch.id} change_id`,
        );
        const handleId = `chg-${ch.id}`;
        await worker.create(handleId, {
          documentIdHex: changeDoc,
          scopeIdHex: changeScope,
          actorIdHex: changeActor,
        });
        try {
          const outcome = await worker.applyChanges(handleId, [changeBytes]);
          assert.equal(outcome.acceptedChanges + outcome.pendingChanges >= 1, true);
        } finally {
          await worker.freeRuntime(handleId, { evictHandle: true });
        }
      }
    } finally {
      await worker.close();
    }

    // 4. All 9 v4 sync frames decode & re-encode byte-for-byte
    for (const frame of goldens.frames) {
      const raw = hexBytes(frame.canonical_cbor_hex);
      const decoded = decodeWireFrame(raw);
      const reencoded = encodeWireFrame(decoded);
      assert.equal(bytesHex(reencoded), frame.canonical_cbor_hex, `frame:${frame.id}`);
    }
  });

  test("RM6 B2: decodeEffectiveRegistryView rejects non-manifest values and forged definition hashes", () => {
    const rt = ArcaRuntime.create({
      documentIdHex: idHex(0x81),
      scopeIdHex: idHex(0x82),
      actorIdHex: idHex(0x83),
    });
    try {
      const eff = rt.effectiveRegistry();
      const paraEntry = eff.find((e) => e.typeId === "core.paragraph");
      assert.ok(paraEntry, "core.paragraph entry must exist");

      const forgedHash = new Uint8Array(32).fill(0xaa);
      const nonManifestBytes = encodeCborValue(
        Cbor.array([Cbor.array([Cbor.bytes(forgedHash), Cbor.uint(0)])]),
      );
      assert.throws(
        () => decodeEffectiveRegistryView(nonManifestBytes),
        (err: unknown) => isArcaError(err) && err.code === "Structural",
      );

      const forgedHashManifestBytes = encodeCborValue(
        Cbor.array([Cbor.array([Cbor.bytes(forgedHash), paraEntry.definition])]),
      );
      assert.throws(
        () => decodeEffectiveRegistryView(forgedHashManifestBytes),
        (err: unknown) => isArcaError(err) && err.code === "Structural",
      );
    } finally {
      rt.free();
    }
  });

  test("RM6 B3: ArcaDocumentSession synchronizes textCache, stateHashHex, getSnapshot, openTxCount, and subscribers across abortTransaction, failed/drained commitTransaction, and acceptedChanges===0 forks", () => {
    const docId = idHex(0x84);
    const scopeId = idHex(0x85);

    // (a) abortTransaction drains queued_remote_changes: textCache, stateHashHex, getSnapshot, and subscriber update
    {
      const rtA = ArcaRuntime.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: idHex(0x86),
      });
      const session = new ArcaDocumentSession(rtA);
      const peer = ArcaRuntime.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: idHex(0x87),
      });
      try {
        const rootCommit = session.createRootText();
        const textId = rootCommit.created[0]!.idHex;
        const hiCommit = session.insertText(textId, 0, "hi");
        peer.applyChanges([rootCommit.outboundChange, hiCommit.outboundChange]);

        assert.equal(session.visibleText(textId), "hi");
        const peerBang = peer.insertText(textId, 2, "!");

        const tx = session.beginTransaction();
        session.applyChange(peerBang.outboundChange);
        assert.equal(session.visibleText(textId), "hi");

        let stateNotified = 0;
        const unsub = session.subscribe(() => {
          stateNotified += 1;
        });
        session.abortTransaction(tx);
        unsub();

        assert.equal(session.visibleText(textId), "hi!");
        const snapBefore = session.getSnapshot();
        assert.equal(snapBefore.stateHashHex, null);
        assert.equal(session.stateHashHex(), rtA.stateHashHex());
        assert.equal(Object.is(session.getSnapshot(), snapBefore), true);
        assert.equal(session.getSnapshot().stateHashHex, null);
        assert.equal(stateNotified, 1);
      } finally {
        session.free();
        peer.free();
      }
    }

    // (b) empty commitTransaction keeps handle live; stale commitTransaction drains queued_remote_changes;
    // successful commitTransaction after queued remote change refreshes textCache accurately
    {
      const rtB = ArcaRuntime.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: idHex(0x88),
      });
      const session = new ArcaDocumentSession(rtB);
      const peer = ArcaRuntime.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: idHex(0x89),
      });
      try {
        const rootCommit = session.createRootText();
        const textId = rootCommit.created[0]!.idHex;
        const hiCommit = session.insertText(textId, 0, "hi");
        peer.applyChanges([rootCommit.outboundChange, hiCommit.outboundChange]);
        assert.equal(session.visibleText(textId), "hi");

        // Empty commitTransaction throws EmptyOperations and leaves tx1 open;
        // queued remote change must drain when tx1 is subsequently aborted, keeping stateHashHex synced.
        const tx1 = session.beginTransaction();
        assert.throws(
          () => session.commitTransaction(tx1),
          (err: unknown) => isArcaError(err),
        );
        const peerBang = peer.insertText(textId, 2, "!");
        session.applyChange(peerBang.outboundChange);
        session.abortTransaction(tx1);
        assert.equal(session.visibleText(textId), "hi!");
        assert.equal(session.stateHashHex(), rtB.stateHashHex());
        assert.equal(session.getSnapshot().stateHashHex, null);

        // Stale commitTransaction failure when local insertText ran while txStale was open
        const txStale = session.beginTransaction();
        session.executeCommand(txStale, {
          kind: "insertText",
          textIdHex: textId,
          scalarIndex: 0,
          text: "X",
        });
        const peerTail = peer.insertText(textId, 3, "~");
        session.applyChange(peerTail.outboundChange);
        assert.equal(session.visibleText(textId), "hi!");
        // Local insertText drains queued peerTail and advances actor_sequence; txStale then throws StaleTransaction
        const localAdvance = session.insertText(textId, 3, "?");
        peer.applyChange(localAdvance.outboundChange);
        assert.throws(
          () => session.commitTransaction(txStale),
          (err: unknown) => isArcaError(err) && err.code === "StaleTransaction",
        );
        assert.equal(session.visibleText(textId), rtB.visibleText(textId));
        assert.equal(session.stateHashHex(), rtB.stateHashHex());
        assert.equal(session.getSnapshot().stateHashHex, null);

        // Failed commitTransaction that itself drains queued_remote_changes:
        // a concurrent change from the same actor_id at the same sequence is queued while txDrainFail is live,
        // then drained inside commitTransaction(txDrainFail), causing txDrainFail to fail and poison while
        // keeping the drained remote change applied and notifying subscribers.
        const sameActorPeer = ArcaRuntime.fromSnapshot(
          rtB.snapshot().snapshotBlobBytes,
          idHex(0x88),
        );
        const sameActorRemote = sameActorPeer.insertText(
          textId,
          sameActorPeer.visibleText(textId).length,
          "^",
        );
        sameActorPeer.free();

        const txDrainFail = session.beginTransaction();
        session.executeCommand(txDrainFail, {
          kind: "insertText",
          textIdHex: textId,
          scalarIndex: 0,
          text: "Z",
        });
        const cachedBeforeDrain = session.visibleText(textId);
        session.applyChange(sameActorRemote.outboundChange);
        assert.equal(session.visibleText(textId), cachedBeforeDrain);

        let drainFailNotified = 0;
        const unsubDrainFail = session.subscribe(() => {
          drainFailNotified += 1;
        });
        assert.throws(
          () => session.commitTransaction(txDrainFail),
          (err: unknown) => isArcaError(err),
        );
        unsubDrainFail();

        assert.equal(session.visibleText(textId), rtB.visibleText(textId));
        assert.equal(session.stateHashHex(), rtB.stateHashHex());
        assert.equal(session.getSnapshot().stateHashHex, null);
        assert.equal(drainFailNotified, 1);

        peer.applyChange(sameActorRemote.outboundChange);

        // Successful commitTransaction when a remote change arrived while tx was open
        const txOk = session.beginTransaction();
        session.executeCommand(txOk, {
          kind: "insertText",
          textIdHex: textId,
          scalarIndex: 0,
          text: ">",
        });
        const peerEnd = peer.insertText(textId, peer.visibleText(textId).length, "<");
        session.applyChange(peerEnd.outboundChange);
        session.commitTransaction(txOk);
        assert.equal(session.visibleText(textId), rtB.visibleText(textId));
        assert.equal(session.stateHashHex(), rtB.stateHashHex());
        assert.equal(session.getSnapshot().stateHashHex, null);
      } finally {
        session.free();
        peer.free();
      }
    }

    // (c) Actor-fork loser (acceptedChanges === 0, stateHashHex changed) and winner eviction
    // (acceptedChanges === 0, non-empty patches) via applyChanges update snapshot, textCache, and subscribers
    {
      const seedRt = ArcaRuntime.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: idHex(0x8a),
      });
      const rootCommit = seedRt.createRootText();
      const textId = rootCommit.created[0]!.idHex;
      const baseCommit = seedRt.insertText(textId, 0, "base");
      const baseSnap = seedRt.snapshot().snapshotBlobBytes;
      seedRt.free();

      const forkActor = idHex(0x8b);
      const fork1 = ArcaRuntime.fromSnapshot(baseSnap, forkActor);
      const fork2 = ArcaRuntime.fromSnapshot(baseSnap, forkActor);
      const ch1 = fork1.insertText(textId, 4, "-ONE").outboundChange;
      const ch2 = fork2.insertText(textId, 4, "-TWO").outboundChange;
      fork1.free();
      fork2.free();

      // Determine canonical winner vs quarantined loser via probe runtime
      const probe = ArcaRuntime.fromSnapshot(baseSnap, idHex(0x8c));
      probe.applyChanges([ch1, ch2]);
      const winnerText = probe.visibleText(textId);
      probe.free();
      const [winnerChange, loserChange] =
        winnerText === "base-ONE" ? [ch1, ch2] : [ch2, ch1];

      // Subcase c1: winner first, then loser (acceptedChanges === 0, patches empty, runtime revision bumped & hash invalidated)
      const rtC1 = ArcaRuntime.fromSnapshot(baseSnap, idHex(0x8d));
      const sessionC1 = new ArcaDocumentSession(rtC1);
      try {
        sessionC1.applyChanges([winnerChange]);
        assert.equal(sessionC1.visibleText(textId), winnerText);
        const preLoserHash = sessionC1.stateHashHex();
        let c1StateNotified = 0;
        const unsubC1 = sessionC1.subscribe(() => {
          c1StateNotified += 1;
        });
        const loserRes = sessionC1.applyChanges([loserChange]);
        unsubC1();
        assert.equal(loserRes.acceptedChanges, 0);
        assert.equal(loserRes.stateHashHex, null);
        assert.equal(sessionC1.getSnapshot().stateHashHex, null);
        assert.notEqual(sessionC1.stateHashHex(), preLoserHash);
        assert.equal(sessionC1.stateHashHex(), rtC1.stateHashHex());
        assert.equal(sessionC1.getSnapshot().stateHashHex, null);
        assert.equal(c1StateNotified, 1);
      } finally {
        sessionC1.free();
      }

      // Subcase c2: accepted higher-ChangeId fork branch evicted when pending lower-ChangeId
      // fork winner resolves, PLUS direct verification of acceptedChanges === 0 with non-empty patches!
      const depPeer = ArcaRuntime.fromSnapshot(baseSnap, idHex(0x8f));
      const missingDep = depPeer.createRootText().outboundChange;
      depPeer.free();

      let highAcceptedChange: Uint8Array | null = null;
      let lowPendingWinnerChange: Uint8Array | null = null;
      let highAcceptedText = "";
      let lowWinnerText = "";
      for (let attempt = 0; attempt < 64; attempt += 1) {
        const candidateHighRt = ArcaRuntime.fromSnapshot(baseSnap, forkActor);
        const hiSuffix = `-HI${attempt}`;
        const candidateHigh = candidateHighRt.insertText(textId, 4, hiSuffix).outboundChange;
        candidateHighRt.free();

        const candidateLowRt = ArcaRuntime.fromSnapshot(baseSnap, forkActor);
        candidateLowRt.applyChange(missingDep);
        const loSuffix = `-LO${attempt}`;
        const candidateLow = candidateLowRt.insertText(textId, 4, loSuffix).outboundChange;
        candidateLowRt.free();

        if (computeChangeIdHex(candidateLow) < computeChangeIdHex(candidateHigh)) {
          highAcceptedChange = candidateHigh;
          lowPendingWinnerChange = candidateLow;
          highAcceptedText = `base${hiSuffix}`;
          lowWinnerText = `base${loSuffix}`;
          break;
        }
      }
      assert.ok(highAcceptedChange && lowPendingWinnerChange, "found pending lower-ChangeId fork pair");

      const rtC2 = ArcaRuntime.fromSnapshot(baseSnap, idHex(0x8e));
      const sessionC2 = new ArcaDocumentSession(rtC2);
      try {
        sessionC2.applyChanges([highAcceptedChange]);
        assert.equal(sessionC2.visibleText(textId), highAcceptedText);

        // Buffer pending lower-ChangeId fork winner first, then deliver its dependency to evict highAcceptedChange
        const pendingRes = sessionC2.applyChanges([lowPendingWinnerChange]);
        assert.equal(pendingRes.acceptedChanges, 0);
        assert.equal(pendingRes.pendingChanges, 1);

        let c2StateNotified = 0;
        let c2PatchEvents = 0;
        const unsubState = sessionC2.subscribe(() => {
          c2StateNotified += 1;
        });
        const unsubPatch = sessionC2.subscribePatches(() => {
          c2PatchEvents += 1;
        });
        const settleRes = sessionC2.applyChanges([missingDep]);
        unsubState();
        unsubPatch();

        assert.equal(settleRes.patches.length > 0, true);
        assert.equal(sessionC2.visibleText(textId), lowWinnerText);
        assert.equal(sessionC2.visibleText(textId), rtC2.visibleText(textId));
        assert.equal(sessionC2.getSnapshot().stateHashHex, null);
        assert.equal(sessionC2.stateHashHex(), rtC2.stateHashHex());
        assert.equal(sessionC2.getSnapshot().stateHashHex, null);
        assert.equal(c2StateNotified, 1);
        assert.equal(c2PatchEvents, 1);
      } finally {
        sessionC2.free();
      }

      // Subcase c3: direct acceptedChanges === 0 with non-empty eviction patches via applyChanges
      const rtC3 = ArcaRuntime.fromSnapshot(baseSnap, idHex(0x90));
      const sessionC3 = new ArcaDocumentSession(rtC3);
      try {
        sessionC3.applyChanges([highAcceptedChange]);
        assert.equal(sessionC3.visibleText(textId), highAcceptedText);
        const origApplyChangesDeferred = rtC3.applyChangesDeferredHash.bind(rtC3);
        rtC3.applyChangesDeferredHash = (arg: readonly Uint8Array[] | Uint8Array) => {
          const inner = origApplyChangesDeferred(arg);
          return Object.freeze({
            ...inner,
            acceptedChanges: 0,
          });
        };
        let c3StateNotified = 0;
        let c3PatchEvents = 0;
        const unsub3State = sessionC3.subscribe(() => {
          c3StateNotified += 1;
        });
        const unsub3Patch = sessionC3.subscribePatches(() => {
          c3PatchEvents += 1;
        });
        sessionC3.applyChanges([lowPendingWinnerChange]);
        c3StateNotified = 0;
        c3PatchEvents = 0;
        const zeroAcceptedWithPatches = sessionC3.applyChanges([missingDep]);
        unsub3State();
        unsub3Patch();

        assert.equal(zeroAcceptedWithPatches.acceptedChanges, 0);
        assert.equal(zeroAcceptedWithPatches.patches.length > 0, true);
        assert.equal(sessionC3.visibleText(textId), lowWinnerText);
        assert.equal(sessionC3.getSnapshot().stateHashHex, null);
        assert.equal(sessionC3.stateHashHex(), rtC3.stateHashHex());
        assert.equal(sessionC3.getSnapshot().stateHashHex, null);
        assert.equal(c3StateNotified, 1);
        assert.equal(c3PatchEvents, 1);
      } finally {
        sessionC3.free();
      }
    }
  });

  test("RM6 M3: independent Worker instances restoring equal-length and identical snapshots mint distinct ProjectionInstance IDs", async () => {
    const wasmBytes = readFileSync(
      join(__dirname, "../dist/collab_wasm_bg.wasm"),
    );
    const sharedDoc = idHex(0xd1);
    const sharedScope = idHex(0xd2);
    const authorActor = idHex(0xd3);
    const restoreActor = idHex(0xd4);

    const srcA = ArcaRuntime.create({
      documentIdHex: sharedDoc,
      scopeIdHex: sharedScope,
      actorIdHex: authorActor,
    });
    const srcB = ArcaRuntime.create({
      documentIdHex: sharedDoc,
      scopeIdHex: sharedScope,
      actorIdHex: authorActor,
    });
    let snapA: Uint8Array;
    let snapB: Uint8Array;
    try {
      const tA = srcA.createRootText().created[0]!.idHex;
      srcA.insertText(tA, 0, "A");
      snapA = srcA.snapshot().snapshotBlobBytes;

      const tB = srcB.createRootText().created[0]!.idHex;
      srcB.insertText(tB, 0, "B");
      snapB = srcB.snapshot().snapshotBlobBytes;
    } finally {
      srcA.free();
      srcB.free();
    }
    assert.equal(snapA.byteLength, snapB.byteLength, "snapshots have identical byte length");

    const worker1 = new ArcaWorkerRuntimeClient();
    const worker2 = new ArcaWorkerRuntimeClient();
    const worker3 = new ArcaWorkerRuntimeClient();
    const worker4 = new ArcaWorkerRuntimeClient();
    try {
      await worker1.initSync(new Uint8Array(wasmBytes));
      await worker2.initSync(new Uint8Array(wasmBytes));
      await worker1.fromSnapshot("rt", snapA, restoreActor);
      await worker2.fromSnapshot("rt", snapB, restoreActor);
      const cursor1 = await worker1.projectionCursor("rt");
      const cursor2 = await worker2.projectionCursor("rt");
      assert.notEqual(
        cursor1.instanceIdHex,
        cursor2.instanceIdHex,
        "equal-length snapshots in separate workers must NOT collide on ProjectionInstance",
      );

      // Even restoring the EXACT SAME snapshot bytes with the same actorIdHex in two fresh workers
      // must mint distinct ProjectionInstance IDs via CSPRNG entropy seeding!
      await worker3.initSync(new Uint8Array(wasmBytes));
      await worker4.initSync(new Uint8Array(wasmBytes));
      await worker3.fromSnapshot("rt", snapA, restoreActor);
      await worker4.fromSnapshot("rt", snapA, restoreActor);
      const cursor3 = await worker3.projectionCursor("rt");
      const cursor4 = await worker4.projectionCursor("rt");
      assert.notEqual(
        cursor3.instanceIdHex,
        cursor4.instanceIdHex,
        "identical snapshot bytes in separate workers must NOT collide on ProjectionInstance",
      );

      const proj3 = await worker3.transactProjectedHostCommand(
        "rt",
        cursor3.instanceIdHex,
        cursor3.revision,
        true,
        encodeHostStep(createRootTextStep()),
      );
      await assert.rejects(
        () =>
          worker4.validatePatchBatch(
            cursor4.instanceIdHex,
            cursor4.revision,
            proj3.patchBatchBytes,
          ),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "ResyncRequired" &&
          err.status === 21 &&
          err.subcode === 3,
      );
    } finally {
      await worker1.terminate();
      await worker2.terminate();
      await worker3.terminate();
      await worker4.terminate();
    }
  });

  test("RM6 M4: Worker transferBuffer safely handles shared-arena subarrays, pooled Node Buffers, and SharedArrayBuffer views", async () => {
    const wasmBytes = readFileSync(
      join(__dirname, "../dist/collab_wasm_bg.wasm"),
    );
    const docHex = idHex(0xe1);
    const scopeHex = idHex(0xe2);

    const author = ArcaRuntime.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: idHex(0xe3),
    });
    let textIdHex: string;
    let ch1: Uint8Array;
    let ch2: Uint8Array;
    let ch3: Uint8Array;
    try {
      const c1 = author.createRootText();
      textIdHex = c1.created[0]!.idHex;
      ch1 = c1.outboundChange;
      ch2 = author.insertText(textIdHex, 0, "hello").outboundChange;
      ch3 = author.insertText(textIdHex, 5, " world").outboundChange;
    } finally {
      author.free();
    }

    // 1. Node ArcaWorkerRuntimeClient
    const worker = new ArcaWorkerRuntimeClient();
    try {
      const wasmArena = new Uint8Array(wasmBytes.byteLength + 16);
      wasmArena.set(wasmBytes, 8);
      await worker.initSync(wasmArena.subarray(8, 8 + wasmBytes.byteLength), true);
      assert.equal(
        wasmArena.buffer.byteLength,
        wasmBytes.byteLength + 16,
        "shared wasmArena backing ArrayBuffer must NOT be detached when passing a subarray",
      );

      await worker.create("rt1", {
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        actorIdHex: idHex(0xe4),
      });

      // Shared-arena subarrays via applyChange(..., true)
      const arena = new Uint8Array(ch1.byteLength + ch2.byteLength);
      arena.set(ch1, 0);
      arena.set(ch2, ch1.byteLength);
      await worker.applyChange("rt1", arena.subarray(0, ch1.byteLength), true);
      assert.equal(
        arena.buffer.byteLength,
        ch1.byteLength + ch2.byteLength,
        "shared arena must NOT be detached by applyChange subarray transfer",
      );
      await worker.applyChange("rt1", arena.subarray(ch1.byteLength), true);
      assert.equal(await worker.visibleText("rt1", textIdHex), "hello");

      // Pooled Node Buffer via applyChange(..., true)
      const poolSibling = Buffer.from("sibling-in-shared-pool");
      const pooledCh3 = Buffer.from(bytesToLowerHex(ch3), "hex");
      await worker.applyChange("rt1", pooledCh3, true);
      assert.equal(poolSibling.toString("utf8"), "sibling-in-shared-pool");
      assert.equal(await worker.visibleText("rt1", textIdHex), "hello world");

      // Shared-arena subarrays array via applyChanges(..., true)
      await worker.create("rt2", {
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        actorIdHex: idHex(0xe5),
      });
      const arena2 = new Uint8Array(ch1.byteLength + ch2.byteLength);
      arena2.set(ch1, 0);
      arena2.set(ch2, ch1.byteLength);
      await worker.applyChanges(
        "rt2",
        [arena2.subarray(0, ch1.byteLength), arena2.subarray(ch1.byteLength)],
        true,
      );
      assert.equal(arena2.buffer.byteLength, ch1.byteLength + ch2.byteLength);
      assert.equal(await worker.visibleText("rt2", textIdHex), "hello");

      // SharedArrayBuffer views via applyChange(..., true) and applyChanges(..., true)
      const sabChange = new Uint8Array(new SharedArrayBuffer(ch3.byteLength));
      sabChange.set(ch3);
      await worker.applyChange("rt2", sabChange, true);
      assert.equal(await worker.visibleText("rt2", textIdHex), "hello world");

      await worker.create("rt3", {
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        actorIdHex: idHex(0xe6),
      });
      const rawBatch = encodeChangeBatchCbor([ch1, ch2, ch3]);
      const sabBatch = new Uint8Array(new SharedArrayBuffer(rawBatch.byteLength));
      sabBatch.set(rawBatch);
      await worker.applyChanges("rt3", sabBatch, true);
      assert.equal(await worker.visibleText("rt3", textIdHex), "hello world");
    } finally {
      await worker.terminate();
    }

    // 2. Browser ArcaBrowserWorkerClient over MessageChannel
    const channel = new MessageChannel();
    const webModuleUrl = pathToFileURL(
      join(__dirname, "../dist/esm/collab_wasm.mjs"),
    ).href;
    const importEsm = new Function("u", "return import(u);") as (
      u: string,
    ) => Promise<import("./runtime_core").WasmWebModuleBindings>;
    const detachHost = attachBrowserWorkerHost(
      channel.port1 as unknown as import("./web_worker_client").DedicatedWorkerScopeLike,
      () => importEsm(webModuleUrl),
    );
    channel.port1.start();
    const browserClient = new ArcaBrowserWorkerClient(
      channel.port2 as unknown as import("./web_worker_client").WorkerLike,
    );
    try {
      const wasmSubArena = new Uint8Array(wasmBytes.byteLength + 8);
      wasmSubArena.set(wasmBytes, 4);
      await browserClient.initSync(
        wasmSubArena.subarray(4, 4 + wasmBytes.byteLength),
        true,
      );
      assert.equal(wasmSubArena.buffer.byteLength, wasmBytes.byteLength + 8);

      await browserClient.create("br1", {
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        actorIdHex: idHex(0xe7),
      });
      const brArena = new Uint8Array(ch1.byteLength + ch2.byteLength);
      brArena.set(ch1, 0);
      brArena.set(ch2, ch1.byteLength);
      await browserClient.applyChange("br1", brArena.subarray(0, ch1.byteLength), true);
      assert.equal(brArena.buffer.byteLength, ch1.byteLength + ch2.byteLength);
      await browserClient.applyChange("br1", brArena.subarray(ch1.byteLength), true);
      await browserClient.applyChange("br1", Buffer.from(bytesToLowerHex(ch3), "hex"), true);
      assert.equal(await browserClient.visibleText("br1", textIdHex), "hello world");
    } finally {
      await browserClient.terminate();
      detachHost();
      channel.port1.close();
      channel.port2.close();
    }
  });
});

describe("RM8c: Plate v53 decimal parity & catalog-parity-v1-goldens", () => {
  test("RM8c: plate_bridge preserves high-precision canonical decimals, scientific notation, classic/indent lists, table M1-M3 merge/split, and Irrumpe 24-construct parity", async () => {
    const relay = await startMultiRoomLiveRelayServer(["--max-rooms", "16"]);
    const clients: ArcaThinClient[] = [];
    const openRoom = async (docByte: number, scopeByte: number): Promise<ArcaThinClient> => {
      const client = new ArcaThinClient({
        documentIdHex: idHex(docByte),
        scopeIdHex: idHex(scopeByte),
      });
      clients.push(client);
      await client.connect(relay.url);
      return client;
    };

    const readTextField = (
      comp: import("./read_surface").ComponentView,
      field: string,
    ): string | undefined => {
      const fv = comp.fields.get(field);
      return fv?.kind === "value" && fv.isSet && fv.value.kind === "text"
        ? fv.value.value
        : undefined;
    };

    const shaHex = "ef".repeat(32);

    try {
      // -------------------------------------------------------------------------
      // Part A: High-precision >53-bit canonical decimals & scientific notation
      // -------------------------------------------------------------------------
      const decClientA = await openRoom(0xd1, 0xe1);
      const decClientB = await openRoom(0xd2, 0xe2);

      const decimalDoc: PlateElement[] = [
        {
          type: "p",
          lineHeight: "0.0000000000005",
          children: [{ text: "Sub-1e-12 positive_decimal lineHeight" }],
        },
        {
          type: "p",
          lineHeight: "9007199254740993",
          children: [{ text: ">53-bit positive_decimal lineHeight" }],
        },
        {
          type: "p",
          lineHeight: 1.5,
          children: [{ text: "Lossless number lineHeight" }],
        },
        {
          type: "img",
          url: "https://irrumpe.app/hp1.png",
          width: "12345678901234567890.125",
          children: [{ text: "" }],
        },
        {
          type: "img",
          url: "https://irrumpe.app/hp2.png",
          width: "9007199254740993.5",
          children: [{ text: "" }],
        },
        {
          type: "img",
          url: "https://irrumpe.app/hp3.png",
          width: "0.00000000000005",
          children: [{ text: "" }],
        },
        {
          type: "img",
          url: "https://irrumpe.app/lossless.png",
          width: 480,
          children: [{ text: "" }],
        },
        {
          type: "table",
          marginLeft: "12345678901234567890.125",
          colSizes: [
            "12345678901234567890.125",
            "9007199254740993.5",
            "0.00000000000005",
            240,
          ],
          children: [
            {
              type: "tr",
              size: "12345678901234567890.125",
              children: [
                { type: "td", children: [{ type: "p", children: [{ text: "r1c1" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r1c2" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r1c3" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r1c4" }] }] },
              ],
            },
            {
              type: "tr",
              size: "9007199254740993.5",
              children: [
                { type: "td", children: [{ type: "p", children: [{ text: "r2c1" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r2c2" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r2c3" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r2c4" }] }] },
              ],
            },
            {
              type: "tr",
              size: "0.00000000000005",
              children: [
                { type: "td", children: [{ type: "p", children: [{ text: "r3c1" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r3c2" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r3c3" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "r3c4" }] }] },
              ],
            },
          ],
        },
        {
          type: "column_group",
          children: [
            {
              type: "column",
              width: "33.333333333333333333%",
              children: [{ type: "p", children: [{ text: "Third A" }] }],
            },
            {
              type: "column",
              width: "33.333333333333333333%",
              children: [{ type: "p", children: [{ text: "Third B" }] }],
            },
            {
              type: "column",
              width: "33.333333333333333334%",
              children: [{ type: "p", children: [{ text: "Third C" }] }],
            },
          ],
        },
        {
          type: "excalidraw",
          appState: {
            zoom: 1e-14,
            offset: -2.5e-13,
            scale: 1.25e22,
          },
          elements: [
            {
              id: "hp-rect",
              type: "rectangle",
              index: "a0",
              x: 1e-14,
              y: -1e-14,
              width: 1e22,
              height: "12345678901234567890.25",
            },
          ],
          children: [{ text: "" }],
        },
      ];

      const collectCanonicalDecimalSnapshot = async (
        client: ArcaThinClient,
      ): Promise<Record<string, unknown>> => {
        const rootIds = await client.readChildren({ kind: "scopeRoot" });
        const views = await Promise.all(rootIds.map((id) => client.readComponent(id)));
        const tableView = views[7]!;
        const tableCols = await Promise.all(
          (tableView.slots.find((s) => s.slot === "columns")?.childrenIdHex ?? []).map((id) =>
            client.readComponent(id),
          ),
        );
        const tableRows = await Promise.all(
          (tableView.slots.find((s) => s.slot === "rows")?.childrenIdHex ?? []).map((id) =>
            client.readComponent(id),
          ),
        );
        const colGroupView = views[8]!;
        const cols = await Promise.all(
          (colGroupView.slots.find((s) => s.slot === "columns")?.childrenIdHex ?? []).map((id) =>
            client.readComponent(id),
          ),
        );
        const excalView = views[9]!;
        const appStateField = excalView.fields.get("app_state");
        const elemField = excalView.fields.get("elements");
        const hpElem = elemField?.kind === "map" ? elemField.entries.get("hp-rect") : undefined;
        return {
          lineHeights: [
            readTextField(views[0]!, "line_height"),
            readTextField(views[1]!, "line_height"),
            readTextField(views[2]!, "line_height"),
          ],
          imgWidths: [
            readTextField(views[3]!, "width"),
            readTextField(views[4]!, "width"),
            readTextField(views[5]!, "width"),
            readTextField(views[6]!, "width"),
          ],
          tableMarginLeft: readTextField(tableView, "margin_left"),
          tableColWidths: tableCols.map((c) => readTextField(c, "width")),
          tableRowHeights: tableRows.map((r) => readTextField(r, "height")),
          columnWidths: cols.map((c) => readTextField(c, "width")),
          excalAppStateCborHex:
            appStateField?.kind === "value" && appStateField.isSet
              ? bytesToLowerHex(encodeCborValue(appStateField.value))
              : null,
          excalElemCborHex: hpElem ? bytesToLowerHex(encodeCborValue(hpElem)) : null,
        };
      };

      const decImportA = await importPlateDocumentToThinClient(decClientA, decimalDoc);
      assert.equal(decImportA.rootComponentIdsHex.length, decimalDoc.length);

      const canonicalA = await collectCanonicalDecimalSnapshot(decClientA);
      assert.deepEqual(canonicalA.lineHeights, ["0.0000000000005", "9007199254740993", "1.5"]);
      assert.deepEqual(canonicalA.imgWidths, [
        "12345678901234567890.125",
        "9007199254740993.5",
        "0.00000000000005",
        "480",
      ]);
      assert.equal(canonicalA.tableMarginLeft, "12345678901234567890.125");
      assert.deepEqual(canonicalA.tableColWidths, [
        "12345678901234567890.125",
        "9007199254740993.5",
        "0.00000000000005",
        "240",
      ]);
      assert.deepEqual(canonicalA.tableRowHeights, [
        "12345678901234567890.125",
        "9007199254740993.5",
        "0.00000000000005",
      ]);
      assert.deepEqual(canonicalA.columnWidths, [
        "33.333333333333333333%",
        "33.333333333333333333%",
        "33.333333333333333334%",
      ]);

      const exportedDecA = await exportThinClientToPlateDocument(decClientA);
      assert.equal(exportedDecA[0]!.lineHeight, 5e-13);
      assert.equal(exportedDecA[1]!.lineHeight, "9007199254740993");
      assert.equal(exportedDecA[2]!.lineHeight, 1.5);
      assert.equal(exportedDecA[3]!.width, "12345678901234567890.125");
      assert.equal(exportedDecA[4]!.width, "9007199254740993.5");
      assert.equal(exportedDecA[5]!.width, 5e-14);
      assert.equal(exportedDecA[6]!.width, 480);
      assert.equal(exportedDecA[7]!.marginLeft, "12345678901234567890.125");
      assert.deepEqual(exportedDecA[7]!.colSizes, [
        "12345678901234567890.125",
        "9007199254740993.5",
        5e-14,
        240,
      ]);
      assert.equal((exportedDecA[7]!.children[0] as PlateElement).size, "12345678901234567890.125");
      assert.equal((exportedDecA[7]!.children[1] as PlateElement).size, "9007199254740993.5");
      assert.equal((exportedDecA[7]!.children[2] as PlateElement).size, 5e-14);
      assert.equal((exportedDecA[8]!.children[0] as PlateElement).width, "33.333333333333333333%");
      assert.deepEqual(exportedDecA[9]!.appState, {
        zoom: "0.00000000000001",
        offset: "-0.00000000000025",
        scale: "12500000000000000000000",
      });
      assert.deepEqual(exportedDecA[9]!.elements, [
        {
          id: "hp-rect",
          type: "rectangle",
          index: "a0",
          x: "0.00000000000001",
          y: "-0.00000000000001",
          width: "10000000000000000000000",
          height: "12345678901234567890.25",
        },
      ]);

      // Re-import exported Plate JSON into a fresh room and verify exact canonical CBOR fidelity
      await importPlateDocumentToThinClient(decClientB, exportedDecA);
      const canonicalB = await collectCanonicalDecimalSnapshot(decClientB);
      assert.deepEqual(canonicalB, canonicalA);
      assert.deepEqual(await exportThinClientToPlateDocument(decClientB), exportedDecA);

      // Verify undefined table-column width still exports as 0 alongside >53-bit defined width
      const sparseColClient = await openRoom(0xd3, 0xe3);
      await importPlateDocumentToThinClient(sparseColClient, [
        {
          type: "table",
          colSizes: ["12345678901234567890.125", undefined as unknown as number],
          children: [
            {
              type: "tr",
              children: [
                { type: "td", children: [{ type: "p", children: [{ text: "a" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "b" }] }] },
              ],
            },
          ],
        },
      ]);
      const sparseExported = await exportThinClientToPlateDocument(sparseColClient);
      assert.deepEqual(sparseExported[0]!.colSizes, ["12345678901234567890.125", 0]);

      // -------------------------------------------------------------------------
      // Part B: All 21 core.generic.v1 blocks, classic & indent lists, 4 inlines
      // (incl. empty inline_equation), link, 13 leaf marks, 4 block styles,
      // table M1-M3 merge/split, and 4 custom 131 adapters (incl. 6-column wide-columns)
      // -------------------------------------------------------------------------
      const stdCommands = [
        { name: "create", runtime_command: "CreateComponent", atomic: true },
        { name: "attach", runtime_command: "AttachComponent", atomic: true },
        { name: "move", runtime_command: "MoveComponent", atomic: true },
        { name: "detach", runtime_command: "DetachComponent", atomic: true },
        { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
        { name: "restore", runtime_command: "RestoreComponent", atomic: true },
      ];

      const galleryAdapter: CustomPlateBlockAdapter = {
        plateType: "irrumpe_gallery",
        arcaTypeId: "irrumpe.gallery",
        schemaVersion: 1,
        manifest: {
          manifest_format: 1,
          type_id: "irrumpe.gallery",
          schema_version: 1,
          state_profile: "core.generic.v1",
          fields: {
            layout: {
              kind: "profile_state",
              state_class: "replicated",
              required: true,
              immutable: false,
              value_schema: { type: "text", enum: ["grid", "carousel", "masonry"] },
            },
            caption: {
              kind: "owned_resource",
              state_class: "replicated",
              required: true,
              primitive: "RText",
              text_policy: "rich",
            },
          },
          slots: {},
          commands: stdCommands,
          anchors: [],
          capabilities: [],
          migration_policy: "explicit_only",
        },
        toArca: (el) => ({
          typeId: "irrumpe.gallery",
          schemaVersion: 1,
          initialFields: [["layout", Cbor.text(String(el.layout ?? "grid"))]],
          ownedTextField: {
            field: "caption",
            policy: "rich",
            inlineNodes: el.children,
          },
        }),
        fromArca: ({ component, readOwnedText }) => {
          const layout = readTextField(component, "layout") ?? "grid";
          const caption = readOwnedText("caption");
          return {
            type: "irrumpe_gallery",
            layout,
            children: [{ text: caption?.visible ?? "" }],
          };
        },
      };

      const figmaEmbedAdapter: CustomPlateBlockAdapter = {
        plateType: "irrumpe_figma_embed",
        arcaTypeId: "irrumpe.figma-embed",
        schemaVersion: 1,
        manifest: {
          manifest_format: 1,
          type_id: "irrumpe.figma-embed",
          schema_version: 1,
          state_profile: "core.generic.v1",
          fields: {
            url: {
              kind: "profile_state",
              state_class: "replicated",
              required: true,
              immutable: false,
              value_schema: { type: "text", max_bytes: 2048 },
            },
            node_id: {
              kind: "profile_state",
              state_class: "replicated",
              required: false,
              immutable: false,
              value_schema: { type: "text", max_bytes: 128 },
            },
          },
          slots: {},
          commands: stdCommands,
          anchors: [],
          capabilities: [],
          migration_policy: "explicit_only",
        },
        toArca: (el) => {
          const fields: Array<readonly [string, CborValue]> = [
            ["url", Cbor.text(String(el.url ?? ""))],
          ];
          if (typeof el.nodeId === "string") {
            fields.push(["node_id", Cbor.text(el.nodeId)]);
          }
          return {
            typeId: "irrumpe.figma-embed",
            schemaVersion: 1,
            initialFields: fields,
          };
        },
        fromArca: ({ component }) => {
          const url = readTextField(component, "url") ?? "";
          const nodeId = readTextField(component, "node_id");
          return {
            type: "irrumpe_figma_embed",
            url,
            ...(nodeId !== undefined ? { nodeId } : {}),
            children: [{ text: "" }],
          };
        },
      };

      const mentionCardAdapter: CustomPlateBlockAdapter = {
        plateType: "irrumpe_mention_card",
        arcaTypeId: "irrumpe.mention-card",
        schemaVersion: 1,
        manifest: {
          manifest_format: 1,
          type_id: "irrumpe.mention-card",
          schema_version: 1,
          state_profile: "core.generic.v1",
          fields: {
            entity_ref: {
              kind: "profile_state",
              state_class: "replicated",
              required: true,
              immutable: true,
              value_schema: { type: "text", max_bytes: 128 },
            },
            summary: {
              kind: "owned_resource",
              state_class: "replicated",
              required: true,
              primitive: "RText",
              text_policy: "rich",
            },
          },
          slots: {},
          commands: stdCommands,
          anchors: [],
          capabilities: [],
          migration_policy: "explicit_only",
        },
        toArca: (el) => ({
          typeId: "irrumpe.mention-card",
          schemaVersion: 1,
          initialFields: [["entity_ref", Cbor.text(String(el.entityRef ?? ""))]],
          ownedTextField: {
            field: "summary",
            policy: "rich",
            inlineNodes: el.children,
          },
        }),
        fromArca: ({ component, readOwnedText }) => ({
          type: "irrumpe_mention_card",
          entityRef: readTextField(component, "entity_ref") ?? "",
          children: [{ text: readOwnedText("summary")?.visible ?? "" }],
        }),
      };

      const wideColumnsAdapter: CustomPlateBlockAdapter = {
        plateType: "irrumpe_wide_columns",
        arcaTypeId: "irrumpe.wide-columns",
        schemaVersion: 1,
        manifest: {
          manifest_format: 1,
          type_id: "irrumpe.wide-columns",
          schema_version: 1,
          state_profile: "core.generic.v1",
          fields: {},
          slots: {
            columns: {
              allowed_definitions: [{ type_id: "core.column", schema_version: 1 }],
              min: 0,
              max: 8,
            },
          },
          commands: stdCommands,
          anchors: [],
          capabilities: [],
          migration_policy: "explicit_only",
        },
        toArca: (el) => ({
          typeId: "irrumpe.wide-columns",
          schemaVersion: 1,
          slotChildren: {
            columns: el.children as readonly PlateElement[],
          },
        }),
        fromArca: ({ exportSlotChildren }) => ({
          type: "irrumpe_wide_columns",
          children: exportSlotChildren("columns"),
        }),
      };

      const irrumpeCustomBlocks = [
        galleryAdapter,
        figmaEmbedAdapter,
        mentionCardAdapter,
        wideColumnsAdapter,
      ] as const;

      const parityDoc: PlateElement[] = [
        // All 6 heading levels + all 4 block styles (including indent 0/16 & textIndent -16/16)
        { type: "h1", textAlign: "start", lineHeight: 1.25, indent: 0, textIndent: 0, children: [{ text: "Heading 1" }] },
        { type: "h2", textAlign: "left", lineHeight: 1.5, indent: 16, textIndent: -16, children: [{ text: "Heading 2" }] },
        { type: "h3", textAlign: "center", indent: 2, textIndent: 16, children: [{ text: "Heading 3" }] },
        { type: "h4", textAlign: "right", children: [{ text: "Heading 4" }] },
        { type: "h5", textAlign: "end", children: [{ text: "Heading 5" }] },
        { type: "h6", textAlign: "justify", children: [{ text: "Heading 6" }] },
        // Paragraph with all 13 leaf marks + link + all 4 inline atoms (including empty inline_equation "")
        {
          type: "p",
          textAlign: "left",
          lineHeight: "1.75",
          indent: 1,
          textIndent: -1,
          children: [
            {
              text: "AllMarks",
              bold: true,
              italic: true,
              underline: true,
              strikethrough: true,
              code: true,
              kbd: true,
              subscript: true,
              superscript: true,
              highlight: true,
              color: "#112233",
              backgroundColor: "#FFEEAA",
              fontSize: "16px",
              fontFamily: "IBM Plex Sans",
            },
            { text: " " },
            {
              type: "a",
              url: "https://arcanine.dev/docs",
              target: "_blank",
              children: [{ text: "Docs", bold: true }],
            },
            { text: " " },
            {
              type: "mention",
              ref: "user:99",
              label: "Ada",
              value: "Ada",
              kind: "user",
              id: "99",
              title: "Ada",
              children: [{ text: "" }],
            },
            { text: " " },
            { type: "date", date: "2026-11-25", children: [{ text: "" }] },
            { text: " " },
            { type: "inline_equation", texExpression: "E = mc^2", children: [{ text: "" }] },
            { text: " " },
            { type: "inline_equation", texExpression: "", children: [{ text: "" }] },
            { text: " " },
            { type: "footnote_ref", identifier: "fn-1", children: [{ text: "" }] },
          ],
        },
        // Classic nested list (ul -> li -> ol start=4 + task)
        {
          type: "ul",
          children: [
            {
              type: "li",
              children: [
                { type: "lic", children: [{ text: "Classic bullet" }] },
                {
                  type: "ol",
                  start: 4,
                  children: [
                    { type: "li", children: [{ type: "lic", children: [{ text: "Classic step 4" }] }] },
                    { type: "li", children: [{ type: "lic", children: [{ text: "Classic step 5" }] }] },
                  ],
                },
              ],
            },
            {
              type: "li",
              checked: false,
              children: [{ type: "lic", children: [{ text: "Classic open task" }] }],
            },
          ],
        },
        // Flat indent list with listRestart & listLevels
        {
          type: "p",
          listType: "numbered",
          listStyleType: "decimal",
          listStyle: "decimal",
          listId: "list-a",
          listStart: 2,
          listRestart: 2,
          listLevels: [{ start: 1, style: "decimal" }],
          indent: 1,
          children: [{ text: "Indent numbered item" }],
        },
        {
          type: "p",
          listType: "task",
          listStyleType: "todo",
          listStyle: "todo",
          checked: true,
          indent: 2,
          children: [{ text: "Indent checked task" }],
        },
        { type: "blockquote", children: [{ type: "p", children: [{ text: "Quoted line" }] }] },
        { type: "hr", children: [{ text: "" }] },
        {
          type: "callout",
          variant: "warning",
          icon: "⚡",
          backgroundColor: "#FEF3C7",
          children: [{ type: "p", children: [{ text: "Callout body" }] }],
        },
        {
          type: "code_block",
          lang: "typescript",
          children: [
            { type: "code_line", children: [{ text: "const x = 1;" }] },
            { type: "code_line", children: [{ text: "export { x };" }] },
          ],
        },
        // 5-column core.column-group (max allowed = 5)
        {
          type: "column_group",
          children: Array.from({ length: 5 }, (_, i) => ({
            type: "column",
            width: "20%",
            children: [{ type: "p", children: [{ text: `Col ${i + 1}` }] }],
          })),
        },
        // toggle/details with paragraph summary AND toggle/details with heading summary
        {
          type: "toggle",
          summary: [{ text: "Paragraph summary" }],
          children: [{ type: "p", children: [{ text: "Details body 1" }] }],
        },
        {
          type: "toggle",
          summary: [{ type: "h3", children: [{ text: "Heading summary" }] }],
          children: [{ type: "p", children: [{ text: "Details body 2" }] }],
        },
        { type: "equation", texExpression: "\\int_0^1 x\\,dx = \\frac{1}{2}", children: [{ text: "" }] },
        // excalidraw with reverse-ordered elements proving z-order sort + files blob
        {
          type: "excalidraw",
          appState: { viewBackgroundColor: "#ffffff", gridSize: 10 },
          elements: [
            { id: "z-second", type: "ellipse", index: "b1", x: 10 },
            { id: "z-first", type: "rectangle", index: "a0", x: 5 },
          ],
          files: {
            "asset-1": { sha256: shaHex, byte_length: 64, media_type: "image/png" },
          },
          children: [{ text: "" }],
        },
        {
          type: "footnote_definition",
          identifier: "fn-1",
          children: [{ type: "p", children: [{ text: "Footnote explanation." }] }],
        },
        // All 5 media types with align: left|center|right DISTINCT from textAlign
        {
          type: "img",
          url: "https://irrumpe.app/hero.png",
          blob: { sha256: shaHex, byte_length: 128, media_type: "image/png" },
          width: 640,
          align: "left",
          textAlign: "right",
          caption: [{ text: "Img caption" }],
          children: [{ text: "" }],
        },
        {
          type: "video",
          url: "https://irrumpe.app/demo.mp4",
          blob: { sha256: shaHex, byte_length: 256, media_type: "video/mp4" },
          width: 800,
          align: "center",
          textAlign: "justify",
          provider: "mux",
          sourceUrl: "https://stream.example.com/1",
          caption: [{ text: "Video caption" }],
          children: [{ text: "" }],
        },
        {
          type: "audio",
          url: "https://irrumpe.app/clip.mp3",
          blob: { sha256: shaHex, byte_length: 512, media_type: "audio/mpeg" },
          align: "right",
          textAlign: "start",
          caption: [{ text: "Audio caption" }],
          children: [{ text: "" }],
        },
        {
          type: "file",
          url: "https://irrumpe.app/spec.pdf",
          blob: { sha256: shaHex, byte_length: 1024, media_type: "application/pdf" },
          name: "spec.pdf",
          width: 320,
          align: "left",
          textAlign: "end",
          caption: [{ text: "File caption" }],
          children: [{ text: "" }],
        },
        {
          type: "media_embed",
          url: "https://player.example.com/embed/42",
          width: 560,
          align: "center",
          textAlign: "left",
          provider: "vimeo",
          sourceUrl: "https://vimeo.com/42",
          sourceKind: "iframe",
          caption: [{ text: "Embed caption" }],
          children: [{ text: "" }],
        },
        // Document table with th header, M1-M3 colSpan/rowSpan merge, borders, background
        {
          type: "table",
          marginLeft: 16,
          colSizes: [150, 200, 250],
          children: [
            {
              type: "tr",
              size: 40,
              children: [
                {
                  type: "th",
                  colSpan: 2,
                  background: "#E2E8F0",
                  borders: {
                    top: { size: 1, color: "#000000" },
                    bottom: { size: 2, color: "#000000" },
                  },
                  children: [{ type: "p", children: [{ text: "Merged Header M1" }] }],
                },
                {
                  type: "td",
                  children: [{ type: "p", children: [{ text: "" }] }],
                },
                {
                  type: "th",
                  rowSpan: 2,
                  background: "#CBD5E1",
                  borders: { left: { size: 1, color: "#111111" }, right: { size: 1, color: "#111111" } },
                  children: [{ type: "p", children: [{ text: "Tall Header M2" }] }],
                },
              ],
            },
            {
              type: "tr",
              size: 32,
              children: [
                { type: "td", children: [{ type: "p", children: [{ text: "Cell A" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "Cell B" }] }] },
                { type: "td", children: [{ type: "p", children: [{ text: "" }] }] },
              ],
            },
          ],
        },
        { type: "toc", children: [{ text: "" }] },
        // 4 custom 131 adapters including 6-column irrumpe.wide-columns@1
        {
          type: "irrumpe_gallery",
          layout: "masonry",
          children: [{ text: "Launch screenshots" }],
        },
        {
          type: "irrumpe_figma_embed",
          url: "https://www.figma.com/file/abc123",
          nodeId: "1:2",
          children: [{ text: "" }],
        },
        {
          type: "irrumpe_mention_card",
          entityRef: "project:arcanine",
          children: [{ text: "ArcaNine runtime" }],
        },
        {
          type: "irrumpe_wide_columns",
          children: Array.from({ length: 6 }, (_, i) => ({
            type: "column",
            width: "16.666666666666666667%",
            children: [{ type: "p", children: [{ text: `Wide ${i + 1}` }] }],
          })),
        },
      ];

      const clientC = await openRoom(0xd4, 0xe4);
      const clientD = await openRoom(0xd5, 0xe5);
      const clientE = await openRoom(0xd6, 0xe6);
      const rejectClient = await openRoom(0xd7, 0xe7);

      // Verify 6-column core.column-group and out-of-range indent/textIndent rejections
      const initialRejHash = rejectClient.getSnapshot().stateHashHex;
      for (const badDoc of [
        [
          {
            type: "column_group",
            children: Array.from({ length: 6 }, (_, i) => ({
              type: "column",
              children: [{ type: "p", children: [{ text: `Overflow ${i}` }] }],
            })),
          },
        ],
        [{ type: "p", indent: 17, children: [{ text: "too deep" }] }],
        [{ type: "p", indent: -1, children: [{ text: "negative indent" }] }],
        [{ type: "p", textIndent: 17, children: [{ text: "too positive" }] }],
        [{ type: "p", textIndent: -17, children: [{ text: "too negative" }] }],
      ] as PlateElement[][]) {
        await assert.rejects(
          () => importPlateDocumentToThinClient(rejectClient, badDoc),
          (err: unknown) => isArcaError(err) && err.code === "InvalidArgument",
        );
        assert.equal(rejectClient.getSnapshot().stateHashHex, initialRejHash);
      }

      const importedC = await importPlateDocumentToThinClient(clientC, parityDoc, {
        customBlocks: irrumpeCustomBlocks,
      });
      assert.equal(clientC.getSnapshot().registryKeys.length, 28);
      assert.ok(importedC.stateHashHex && importedC.stateHashHex.length === 64);

      const exportedIndentC = await exportThinClientToPlateDocument(clientC, {
        listFormat: "indent",
        customBlocks: irrumpeCustomBlocks,
      });
      const exportedClassicC = await exportThinClientToPlateDocument(clientC, {
        listFormat: "classic",
        customBlocks: irrumpeCustomBlocks,
      });

      // Verify excalidraw z-order sorting (a0 before b1)
      const excalExported = exportedIndentC.find((el) => el.type === "excalidraw")!;
      assert.deepEqual(
        (excalExported.elements as ReadonlyArray<{ readonly id: string }>).map((e) => e.id),
        ["z-first", "z-second"],
      );
      // Verify media align vs textAlign distinctness across all 5 media blocks
      const imgExported = exportedIndentC.find((el) => el.type === "img")!;
      assert.equal(imgExported.align, "left");
      assert.equal(imgExported.textAlign, "right");
      const videoExported = exportedIndentC.find((el) => el.type === "video")!;
      assert.equal(videoExported.align, "center");
      assert.equal(videoExported.textAlign, "justify");
      const audioExported = exportedIndentC.find((el) => el.type === "audio")!;
      assert.equal(audioExported.align, "right");
      assert.equal(audioExported.textAlign, "start");
      const fileExported = exportedIndentC.find((el) => el.type === "file")!;
      assert.equal(fileExported.align, "left");
      assert.equal(fileExported.textAlign, "end");
      const embedExported = exportedIndentC.find((el) => el.type === "media_embed")!;
      assert.equal(embedExported.align, "center");
      assert.equal(embedExported.textAlign, "left");
      // Verify 6-column custom irrumpe.wide-columns@1 round-tripped with all 6 columns
      const wideExported = exportedIndentC.find((el) => el.type === "irrumpe_wide_columns")!;
      assert.equal(wideExported.children.length, 6);

      // Re-import BOTH indent and classic exports into fresh rooms and verify lossless round-trips
      await importPlateDocumentToThinClient(clientD, exportedIndentC, {
        customBlocks: irrumpeCustomBlocks,
      });
      assert.deepEqual(
        await exportThinClientToPlateDocument(clientD, {
          listFormat: "indent",
          customBlocks: irrumpeCustomBlocks,
        }),
        exportedIndentC,
      );

      await importPlateDocumentToThinClient(clientE, exportedClassicC, {
        customBlocks: irrumpeCustomBlocks,
      });
      assert.deepEqual(
        await exportThinClientToPlateDocument(clientE, {
          listFormat: "classic",
          customBlocks: irrumpeCustomBlocks,
        }),
        exportedClassicC,
      );

      // Live table split (reversing M1 colSpan: 2 on row 0 col 0 and populating unmerged col 1)
      const rootIdsC = await clientC.readChildren({ kind: "scopeRoot" });
      let tableIdC: string | null = null;
      for (const id of rootIdsC) {
        const cv = await clientC.readComponent(id);
        if (cv.definition.typeId === "core.table") {
          tableIdC = id;
          break;
        }
      }
      assert.ok(tableIdC, "table must exist in clientC");
      const tableCompC = await clientC.readComponent(tableIdC);
      const colIdsC = tableCompC.slots.find((s) => s.slot === "columns")!.childrenIdHex;
      const rowIdsC = tableCompC.slots.find((s) => s.slot === "rows")!.childrenIdHex;
      const row0IdC = rowIdsC[0]!;
      const col0IdC = colIdsC[0]!;
      const col1IdC = colIdsC[1]!;

      const keysC = clientC.getSnapshot().registryKeys;
      const splitCreate = await clientC.executeTransaction([
        {
          kind: "setField",
          componentIdHex: row0IdC,
          field: "cell_attributes",
          key: col0IdC,
          value: {
            kind: "set",
            value: Cbor.map([
              [Cbor.text("header"), Cbor.bool(true)],
              [Cbor.text("background"), Cbor.text("#E2E8F0")],
            ]),
          },
        },
        {
          kind: "createComponent",
          definition: resolveDefinition(keysC, "core.paragraph", 1),
          initialFields: [],
          references: [],
        },
      ]);
      const splitParaId = splitCreate.created[0]!.idHex;
      const splitTextId = splitCreate.created[1]!.idHex;
      const existingCol1Children = await clientC.readChildren({
        kind: "slot",
        parentIdHex: row0IdC,
        slot: `cell:${col1IdC}`,
      });
      const emptyCellNeighbors = blockNeighbors([], 0);
      await clientC.executeTransaction([
        ...existingCol1Children.map((cid) => ({
          kind: "detachComponent" as const,
          componentIdHex: cid,
        })),
        {
          kind: "attachComponent",
          componentIdHex: splitParaId,
          target: { kind: "slot", parentIdHex: row0IdC, slot: `cell:${col1IdC}` },
          before: emptyCellNeighbors.before,
          after: emptyCellNeighbors.after,
        },
        {
          kind: "insertText",
          textIdHex: splitTextId,
          scalarIndex: 0,
          text: "Split Col 1",
        },
      ]);

      const exportedSplit = await exportThinClientToPlateDocument(clientC, {
        listFormat: "indent",
        customBlocks: irrumpeCustomBlocks,
      });
      const splitTable = exportedSplit.find((el) => el.type === "table")!;
      const splitRow0 = splitTable.children[0] as PlateElement;
      const splitCell0 = splitRow0.children[0] as PlateElement;
      const splitCell1 = splitRow0.children[1] as PlateElement;
      assert.equal(splitCell0.type, "th");
      assert.equal(splitCell0.colSpan, undefined);
      assert.deepEqual(splitCell1.children, [{ type: "p", children: [{ text: "Split Col 1" }] }]);

      const splitReimportClient = await openRoom(0xd8, 0xe8);
      await importPlateDocumentToThinClient(splitReimportClient, [splitTable]);
      assert.deepEqual(await exportThinClientToPlateDocument(splitReimportClient), [splitTable]);
    } finally {
      for (const c of clients) {
        c.disconnect();
      }
      await relay.close();
    }
  });

  test("RM8c: catalog-parity-v1-goldens.json converges all 51 families across Node ArcaRuntime, Browser ESM bundle, and Web Worker client", async () => {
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
        case 1: {
          const view = decodeComponentView(viewBytes);
          assert.equal(view.componentIdHex.length, 32, `${label} component view`);
          break;
        }
        case 2: {
          const children = decodeComponentChildren(viewBytes);
          assert.ok(Array.isArray(children), `${label} children view`);
          break;
        }
        case 3: {
          const tv = decodeTextView(viewBytes);
          assert.equal(tv.textIdHex.length, 32, `${label} text view`);
          break;
        }
        case 4: {
          const ids = decodeCommentIds(viewBytes);
          assert.ok(Array.isArray(ids), `${label} commentIds view`);
          break;
        }
        case 5: {
          const cv = decodeCommentView(viewBytes);
          assert.equal(cv.commentIdHex.length, 32, `${label} comment view`);
          break;
        }
        case 6: {
          const roots = decodeRootTexts(viewBytes);
          assert.ok(Array.isArray(roots), `${label} rootTexts view`);
          break;
        }
        case 7: {
          const refView = decodeReferenceResolutionView(viewBytes);
          assert.ok(
            refView === null || typeof refView.state === "string",
            `${label} referenceResolution view`,
          );
          break;
        }
        case 8: {
          const eff = decodeEffectiveRegistryView(viewBytes);
          assert.ok(eff.length >= 24, `${label} effectiveRegistry view`);
          break;
        }
        case 9: {
          const sp = decodeScopePolicyView(viewBytes);
          assert.ok(
            sp === null || (sp.entries.length >= 1 && sp.effective === sp.entries[0]!.policy),
            `${label} scopePolicy view`,
          );
          break;
        }
        default:
          assert.fail(`${label} unexpected read query tag ${tag}`);
      }
    };

    interface SyncRuntimeLike {
      applyChange(change: Uint8Array): { readonly pendingChanges: number; readonly stateHashHex: string };
      applyChanges(changes: readonly Uint8Array[] | Uint8Array): {
        readonly pendingChanges: number;
        readonly stateHashHex: string;
      };
      stateHashHex(): string;
      snapshot(): {
        readonly snapshotBlobBytes: Uint8Array;
        readonly snapshotBlobHashHex: string;
        readonly canonicalStateBytes: Uint8Array;
        readonly kernelStateHashHex: string;
      };
      readBytes(query: Uint8Array): Uint8Array;
      tableProjection(viewIdHex: string): {
        readonly componentIdHex: string;
        readonly projectionBytes: Uint8Array;
      };
      chartProjection(viewIdHex: string): {
        readonly componentIdHex: string;
        readonly projectionBytes: Uint8Array;
      };
      free(): void;
    }

    interface SyncRuntimeFactoryLike {
      create(ids: RuntimeIds): SyncRuntimeLike;
      fromSnapshot(snapshot: Uint8Array, actorIdHex: string): SyncRuntimeLike;
    }

    const observerActor = idHex(0xfa);

    const verifySyncRuntimeState = (
      rt: SyncRuntimeLike,
      family: CatalogParityFamily,
      ctx: string,
    ): void => {
      assert.equal(rt.stateHashHex(), family.kernel_state_hash, `${ctx} stateHashHex`);
      const snap = rt.snapshot();
      assert.equal(bytesHex(snap.canonicalStateBytes), family.canonical_state_hex, `${ctx} canonical_state_hex`);
      assert.equal(snap.kernelStateHashHex, family.kernel_state_hash, `${ctx} kernel_state_hash`);
      assert.equal(bytesHex(snap.snapshotBlobBytes), family.snapshot_blob_hex, `${ctx} snapshot_blob_hex`);
      assert.equal(snap.snapshotBlobHashHex, family.snapshot_blob_hash, `${ctx} snapshot_blob_hash`);

      for (const rd of family.reads) {
        const queryBytes = hexBytes(rd.query_cbor_hex);
        const viewBytes = rt.readBytes(queryBytes);
        assert.equal(bytesHex(viewBytes), rd.view_cbor_hex, `${ctx}:read:${rd.id}`);
        verifyTypedReadDecode(queryBytes, viewBytes, `${ctx}:read:${rd.id}`);
      }

      for (const tp of family.table_projections ?? []) {
        const proj = rt.tableProjection(tp.component_id_hex);
        assert.equal(proj.componentIdHex, tp.component_id_hex, `${ctx}:tableProj:id`);
        assert.equal(bytesHex(proj.projectionBytes), tp.projection_cbor_hex, `${ctx}:tableProj:cbor`);
      }

      for (const cp of family.chart_projections ?? []) {
        const proj = rt.chartProjection(cp.component_id_hex);
        assert.equal(proj.componentIdHex, cp.component_id_hex, `${ctx}:chartProj:id`);
        assert.equal(bytesHex(proj.projectionBytes), cp.projection_cbor_hex, `${ctx}:chartProj:cbor`);
      }

      for (const cpe of family.chart_projection_errors ?? []) {
        assert.throws(
          () => rt.chartProjection(cpe.component_id_hex),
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

    const verifySynchronousFactory = (label: string, factory: SyncRuntimeFactoryLike): number => {
      let totalPermutations = 0;
      for (const family of goldens.families) {
        const changeBytesList = family.changes.map((ch) => {
          const bytes = hexBytes(ch.canonical_cbor_hex);
          assert.equal(
            computeChangeIdHex(bytes),
            ch.change_id,
            `${label}:${family.id}:${ch.id} change_id`,
          );
          return bytes;
        });

        const perms = permutationsOfIndices(changeBytesList.length);
        let sawPending = false;
        for (let pIdx = 0; pIdx < perms.length; pIdx += 1) {
          const order = perms[pIdx]!;
          const rt = factory.create({
            documentIdHex: family.document_id_hex,
            scopeIdHex: family.scope_id_hex,
            actorIdHex: observerActor,
          });
          try {
            let lastPending = -1;
            for (const idx of order) {
              const applied = rt.applyChange(changeBytesList[idx]!);
              if (applied.pendingChanges > 0) {
                sawPending = true;
              }
              lastPending = applied.pendingChanges;
            }
            assert.equal(lastPending, 0, `${label}:${family.id}:perm-${pIdx} pendingChanges`);
            assert.equal(
              rt.stateHashHex(),
              family.kernel_state_hash,
              `${label}:${family.id}:perm-${pIdx} stateHashHex`,
            );
            if (pIdx === 0 || pIdx === perms.length - 1) {
              verifySyncRuntimeState(rt, family, `${label}:${family.id}:perm-${pIdx}`);
            }
          } finally {
            rt.free();
          }
          totalPermutations += 1;
        }
        assert.equal(
          sawPending,
          true,
          `${label}:${family.id} must buffer pending changes on out-of-order permutations`,
        );

        // Batched applyChanges (forward and reversed)
        for (const [batchLabel, list] of [
          ["batch-fwd", changeBytesList],
          ["batch-rev", [...changeBytesList].reverse()],
        ] as const) {
          const rt = factory.create({
            documentIdHex: family.document_id_hex,
            scopeIdHex: family.scope_id_hex,
            actorIdHex: observerActor,
          });
          try {
            const applied = rt.applyChanges(list);
            assert.equal(applied.pendingChanges, 0, `${label}:${family.id}:${batchLabel} pending`);
            assert.equal(
              applied.stateHashHex,
              family.kernel_state_hash,
              `${label}:${family.id}:${batchLabel} hash`,
            );
            verifySyncRuntimeState(rt, family, `${label}:${family.id}:${batchLabel}`);
          } finally {
            rt.free();
          }
        }

        // Snapshot restore
        const restored = factory.fromSnapshot(hexBytes(family.snapshot_blob_hex), observerActor);
        try {
          verifySyncRuntimeState(restored, family, `${label}:${family.id}:fromSnapshot`);
        } finally {
          restored.free();
        }
      }
      return totalPermutations;
    };

    // 1. Node ArcaRuntime — all 51 families x 648 N! permutations
    assert.equal(verifySynchronousFactory("node", ArcaRuntime), 648);

    // 2. Browser ESM bundle — all 51 families x 648 N! permutations
    const wasmBytes = readFileSync(
      join(__dirname, "../dist/collab_wasm_bg.wasm"),
    );
    const browserBundlePath = join(__dirname, "../dist/browser.bundle.mjs");
    const browserExports = (await (new Function("u", "return import(u);") as (
      u: string,
    ) => Promise<{
      ArcaWebRuntimeHost: typeof ArcaWebRuntimeHost;
      bundledWebWasmBindings: WasmWebModuleBindings;
    }>)(pathToFileURL(browserBundlePath).href));
    const webHost = new browserExports.ArcaWebRuntimeHost(
      browserExports.bundledWebWasmBindings,
    );
    webHost.initSync(wasmBytes);
    assert.equal(verifySynchronousFactory("browser-bundle", webHost), 648);

    // 3. Web Worker client — single reused worker across all 51 families
    const worker = new ArcaWorkerRuntimeClient();
    try {
      await worker.initSync(wasmBytes);
      for (const family of goldens.families) {
        const changeBytesList = family.changes.map((ch) => hexBytes(ch.canonical_cbor_hex));
        const reversed = [...changeBytesList].reverse();

        // Reversed out-of-order applyChange
        const revHandle = `cp-rev-${family.id}`;
        await worker.create(revHandle, {
          documentIdHex: family.document_id_hex,
          scopeIdHex: family.scope_id_hex,
          actorIdHex: observerActor,
        });
        try {
          let sawPending = false;
          let lastPending = -1;
          for (const chBytes of reversed) {
            const applied = await worker.applyChange(revHandle, chBytes);
            if (applied.pendingChanges > 0) {
              sawPending = true;
            }
            lastPending = applied.pendingChanges;
          }
          assert.equal(sawPending, true, `worker:${family.id} reversed sawPending`);
          assert.equal(lastPending, 0, `worker:${family.id} reversed pending`);
          assert.equal(
            await worker.stateHashHex(revHandle),
            family.kernel_state_hash,
            `worker:${family.id} reversed stateHashHex`,
          );
        } finally {
          await worker.freeRuntime(revHandle, { evictHandle: true });
        }

        // Batched applyChanges + reads + projections + chart_projection_errors
        const batchHandle = `cp-batch-${family.id}`;
        await worker.create(batchHandle, {
          documentIdHex: family.document_id_hex,
          scopeIdHex: family.scope_id_hex,
          actorIdHex: observerActor,
        });
        try {
          const applied = await worker.applyChanges(batchHandle, reversed);
          assert.equal(applied.pendingChanges, 0, `worker:${family.id} batch pending`);
          assert.equal(
            applied.stateHashHex,
            family.kernel_state_hash,
            `worker:${family.id} batch stateHashHex`,
          );

          for (const rd of family.reads) {
            const queryBytes = hexBytes(rd.query_cbor_hex);
            const viewBytes = await worker.readBytes(batchHandle, queryBytes);
            assert.equal(bytesHex(viewBytes), rd.view_cbor_hex, `worker:${family.id}:read:${rd.id}`);
            verifyTypedReadDecode(queryBytes, viewBytes, `worker:${family.id}:read:${rd.id}`);
          }

          for (const tp of family.table_projections ?? []) {
            const proj = await worker.tableProjection(batchHandle, tp.component_id_hex);
            assert.equal(proj.componentIdHex, tp.component_id_hex);
            assert.equal(bytesHex(proj.projectionBytes), tp.projection_cbor_hex);
          }

          for (const cp of family.chart_projections ?? []) {
            const proj = await worker.chartProjection(batchHandle, cp.component_id_hex);
            assert.equal(proj.componentIdHex, cp.component_id_hex);
            assert.equal(bytesHex(proj.projectionBytes), cp.projection_cbor_hex);
          }

          for (const cpe of family.chart_projection_errors ?? []) {
            await assert.rejects(
              () => worker.chartProjection(batchHandle, cpe.component_id_hex),
              (err: unknown) =>
                isArcaError(err) &&
                err.code === cpe.expected_error &&
                err.code === "InvalidRange" &&
                err.status === 8 &&
                err.subcode === 0,
              `worker:${family.id}:chartProjErr:${cpe.component_id_hex}`,
            );
          }
        } finally {
          await worker.freeRuntime(batchHandle, { evictHandle: true });
        }

        // fromSnapshot restore + full snapshot byte/hash round-trip + reads 1..=8
        const snapHandle = `cp-snap-${family.id}`;
        await worker.fromSnapshot(snapHandle, hexBytes(family.snapshot_blob_hex), observerActor);
        try {
          assert.equal(
            await worker.stateHashHex(snapHandle),
            family.kernel_state_hash,
            `worker:${family.id} fromSnapshot stateHashHex`,
          );
          const snap = await worker.snapshot(snapHandle);
          assert.equal(
            bytesHex(snap.canonicalStateBytes),
            family.canonical_state_hex,
            `worker:${family.id} fromSnapshot canonicalStateBytes`,
          );
          assert.equal(
            bytesHex(snap.snapshotBlobBytes),
            family.snapshot_blob_hex,
            `worker:${family.id} fromSnapshot snapshotBlobBytes`,
          );
          assert.equal(
            snap.snapshotBlobHashHex,
            family.snapshot_blob_hash,
            `worker:${family.id} fromSnapshot snapshotBlobHashHex`,
          );
          assert.equal(
            snap.kernelStateHashHex,
            family.kernel_state_hash,
            `worker:${family.id} fromSnapshot kernelStateHashHex`,
          );
          for (const rd of family.reads) {
            const queryBytes = hexBytes(rd.query_cbor_hex);
            const viewBytes = await worker.readBytes(snapHandle, queryBytes);
            assert.equal(
              bytesHex(viewBytes),
              rd.view_cbor_hex,
              `worker:${family.id}:fromSnapshot:read:${rd.id}`,
            );
            verifyTypedReadDecode(
              queryBytes,
              viewBytes,
              `worker:${family.id}:fromSnapshot:read:${rd.id}`,
            );
          }
        } finally {
          await worker.freeRuntime(snapHandle, { evictHandle: true });
        }
      }
    } finally {
      await worker.close();
    }
  });
});

function mintTestRoomTicketHs256(
  secret: string,
  claims: {
    readonly sub: string;
    readonly doc: string;
    readonly scope: string;
    readonly perms: readonly string[];
    readonly exp: number;
    readonly jti?: string;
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

describe("AUTH2: Room Ticket Authentication (SPEC-013)", () => {
  test("buildArcaWebSocketProtocols validates compact JWT format without echoing raw tickets", async () => {
    assert.equal(ARCANINE_WS_SUBPROTOCOL, "arcanine.v4");
    assert.equal(ARCANINE_TICKET_SUBPROTOCOL_PREFIX, "arcanine.ticket.");
    assert.equal(clientWsSubprotocol, "arcanine.v4");
    assert.equal(clientTicketPrefix, "arcanine.ticket.");

    assert.deepEqual(buildArcaWebSocketProtocols(), ["arcanine.v4"]);
    assert.deepEqual(clientBuildProtocols(), ["arcanine.v4"]);

    const sampleJwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1MSJ9.abcDEF_123-xyz";
    assert.deepEqual(buildArcaWebSocketProtocols(sampleJwt), [
      "arcanine.v4",
      `arcanine.ticket.${sampleJwt}`,
    ]);
    assert.deepEqual(clientBuildProtocols(sampleJwt), [
      "arcanine.v4",
      `arcanine.ticket.${sampleJwt}`,
    ]);

    const badTokens = [
      "",
      "not-a-jwt-secret-sentinel",
      "only.two-secret-sentinel",
      "a.b.c.d-secret-sentinel",
      "a..c-secret-sentinel",
      "eyJhbGci.eyJzdWIi.sig with space secret-sentinel",
      "eyJhbGci.eyJzdWIi.sig\nnewline-secret-sentinel",
      "eyJhbGci.eyJzdWIi.sig==padding-secret-sentinel",
      `a.b.${"x".repeat(8200)}`,
    ];

    for (const bad of badTokens) {
      let caught: unknown = null;
      try {
        buildArcaWebSocketProtocols(bad);
      } catch (err) {
        caught = err;
      }
      assert.ok(isArcaError(caught), "invalid ticket must throw ArcaError");
      assert.equal(caught.code, "InvalidRoomTicket");
      if (bad.length > 0) {
        assert.equal(
          caught.message.includes(bad),
          false,
          "error message must never echo raw ticket",
        );
        assert.equal(
          caught.message.includes("secret-sentinel"),
          false,
          "error message must never leak ticket contents",
        );
      }
    }

    assert.equal(isTransientNackCode("Forbidden"), false);
    assert.equal(isTransientNackCode("Unauthorized"), false);
    assert.equal(isTransientNackCode("TokenExpired"), false);

    // Verify both browser.bundle.mjs and WASM-free client.bundle.mjs export ticket helpers.
    const browserBundleUrl = pathToFileURL(
      join(__dirname, "../dist/browser.bundle.mjs"),
    ).href;
    const clientBundleUrl = pathToFileURL(
      join(__dirname, "../dist/client.bundle.mjs"),
    ).href;
    const browserBundleMod = (await import(browserBundleUrl)) as Record<
      string,
      unknown
    >;
    const clientBundleMod = (await import(clientBundleUrl)) as Record<
      string,
      unknown
    >;
    for (const mod of [browserBundleMod, clientBundleMod]) {
      assert.equal(mod.ARCANINE_WS_SUBPROTOCOL, "arcanine.v4");
      assert.equal(mod.ARCANINE_TICKET_SUBPROTOCOL_PREFIX, "arcanine.ticket.");
      assert.equal(typeof mod.buildArcaWebSocketProtocols, "function");
    }
    const clientBundleSrc = readFileSync(
      join(__dirname, "../dist/client.bundle.mjs"),
      "utf8",
    );
    assert.equal(
      /WebAssembly|collab_wasm|WasmRuntime|require\s*\(|['"]node:/.test(
        clientBundleSrc,
      ),
      false,
      "client.bundle.mjs must stay 100% WASM-free and Node-free",
    );
  });

  test("live arcanine-relay --require-auth E2E: missing ticket, valid sync, wrong doc, read-only, and async refresher", async () => {
    const docHex = "aa".repeat(16);
    const scopeHex = "bb".repeat(16);
    const wrongDocHex = "cc".repeat(16);
    const secret = "arcanine-auth2-ts-live-test-secret-key-at-least-32-bytes!";
    const nowSec = Math.floor(Date.now() / 1000);

    const relay = await startLiveRelayServer(
      docHex,
      scopeHex,
      [
        "--require-auth",
        "--auth-hs256-secret-env",
        "ARCANINE_TEST_HS256_SECRET",
        "--auth-clock-skew-secs",
        "0",
      ],
      { ARCANINE_TEST_HS256_SECRET: secret },
    );

    const docA = ArcaDocumentSession.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: "01".repeat(16),
    });
    const docB = ArcaDocumentSession.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: "02".repeat(16),
    });
    const docRo = ArcaDocumentSession.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: "03".repeat(16),
    });
    const docWrong = ArcaDocumentSession.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: "04".repeat(16),
    });
    const docRefresh = ArcaDocumentSession.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: "05".repeat(16),
    });

    const rwTicket = mintTestRoomTicketHs256(secret, {
      sub: "user-rw",
      doc: docHex,
      scope: scopeHex,
      perms: ["read", "write", "presence"],
      exp: nowSec + 300,
    });
    const roTicket = mintTestRoomTicketHs256(secret, {
      sub: "user-ro",
      doc: docHex,
      scope: scopeHex,
      perms: ["read"],
      exp: nowSec + 300,
    });
    const wrongDocTicket = mintTestRoomTicketHs256(secret, {
      sub: "user-wrong-doc",
      doc: wrongDocHex,
      scope: scopeHex,
      perms: ["read", "write"],
      exp: nowSec + 300,
    });

    let syncNoAuth: ArcaRelaySyncSession | null = null;
    let thinNoAuth: ArcaThinClient | null = null;
    let syncA: ArcaRelaySyncSession | null = null;
    let syncB: ArcaRelaySyncSession | null = null;
    let thinRw: ArcaThinClient | null = null;
    let syncWrong: ArcaRelaySyncSession | null = null;
    let thinWrong: ArcaThinClient | null = null;
    let syncRo: ArcaRelaySyncSession | null = null;
    let thinRo: ArcaThinClient | null = null;
    let syncRefresh: ArcaRelaySyncSession | null = null;
    let syncStaticExpired: ArcaRelaySyncSession | null = null;

    try {
      // 1. Missing ticket -> connect rejected cleanly on both ArcaRelaySyncSession & ArcaThinClient.
      syncNoAuth = new ArcaRelaySyncSession({
        sessionIdHex: "10".repeat(16),
        document: docA,
      });
      await assert.rejects(() => syncNoAuth!.connect(relay.url));
      assert.equal(syncNoAuth.getSnapshot().status, "failed");

      thinNoAuth = new ArcaThinClient({
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
      });
      await assert.rejects(() => thinNoAuth!.connect(relay.url));
      assert.equal(thinNoAuth.getSnapshot().status, "failed");

      // 2. Valid read+write ticket via ArcaRelaySyncSession & ArcaThinClient -> connects & converges!
      syncA = new ArcaRelaySyncSession({
        sessionIdHex: "11".repeat(16),
        document: docA,
        ticket: rwTicket,
      });
      syncB = new ArcaRelaySyncSession({
        sessionIdHex: "12".repeat(16),
        document: docB,
        ticket: rwTicket,
      });
      await syncA.connect(relay.url);
      await syncB.connect(relay.url);

      const textIdHex = docA.createRootText().created[0]!.idHex;
      docA.insertText(textIdHex, 0, "hello authenticated relay");

      await waitForCondition(
        () =>
          docB.stateHashHex() === docA.stateHashHex() &&
          docB.visibleText(textIdHex) === "hello authenticated relay",
        5000,
        "replica B converges with authenticated replica A",
      );

      thinRw = new ArcaThinClient({
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        ticket: rwTicket,
      });
      const thinSnap = await thinRw.connect(relay.url);
      assert.equal(thinSnap.status, "connected");
      assert.equal(thinSnap.stateHashHex, docA.stateHashHex());
      const thinText = await thinRw.readText(textIdHex);
      assert.equal(thinText.visible, "hello authenticated relay");
      const thinWrite = await thinRw.executeStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: thinText.visible.length,
        text: " + thin",
      });
      assert.ok(thinWrite.changeIdHex !== null);

      await waitForCondition(
        () => docA.visibleText(textIdHex) === "hello authenticated relay + thin",
        5000,
        "replica A receives thin client authenticated edit",
      );

      // 3. Wrong-document ticket -> rejected with Forbidden (terminal, no blind reconnect loop).
      let wrongDocSocketCalls = 0;
      syncWrong = new ArcaRelaySyncSession({
        sessionIdHex: "13".repeat(16),
        document: docWrong,
        ticket: wrongDocTicket,
        webSocketFactory: (url, protocols) => {
          wrongDocSocketCalls += 1;
          return defaultWebSocketFactory(url, protocols);
        },
      });
      await assert.rejects(
        () => syncWrong!.connect(relay.url),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(syncWrong.getSnapshot().status, "failed");
      assert.equal(syncWrong.getSnapshot().lastTerminalNack?.code, "Forbidden");
      assert.equal(
        syncWrong.getSnapshot().lastError?.includes(wrongDocTicket) ?? false,
        false,
        "lastError must never leak raw JWT",
      );
      assert.equal(wrongDocSocketCalls, 1);

      thinWrong = new ArcaThinClient({
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        ticket: wrongDocTicket,
      });
      await assert.rejects(
        () => thinWrong!.connect(relay.url),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(thinWrong.getSnapshot().status, "failed");

      // 4. Read-only ticket -> reads succeed, writes rejected with Forbidden.
      thinRo = new ArcaThinClient({
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        ticket: roTicket,
      });
      await thinRo.connect(relay.url);
      const roRead = await thinRo.readText(textIdHex);
      assert.equal(roRead.visible, "hello authenticated relay + thin");
      await assert.rejects(
        () =>
          thinRo!.executeStep({
            kind: "insertText",
            textIdHex,
            scalarIndex: 0,
            text: "blocked",
          }),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );

      let roSocketCalls = 0;
      syncRo = new ArcaRelaySyncSession({
        sessionIdHex: "14".repeat(16),
        document: docRo,
        ticket: roTicket,
        webSocketFactory: (url, protocols) => {
          roSocketCalls += 1;
          return defaultWebSocketFactory(url, protocols);
        },
      });
      await syncRo.connect(relay.url);
      assert.equal(
        docRo.visibleText(textIdHex),
        "hello authenticated relay + thin",
      );
      docRo.insertText(textIdHex, 0, "unauthorized-write");
      await waitForCondition(
        () =>
          syncRo!.getSnapshot().status === "failed" &&
          syncRo!.getSnapshot().lastTerminalNack?.code === "Forbidden",
        5000,
        "read-only ArcaRelaySyncSession fails terminally on write with Forbidden",
      );
      assert.equal(roSocketCalls, 1, "Forbidden must not trigger reconnect loop");

      // 5. Dynamic async ticket refresher: initial short-lived ticket expires mid-session,
      //    relay Nacks ChangeBatch with TokenExpired -> ArcaRelaySyncSession automatically
      //    invokes the async ticket provider, reconnects, and flushes the queued write!
      let refreshCalls = 0;
      const ticketProvider: ArcaRoomTicketProvider = async () => {
        refreshCalls += 1;
        const t = Math.floor(Date.now() / 1000);
        return mintTestRoomTicketHs256(secret, {
          sub: "user-refresh",
          doc: docHex,
          scope: scopeHex,
          perms: ["read", "write"],
          // First ticket expires in 1s; refreshed ticket lasts 300s.
          exp: refreshCalls === 1 ? t + 1 : t + 300,
          jti: `refresh-${refreshCalls}`,
        });
      };

      syncRefresh = new ArcaRelaySyncSession({
        sessionIdHex: "15".repeat(16),
        document: docRefresh,
        ticket: ticketProvider,
      });
      await syncRefresh.connect(relay.url);
      assert.equal(refreshCalls, 1);

      // Wait until the 1-second ticket has strictly elapsed (clock_skew = 0).
      await new Promise((r) => setTimeout(r, 2100));

      // Commit a change while the first ticket is expired -> relay sends Nack("TokenExpired")
      // -> session automatically calls ticketProvider() a second time, reconnects, and delivers!
      const beforeRefreshLen = docRefresh.visibleText(textIdHex).length;
      docRefresh.insertText(textIdHex, beforeRefreshLen, " [refreshed]");

      await waitForCondition(
        () =>
          refreshCalls >= 2 &&
          docA.visibleText(textIdHex) ===
            "hello authenticated relay + thin [refreshed]",
        5000,
        "dynamic ticket provider refreshed on TokenExpired and converged",
      );
      assert.equal(refreshCalls, 2);

      // Static short-lived ticket must NOT blind-loop when TokenExpired occurs!
      const docStaticExp = ArcaDocumentSession.create({
        documentIdHex: docHex,
        scopeIdHex: scopeHex,
        actorIdHex: "06".repeat(16),
      });
      let staticExpSocketCalls = 0;
      const staticShortTicket = mintTestRoomTicketHs256(secret, {
        sub: "user-static-exp",
        doc: docHex,
        scope: scopeHex,
        perms: ["read", "write"],
        exp: Math.floor(Date.now() / 1000) + 1,
      });
      try {
        syncStaticExpired = new ArcaRelaySyncSession({
          sessionIdHex: "16".repeat(16),
          document: docStaticExp,
          ticket: staticShortTicket,
          webSocketFactory: (url, protocols) => {
            staticExpSocketCalls += 1;
            return defaultWebSocketFactory(url, protocols);
          },
        });
        await syncStaticExpired.connect(relay.url);
        await new Promise((r) => setTimeout(r, 2100));
        docStaticExp.insertText(textIdHex, 0, "x");
        await waitForCondition(
          () =>
            syncStaticExpired!.getSnapshot().status === "failed" &&
            syncStaticExpired!.getSnapshot().lastTerminalNack?.code ===
              "TokenExpired",
          5000,
          "static expired ticket fails terminally without reconnect loop",
        );
        assert.equal(staticExpSocketCalls, 1);
      } finally {
        syncStaticExpired?.dispose();
        docStaticExp.free();
      }
    } finally {
      syncNoAuth?.dispose();
      thinNoAuth?.disconnect();
      syncA?.dispose();
      syncB?.dispose();
      thinRw?.disconnect();
      syncWrong?.dispose();
      thinWrong?.disconnect();
      syncRo?.dispose();
      thinRo?.disconnect();
      syncRefresh?.dispose();
      docA.free();
      docB.free();
      docRo.free();
      docWrong.free();
      docRefresh.free();
      await relay.close();
    }
  });

  test("B2: ArcaRelaySyncSession bounds repeated ServerHello -> ChangeBatch -> TokenExpired refresh loops and only resets counter on Ack", async () => {
    const docHex = "c1".repeat(16);
    const scopeHex = "d2".repeat(16);
    const actorHex = "e3".repeat(16);
    const sessionHex = "f4".repeat(16);
    const doc = ArcaDocumentSession.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: actorHex,
    });
    const textIdHex = doc.createRootText().created[0]!.idHex;
    // Drain initial creation change so handshake state hash matches doc.stateHashHex()
    doc.drainOutboundChanges();

    const maxRefresh = 3;
    let ticketCalls = 0;
    let socketCalls = 0;

    const fakeFactory = (_url: string, _protocols?: string | readonly string[]) => {
      socketCalls += 1;
      const listeners = new Map<string, Set<(ev: unknown) => void>>();
      const emit = (type: string, ev: unknown) => {
        for (const fn of listeners.get(type) ?? []) {
          fn(ev);
        }
      };
      const ws = {
        readyState: 0,
        binaryType: "arraybuffer",
        addEventListener(type: string, fn: (ev: unknown) => void) {
          if (!listeners.has(type)) {
            listeners.set(type, new Set());
          }
          listeners.get(type)!.add(fn);
        },
        removeEventListener(type: string, fn: (ev: unknown) => void) {
          listeners.get(type)?.delete(fn);
        },
        send(raw: Uint8Array | ArrayBuffer) {
          const bytes =
            raw instanceof Uint8Array ? raw : new Uint8Array(raw);
          const frame = decodeWireFrame(bytes);
          if (frame.payload.kind === "clientHello") {
            const reply: ArcaWireFrame = {
              protocolVersion: WIRE_PROTOCOL_VERSION,
              frameType: ArcaWireFrameType.ServerHello,
              sessionIdHex: frame.sessionIdHex,
              documentIdHex: frame.documentIdHex,
              scopeIdHex: frame.scopeIdHex,
              requestId: frame.requestId,
              payload: {
                kind: "serverHello",
                maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
                presence: true,
                changeBodyVersion: CHANGE_BODY_VERSION,
                canonicalStateEpoch: CANONICAL_STATE_EPOCH,
                snapshotBlobVersion: SNAPSHOT_BLOB_VERSION,
                stateHashHex: doc.stateHashHex(),
                officialRegistrySha256Hex:
                  frame.payload.officialRegistrySha256Hex,
                stateProfiles: frame.payload.stateProfiles,
              },
              checksum: null,
            };
            queueMicrotask(() => {
              if (ws.readyState === 1) {
                emit("message", { data: encodeWireFrame(reply) });
              }
            });
          } else if (frame.payload.kind === "changeBatch") {
            const nack: ArcaWireFrame = {
              protocolVersion: WIRE_PROTOCOL_VERSION,
              frameType: ArcaWireFrameType.Nack,
              sessionIdHex: frame.sessionIdHex,
              documentIdHex: frame.documentIdHex,
              scopeIdHex: frame.scopeIdHex,
              requestId: frame.requestId,
              payload: {
                kind: "nack",
                code: "TokenExpired",
                diagnostic: "room ticket has expired",
                artifact: null,
                offeredVersions: [],
                supportedVersions: [],
                requiredStateProfiles: [],
                requiredOfficialRegistrySha256Hex: null,
              },
              checksum: null,
            };
            queueMicrotask(() => {
              if (ws.readyState === 1) {
                emit("message", { data: encodeWireFrame(nack) });
              }
            });
          }
        },
        close() {
          if (ws.readyState === 3) {
            return;
          }
          ws.readyState = 3;
          queueMicrotask(() => emit("close", { code: 1000, reason: "closed" }));
        },
      };
      // Safety breaker so an unbounded loop fails the assertion fast instead of hanging forever.
      if (socketCalls <= 8) {
        queueMicrotask(() => {
          if (ws.readyState === 0) {
            ws.readyState = 1;
            emit("open", {});
          }
        });
      }
      return ws;
    };

    const sync = new ArcaRelaySyncSession({
      sessionIdHex: sessionHex,
      document: doc,
      maxTokenRefreshAttempts: maxRefresh,
      webSocketFactory: fakeFactory,
      ticket: async () => {
        ticketCalls += 1;
        return `aaa.bbb.ccc${ticketCalls}`;
      },
    });

    try {
      await sync.connect("ws://127.0.0.1:9/fake-b2");
      doc.insertText(textIdHex, 0, "hello");

      await waitForCondition(
        () =>
          sync.getSnapshot().status === "failed" || socketCalls > maxRefresh + 2,
        5000,
        "session stops cleanly after maxTokenRefreshAttempts",
      );

      assert.equal(
        sync.getSnapshot().status,
        "failed",
        "session must transition to failed after exhausting maxTokenRefreshAttempts",
      );
      assert.equal(
        sync.getSnapshot().lastTerminalNack?.code,
        "TokenExpired",
      );
      assert.equal(
        ticketCalls,
        1 + maxRefresh,
        `expected exactly 1 initial + ${maxRefresh} refresh ticket calls, got ${ticketCalls}`,
      );
      assert.equal(
        socketCalls,
        1 + maxRefresh,
        `expected exactly ${1 + maxRefresh} socket opens, got ${socketCalls}`,
      );
    } finally {
      sync.dispose();
      doc.free();
    }
  });
});

describe("WASM scalarIndex boundary validation (0..=0xFFFF_FFFF integer)", () => {
  const INVALID_SCALAR_INDICES: readonly number[] = [
    -1,
    1.5,
    Number.NaN,
    Number.POSITIVE_INFINITY,
    Number.NEGATIVE_INFINITY,
    0x1_0000_0000,
  ];

  test("ArcaRuntime direct methods, Command builders, and host command builders reject invalid scalarIndex values with RangeError", () => {
    const runtime = ArcaRuntime.create({
      documentIdHex: idHex(0xa1),
      scopeIdHex: idHex(0xa2),
      actorIdHex: idHex(0xa3),
    });

    try {
      const created = runtime.createRootText();
      const textIdHex = created.created[0]!.idHex;
      runtime.insertText(textIdHex, 0, "Hello world");
      const beforeText = runtime.visibleText(textIdHex);
      const beforeHash = runtime.stateHashHex();

      for (const bad of INVALID_SCALAR_INDICES) {
        assert.throws(() => runtime.insertText(textIdHex, bad, "X"), RangeError);
        assert.throws(() => runtime.deleteText(textIdHex, bad, 1), RangeError);
        assert.throws(() => runtime.deleteText(textIdHex, 0, bad), RangeError);
        assert.throws(
          () => runtime.setMark(textIdHex, bad, 1, "core.bold", true, "Fixed"),
          RangeError,
        );
        assert.throws(
          () => runtime.setMark(textIdHex, 0, bad, "core.bold", true, "Fixed"),
          RangeError,
        );
        assert.throws(
          () =>
            runtime.setMark(
              textIdHex,
              bad,
              1,
              "core.heading-level",
              2,
              "Fixed",
            ),
          RangeError,
        );
        assert.throws(
          () =>
            runtime.setMark(
              textIdHex,
              bad,
              1,
              "core.link",
              "https://example.com",
              "Fixed",
            ),
          RangeError,
        );
        assert.throws(
          () =>
            runtime.setMark(
              textIdHex,
              bad,
              1,
              "core.bold",
              Cbor.bool(true),
              "Fixed",
            ),
          RangeError,
        );
        assert.throws(
          () => runtime.clearMark(textIdHex, bad, 1, "core.bold", "Fixed"),
          RangeError,
        );
        assert.throws(
          () => runtime.clearMark(textIdHex, 0, bad, "core.bold", "Fixed"),
          RangeError,
        );
        assert.throws(
          () => runtime.createTextComment(textIdHex, bad, 1, "note", "alice"),
          RangeError,
        );
        assert.throws(
          () => runtime.createTextComment(textIdHex, 0, bad, "note", "alice"),
          RangeError,
        );
        assert.throws(
          () => runtime.createComment(textIdHex, bad, 1, "note", "alice"),
          RangeError,
        );
        assert.throws(
          () => runtime.createComment(textIdHex, 0, bad, "note", "alice"),
          RangeError,
        );
        assert.throws(
          () =>
            runtime.insertInline(
              textIdHex,
              bad,
              "core.date",
              dateValue("2026-12-03"),
            ),
          RangeError,
        );
        assert.throws(
          () => runtime.insertMention(textIdHex, bad, "user:1"),
          RangeError,
        );
        assert.throws(
          () => runtime.insertDate(textIdHex, bad, "2026-12-03"),
          RangeError,
        );
        assert.throws(
          () => runtime.insertInlineEquation(textIdHex, bad, "x^2"),
          RangeError,
        );
        assert.throws(
          () => runtime.insertFootnoteReference(textIdHex, bad, "fn1"),
          RangeError,
        );
        assert.throws(
          () => runtime.anchorAt(textIdHex, bad, "BeforeConcurrent"),
          RangeError,
        );

        // Command builders via transact()
        const badCommands: readonly RuntimeCommandSpec[] = [
          { kind: "insertText", textIdHex, scalarIndex: bad, text: "X" },
          { kind: "deleteText", textIdHex, startScalar: bad, endScalar: 1 },
          { kind: "deleteText", textIdHex, startScalar: 0, endScalar: bad },
          {
            kind: "setMark",
            textIdHex,
            startScalar: bad,
            endScalar: 1,
            key: "core.bold",
            value: true,
            boundaryMode: "Fixed",
          },
          {
            kind: "setMark",
            textIdHex,
            startScalar: 0,
            endScalar: bad,
            key: "core.bold",
            value: Cbor.bool(true),
            boundaryMode: "Fixed",
          },
          {
            kind: "clearMark",
            textIdHex,
            startScalar: bad,
            endScalar: 1,
            key: "core.bold",
            boundaryMode: "Fixed",
          },
          {
            kind: "clearMark",
            textIdHex,
            startScalar: 0,
            endScalar: bad,
            key: "core.bold",
            boundaryMode: "Fixed",
          },
          {
            kind: "createTextComment",
            textIdHex,
            startScalar: bad,
            endScalar: 1,
            body: "note",
            createdBy: "alice",
          },
          {
            kind: "createTextComment",
            textIdHex,
            startScalar: 0,
            endScalar: bad,
            body: "note",
            createdBy: "alice",
          },
          {
            kind: "insertInline",
            textIdHex,
            scalarIndex: bad,
            inlineKind: "core.date",
            value: dateValue("2026-12-03"),
          },
        ];

        for (const cmd of badCommands) {
          assert.throws(() => runtime.transact(true, [cmd]), RangeError);
        }

        // Open transaction executeCommand() must also reject before touching WASM
        const tx = runtime.beginTransaction(true);
        try {
          for (const cmd of badCommands) {
            assert.throws(() => runtime.executeCommand(tx, cmd), RangeError);
          }
        } finally {
          runtime.abortTransaction(tx);
        }

        // Host command builders
        assert.throws(
          () =>
            encodeHostStep({
              kind: "insertText",
              textIdHex,
              scalarIndex: bad,
              text: "X",
            }),
          RangeError,
        );
        assert.throws(
          () =>
            encodeHostStep({
              kind: "deleteText",
              textIdHex,
              startScalar: bad,
              endScalar: 1,
            }),
          RangeError,
        );
        assert.throws(
          () =>
            encodeHostStep({
              kind: "deleteText",
              textIdHex,
              startScalar: 0,
              endScalar: bad,
            }),
          RangeError,
        );
        assert.throws(
          () =>
            encodeHostStep({
              kind: "setMark",
              textIdHex,
              startScalar: bad,
              endScalar: 1,
              key: "core.bold",
              value: Cbor.bool(true),
              boundaryMode: "Fixed",
            }),
          RangeError,
        );
        assert.throws(
          () =>
            encodeHostStep({
              kind: "clearMark",
              textIdHex,
              startScalar: 0,
              endScalar: bad,
              key: "core.bold",
              boundaryMode: "Fixed",
            }),
          RangeError,
        );
        assert.throws(
          () =>
            encodeHostStep({
              kind: "createComment",
              textIdHex,
              startScalar: bad,
              endScalar: 1,
              body: "note",
              createdBy: "alice",
              quotedContext: null,
            }),
          RangeError,
        );
        assert.throws(
          () =>
            encodeHostStep({
              kind: "insertInline",
              textIdHex,
              scalarIndex: bad,
              inlineKind: "core.date",
              value: dateValue("2026-12-03"),
            }),
          RangeError,
        );
        assert.throws(
          () =>
            encodeHostTransaction([
              { kind: "insertText", textIdHex, scalarIndex: bad, text: "X" },
            ]),
          RangeError,
        );
        assert.throws(
          () =>
            insertInlineStep(
              textIdHex,
              bad,
              "core.date",
              dateValue("2026-12-03"),
            ),
          RangeError,
        );
      }

      // Max uint32 (0xFFFF_FFFF) passes TS validation and reaches Rust bounds check (InvalidRange, NOT silent wrap to 0)
      assert.throws(
        () => runtime.insertText(textIdHex, 0xffff_ffff, "X"),
        (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
      );

      // Runtime state must remain completely untouched after every rejected call
      assert.equal(runtime.visibleText(textIdHex), beforeText);
      assert.equal(runtime.stateHashHex(), beforeHash);
    } finally {
      runtime.free();
    }
  });

  test("ArcaDocumentSession and ArcaTextBridge reject invalid scalarIndex values instead of clamping or coercing", () => {
    const runtime = ArcaRuntime.create({
      documentIdHex: idHex(0xa4),
      scopeIdHex: idHex(0xa5),
      actorIdHex: idHex(0xa6),
    });
    const session = new ArcaDocumentSession(runtime);

    try {
      const created = session.createRootText();
      const textIdHex = created.created[0]!.idHex;
      session.insertText(textIdHex, 0, "Hello world");
      session.setTypingMark("core.bold", true, "Expanding");
      const beforeHash = session.stateHashHex();

      for (const bad of INVALID_SCALAR_INDICES) {
        assert.throws(
          () =>
            ArcaTextBridge.captureSelectionAnchors(runtime, textIdHex, {
              startScalar: bad,
              endScalar: 1,
            }),
          RangeError,
        );
        assert.throws(
          () =>
            ArcaTextBridge.captureSelectionAnchors(runtime, textIdHex, {
              startScalar: 0,
              endScalar: bad,
            }),
          RangeError,
        );
        assert.throws(
          () => session.anchorAt(textIdHex, bad, "AfterConcurrent"),
          RangeError,
        );
        assert.throws(
          () =>
            session.captureSelectionAnchors(textIdHex, {
              startScalar: bad,
              endScalar: 1,
            }),
          RangeError,
        );
        assert.throws(
          () =>
            session.setTrackedSelectionScalar(textIdHex, {
              startScalar: bad,
              endScalar: 1,
            }),
          RangeError,
        );
        assert.throws(
          () =>
            session.setTrackedSelectionScalar(textIdHex, {
              startScalar: 0,
              endScalar: bad,
            }),
          RangeError,
        );
        assert.throws(() => session.insertText(textIdHex, bad, "X"), RangeError);
        assert.throws(
          () => session.insertTextWithTypingMarks(textIdHex, bad, "X"),
          RangeError,
        );
        assert.throws(() => session.deleteText(textIdHex, bad, 1), RangeError);
        assert.throws(() => session.deleteText(textIdHex, 0, bad), RangeError);
        assert.throws(
          () => session.setMark(textIdHex, bad, 1, "core.bold", true, "Fixed"),
          RangeError,
        );
        assert.throws(
          () => session.clearMark(textIdHex, 0, bad, "core.bold", "Fixed"),
          RangeError,
        );
        assert.throws(
          () => session.createTextComment(textIdHex, bad, 1, "note", "alice"),
          RangeError,
        );
        assert.throws(
          () => session.createComment(textIdHex, 0, bad, "note", "alice"),
          RangeError,
        );
        assert.throws(
          () =>
            session.insertInline(
              textIdHex,
              bad,
              "core.date",
              dateValue("2026-12-03"),
            ),
          RangeError,
        );
      }

      // Overflowing endScalar when scalarIndex + insertedScalars > 0xFFFF_FFFF
      assert.throws(
        () => session.insertTextWithTypingMarks(textIdHex, 0xffff_ffff, "X"),
        RangeError,
      );

      // Valid inverted range continues to normalize cleanly
      session.setTrackedSelectionScalar(textIdHex, {
        startScalar: 5,
        endScalar: 2,
      });
      assert.deepEqual(session.trackedSelectionScalar(textIdHex), {
        startScalar: 2,
        endScalar: 5,
      });
      assert.equal(session.visibleText(textIdHex), "Hello world");
      assert.equal(session.stateHashHex(), beforeHash);
    } finally {
      session.free();
    }
  });

  test("ArcaWorkerRuntimeClient and ArcaBrowserWorkerClient reject invalid scalarIndex values with RangeError", async () => {
    const wasmBytes = readFileSync(WEB_WASM_BIN_PATH);
    const nodeWorker = new ArcaWorkerRuntimeClient();
    const { port1, port2 } = new MessageChannel();
    port1.start();
    port2.start();
    const detachHost = attachBrowserWorkerHost(
      {
        postMessage: (msg, transfer) =>
          transfer && transfer.length > 0
            ? port2.postMessage(msg, transfer)
            : port2.postMessage(msg),
        addEventListener: (type, listener) =>
          port2.addEventListener(type, listener as (ev: unknown) => void),
        removeEventListener: (type, listener) =>
          port2.removeEventListener(type, listener as (ev: unknown) => void),
      },
      () => importEsm(pathToFileURL(WEB_WASM_JS_PATH).href),
    );
    const browserWorker = new ArcaBrowserWorkerClient({
      postMessage: (msg, transfer) =>
        transfer && transfer.length > 0
          ? port1.postMessage(msg, transfer)
          : port1.postMessage(msg),
      addEventListener: (type, listener) =>
        port1.addEventListener(type, listener as (ev: unknown) => void),
      removeEventListener: (type, listener) =>
        port1.removeEventListener(type, listener as (ev: unknown) => void),
      terminate: () => {
        port1.close();
        port2.close();
      },
    });

    try {
      await nodeWorker.initSync(wasmBytes);
      await browserWorker.initSync(wasmBytes);

      for (const client of [nodeWorker, browserWorker]) {
        await client.create("rt-scalar", {
          documentIdHex: idHex(0xa7),
          scopeIdHex: idHex(0xa8),
          actorIdHex: idHex(0xa9),
        });
        const created = await client.executeSingle("rt-scalar", {
          kind: "createRootText",
        });
        const textIdHex = created.created[0]!.idHex;
        await client.insertText("rt-scalar", textIdHex, 0, "Hello");

        for (const bad of INVALID_SCALAR_INDICES) {
          await assert.rejects(
            () => client.insertText("rt-scalar", textIdHex, bad, "X"),
            RangeError,
          );
          await assert.rejects(
            () =>
              client.setMark(
                "rt-scalar",
                textIdHex,
                bad,
                1,
                "core.bold",
                true,
                "Fixed",
              ),
            RangeError,
          );
          await assert.rejects(
            () =>
              client.setMark(
                "rt-scalar",
                textIdHex,
                0,
                bad,
                "core.bold",
                true,
                "Fixed",
              ),
            RangeError,
          );
          await assert.rejects(
            () =>
              client.anchorAt("rt-scalar", textIdHex, bad, "BeforeConcurrent"),
            RangeError,
          );
          await assert.rejects(
            () =>
              client.executeSingle("rt-scalar", {
                kind: "deleteText",
                textIdHex,
                startScalar: bad,
                endScalar: 1,
              }),
            RangeError,
          );
          await assert.rejects(
            () =>
              client.transact("rt-scalar", true, [
                { kind: "insertText", textIdHex, scalarIndex: bad, text: "X" },
              ]),
            RangeError,
          );
          const tx = await client.beginTransaction("rt-scalar", true);
          try {
            await assert.rejects(
              () =>
                client.executeCommand("rt-scalar", tx, {
                  kind: "insertText",
                  textIdHex,
                  scalarIndex: bad,
                  text: "X",
                }),
              RangeError,
            );
          } finally {
            await client.abortTransaction("rt-scalar", tx);
          }
        }

        assert.equal(await client.visibleText("rt-scalar", textIdHex), "Hello");
      }
    } finally {
      await nodeWorker.close();
      await browserWorker.close();
      detachHost();
      port1.close();
      port2.close();
    }
  });

  test("assertValidScalarIndex, raw createWorkerRequestDispatcher, bundle exports, and dist/ hygiene hold", async () => {
    // 1. Direct helper checks
    assert.equal(MAX_SCALAR_INDEX, 0xffff_ffff);
    assert.equal(assertValidScalarIndex(0, "offset"), 0);
    assert.equal(Object.is(assertValidScalarIndex(-0, "offset"), 0), true);
    assert.equal(assertValidScalarIndex(0xffff_ffff, "offset"), 0xffff_ffff);
    for (const bad of INVALID_SCALAR_INDICES) {
      assert.throws(() => assertValidScalarIndex(bad, "testIndex"), RangeError);
    }

    // 2. Raw worker dispatcher rejects untrusted invalid WorkerRequest payloads directly
    const wasmBytes = readFileSync(WEB_WASM_BIN_PATH);
    const webBindings = await importEsm(pathToFileURL(WEB_WASM_JS_PATH).href);
    const host = new ArcaWebRuntimeHost(webBindings);
    host.initSync(wasmBytes);
    const dispatcher = createWorkerRequestDispatcher(() => host);
    const callDispatcher = (request: Parameters<typeof dispatcher.enqueue>[0]) =>
      new Promise<Parameters<Parameters<typeof dispatcher.enqueue>[1]>[0]>(
        (resolve) => {
          dispatcher.enqueue(request, (response) => resolve(response));
        },
      );
    try {
      const created = await callDispatcher({
        id: 1,
        kind: "create",
        runtimeId: "raw-rt",
        ids: {
          documentIdHex: idHex(0xaa),
          scopeIdHex: idHex(0xab),
          actorIdHex: idHex(0xac),
        },
      });
      assert.equal(created.ok, true);
      const rootRes = await callDispatcher({
        id: 2,
        kind: "execute_single",
        runtimeId: "raw-rt",
        command: { kind: "createRootText" },
      });
      assert.equal(rootRes.ok, true);
      if (!rootRes.ok || rootRes.kind !== "commit_result") {
        throw new Error("expected commit_result");
      }
      const textIdHex = rootRes.result.created[0]!.idHex;
      for (const bad of INVALID_SCALAR_INDICES) {
        const badRes = await callDispatcher({
          id: 100,
          kind: "insert_text",
          runtimeId: "raw-rt",
          textIdHex,
          scalarIndex: bad,
          text: "X",
        });
        assert.equal(badRes.ok, false);
        if (!badRes.ok) {
          assert.ok(badRes.error instanceof RangeError);
        }
      }
    } finally {
      await callDispatcher({ id: 999, kind: "shutdown" });
    }

    // 3. Browser and thin-client bundles export assertValidScalarIndex with zero Node/WASM leakage in client bundle
    const distDir = join(__dirname, "../dist");
    const clientBundlePath = join(distDir, "client.bundle.mjs");
    const browserBundlePath = join(distDir, "browser.bundle.mjs");
    const clientMod = (await (new Function("u", "return import(u);") as (
      u: string,
    ) => Promise<Record<string, unknown>>)(pathToFileURL(clientBundlePath).href));
    const browserMod = (await (new Function("u", "return import(u);") as (
      u: string,
    ) => Promise<Record<string, unknown>>)(pathToFileURL(browserBundlePath).href));
    assert.equal(typeof clientMod.assertValidScalarIndex, "function");
    assert.equal(typeof browserMod.assertValidScalarIndex, "function");
    assert.equal(clientMod.MAX_SCALAR_INDEX, 0xffff_ffff);
    assert.equal(browserMod.MAX_SCALAR_INDEX, 0xffff_ffff);

    // 4. Production dist/ contains zero compiled *.test.* artifacts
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
      `connectors/typescript/dist/ must not contain test artifacts: ${testArtifacts.join(", ")}`,
    );
  });
});

describe("E1: Embedded executeHostCommand transactions & ArcaThinClient automatic reconnection + ticket refresh", () => {
  test("E1.1: ArcaDocumentSession.executeHostCommand stages multi-step create+attach+insert+mark+delete as one canonical ChangeBody and one atomic undoSession step", () => {
    const docA = ArcaDocumentSession.create(runtimeIds(0xf1, 0xf2, 0xf3));
    const docB = ArcaDocumentSession.create(runtimeIds(0xf1, 0xf2, 0xf4));
    const outboundChanges: Uint8Array[] = [];
    const unsubOutbound = docA.subscribeOutboundChanges((bytes) => {
      outboundChanges.push(bytes);
    });

    try {
      const initialHash = docA.stateHashHex();
      const tx = docA.beginTransaction(true);

      // Step 1: create core.paragraph component (derives componentId + owned textId)
      const createdRes = docA.executeHostCommand(
        tx,
        encodeHostStep(createParagraphStep(docA.registryKeys())),
      );
      const componentIdHex = createdRes.created.find((c) => c.kind === "component")?.idHex;
      const textIdHex = createdRes.created.find((c) => c.kind === "text")?.idHex;
      assert.ok(componentIdHex && componentIdHex.length === 32, "component identity created");
      assert.ok(textIdHex && textIdHex.length === 32, "owned text identity created");

      // Step 2: attach to scope root
      docA.executeHostCommand(
        tx,
        encodeHostStep(attachToScopeRootStep(componentIdHex, { kind: "start" }, { kind: "end" })),
      );
      // Step 3: insert text
      docA.executeHostCommand(
        tx,
        encodeHostStep({
          kind: "insertText",
          textIdHex,
          scalarIndex: 0,
          text: "Hello atomic world!",
        }),
      );
      // Step 4: set bold mark on "atomic"
      docA.executeHostCommand(
        tx,
        encodeHostStep({
          kind: "setMark",
          textIdHex,
          startScalar: 6,
          endScalar: 12,
          key: "core.bold",
          value: Cbor.bool(true),
          boundaryMode: "Expanding",
        }),
      );
      // Step 5: delete trailing "!"
      docA.executeHostCommand(
        tx,
        encodeHostStep({
          kind: "deleteText",
          textIdHex,
          startScalar: 18,
          endScalar: 19,
        }),
      );

      // Before commit: zero outbound changes emitted yet
      assert.equal(outboundChanges.length, 0);

      // Reject tag-14 batch inside executeHostCommand
      assert.throws(
        () =>
          docA.executeHostCommand(
            tx,
            encodeHostTransaction([
              { kind: "insertText", textIdHex, scalarIndex: 0, text: "x" },
            ]),
          ),
        (err: unknown) => isArcaError(err) && err.code === "Structural",
      );

      const commit = docA.commitTransaction(tx);
      assert.equal(outboundChanges.length, 1, "entire multi-step mutation commits as ONE ChangeBody");
      assert.equal(docA.pendingOutboundChangeCount(), 1);
      assert.deepEqual(docA.rootChildren(), [componentIdHex]);
      assert.equal(docA.visibleText(textIdHex), "Hello atomic world");
      const textView = docA.readText(textIdHex);
      assert.equal(textView.visible, "Hello atomic world");
      assert.equal(textView.marks.length, 1);
      assert.equal(textView.marks[0]!.key, "core.bold");
      assert.equal(textView.marks[0]!.start, 6);
      assert.equal(textView.marks[0]!.end, 12);

      // Replicate single outbound ChangeBody to docB -> bit-for-bit stateHash convergence
      const applied = docB.applyChange(commit.outboundChange);
      assert.equal(applied.acceptedChanges, 1);
      assert.equal(docB.stateHashHex(), docA.stateHashHex());
      assert.deepEqual(docB.rootChildren(), [componentIdHex]);
      assert.equal(docB.visibleText(textIdHex), "Hello atomic world");

      // Aborted transaction via executeHostCommand leaves committed state untouched
      const abortTx = docA.beginTransaction(true);
      docA.executeHostCommand(
        abortTx,
        encodeHostStep({
          kind: "insertText",
          textIdHex,
          scalarIndex: 0,
          text: "ABORTED ",
        }),
      );
      docA.abortTransaction(abortTx);
      assert.equal(docA.visibleText(textIdHex), "Hello atomic world");
      assert.equal(docA.stateHashHex(), docB.stateHashHex());

      // Single undoSession() reverts BOTH the created block and text/mark edits atomically!
      assert.equal(docA.canUndo(), true);
      const undoCommit = docA.undoSession();
      assert.ok(undoCommit !== null, "undoSession produced one inverse change");
      assert.equal(docA.canUndo(), false, "only ONE undo step existed for the whole transaction");
      assert.deepEqual(docA.rootChildren(), []);
      assert.equal(docA.visibleText(textIdHex), "");
      assert.equal(docA.readText(textIdHex).marks.length, 0);
      assert.notEqual(docA.stateHashHex(), initialHash); // tombstone/history advances hash

      // Replicate undo to docB -> bit-for-bit convergence
      docB.applyChange(undoCommit.outboundChange);
      assert.equal(docB.stateHashHex(), docA.stateHashHex());
      assert.deepEqual(docB.rootChildren(), []);

      // Single redoSession() restores block + text + marks identically!
      const redoCommit = docA.redoSession();
      assert.ok(redoCommit !== null);
      assert.deepEqual(docA.rootChildren(), [componentIdHex]);
      assert.equal(docA.visibleText(textIdHex), "Hello atomic world");
      assert.equal(docA.readText(textIdHex).marks.length, 1);
      docB.applyChange(redoCommit.outboundChange);
      assert.equal(docB.stateHashHex(), docA.stateHashHex());
    } finally {
      unsubOutbound();
      docA.free();
      docB.free();
    }
  });

  type MockReconnectListener = (event: unknown) => void;
  class MockReconnectWebSocket implements WebSocketLike {
    binaryType = "arraybuffer";
    readyState = 0;
    readonly sentFrames: ArcaWireFrame[] = [];
    readonly protocols: readonly string[];
    private readonly listeners = {
      open: new Set<MockReconnectListener>(),
      message: new Set<MockReconnectListener>(),
      error: new Set<MockReconnectListener>(),
      close: new Set<MockReconnectListener>(),
    };

    constructor(
      protocols: readonly string[] | undefined,
      private readonly onSendFrame?: (
        frame: ArcaWireFrame,
        sock: MockReconnectWebSocket,
      ) => void,
    ) {
      this.protocols = protocols ? [...protocols] : [];
    }

    addEventListener(
      type: "open" | "message" | "error" | "close",
      listener: MockReconnectListener,
    ): void {
      this.listeners[type].add(listener);
    }

    removeEventListener(
      type: "open" | "message" | "error" | "close",
      listener: MockReconnectListener,
    ): void {
      this.listeners[type].delete(listener);
    }

    send(data: Uint8Array | ArrayBuffer): void {
      const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
      const frame = decodeWireFrame(bytes);
      this.sentFrames.push(frame);
      this.onSendFrame?.(frame, this);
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
      if (this.readyState !== 0) {
        return;
      }
      this.readyState = 1;
      for (const fn of [...this.listeners.open]) {
        fn({});
      }
    }

    emitError(): void {
      for (const fn of [...this.listeners.error]) {
        fn({});
      }
    }

    deliverFrame(frame: ArcaWireFrame): void {
      const encoded = encodeWireFrame(frame);
      for (const fn of [...this.listeners.message]) {
        fn({ data: encoded });
      }
    }
  }

  function makeManualScheduler(): {
    readonly scheduler: ArcaRetryScheduler;
    readonly scheduledDelays: number[];
    readonly pendingCount: () => number;
    readonly cancelCount: () => number;
    readonly flushNext: () => boolean;
    readonly forceFireLast: () => void;
  } {
    const queue: Array<{
      readonly fn: () => void;
      cancelled: boolean;
    }> = [];
    const scheduledDelays: number[] = [];
    let cancels = 0;
    let lastEntry: { readonly fn: () => void; cancelled: boolean } | null = null;

    const scheduler: ClientRetryScheduler = (retry, delayMs) => {
      scheduledDelays.push(delayMs);
      const entry = { fn: retry, cancelled: false };
      queue.push(entry);
      lastEntry = entry;
      return () => {
        if (!entry.cancelled) {
          entry.cancelled = true;
          cancels += 1;
        }
      };
    };

    return {
      scheduler,
      scheduledDelays,
      pendingCount: () => queue.filter((e) => !e.cancelled).length,
      cancelCount: () => cancels,
      flushNext: () => {
        while (queue.length > 0) {
          const next = queue.shift()!;
          if (!next.cancelled) {
            next.cancelled = true;
            next.fn();
            return true;
          }
        }
        return false;
      },
      forceFireLast: () => {
        lastEntry?.fn();
      },
    };
  }

  function serverOpenFrame(
    documentIdHex: string,
    scopeIdHex: string,
    actorIdHex: string,
    requestId: number | null,
    stateHashHex = "11".repeat(32),
  ): ArcaWireFrame {
    return {
      protocolVersion: WIRE_PROTOCOL_VERSION,
      frameType: ArcaWireFrameType.ServerOpen,
      sessionIdHex: actorIdHex,
      documentIdHex,
      scopeIdHex,
      requestId,
      payload: {
        kind: "serverOpen",
        maxFrameBytes: DEFAULT_MAX_FRAME_BYTES,
        presence: true,
        stateHashHex,
        registryKeysBytes: encodeCborValue(Cbor.array([])),
      },
      checksum: null,
    };
  }

  function nackFrame(
    documentIdHex: string,
    scopeIdHex: string,
    sessionIdHex: string,
    requestId: number | null,
    code: string,
    diagnostic: string,
  ): ArcaWireFrame {
    return {
      protocolVersion: WIRE_PROTOCOL_VERSION,
      frameType: ArcaWireFrameType.Nack,
      sessionIdHex,
      documentIdHex,
      scopeIdHex,
      requestId,
      payload: {
        kind: "nack",
        code,
        diagnostic,
        artifact: null,
        offeredVersions: [],
        supportedVersions: [],
        requiredStateProfiles: [],
        requiredOfficialRegistrySha256Hex: null,
      },
      checksum: null,
    };
  }

  describe("routine ticket expiry", () => {
    interface TicketedClient {
      readonly connect: (url: string) => Promise<unknown>;
      readonly getSnapshot: () => { readonly status: string; readonly reconnectCount: number };
      readonly dispose: () => void;
    }
    const documentIdHex = idHex(0xf1);
    const scopeIdHex = idHex(0xf2);
    type SocketOptions = {
      readonly ticket: () => Promise<string>;
      readonly autoReconnect: true;
      readonly webSocketFactory: () => WebSocketLike;
    };
    const clients: Record<string, (options: SocketOptions) => TicketedClient> = {
      ArcaRelaySyncSession: (options) =>
        new ArcaRelaySyncSession({
          sessionIdHex: idHex(0xf3),
          document: ArcaDocumentSession.create({
            documentIdHex,
            scopeIdHex,
            actorIdHex: idHex(0xf4),
          }),
          ...options,
        }),
      ArcaThinClient: (options) => new ArcaThinClient({ documentIdHex, scopeIdHex, ...options }),
      ArcaMultiFeedClient: (options) => {
        const feed = new ArcaMultiFeedClient(options);
        return {
          connect: (url) => feed.connect(url),
          getSnapshot: () => feed.getSnapshot(),
          dispose: () => feed.disconnect(),
        };
      },
    };

    /** Connects a client to a relay that accepts every ticket; `expire` ends the current one. */
    async function openIdle(
      t: TestContext,
      create: (options: SocketOptions) => TicketedClient,
    ): Promise<{
      readonly client: TicketedClient;
      readonly tickets: () => number;
      readonly expire: () => Promise<void>;
      readonly drop: () => Promise<void>;
    }> {
      let tickets = 0;
      const sockets: MockReconnectWebSocket[] = [];
      const client = create({
        autoReconnect: true,
        ticket: async () => `hdr.payload.sig${(tickets += 1)}`,
        webSocketFactory: () => {
          const socket = new MockReconnectWebSocket([], (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              queueMicrotask(() =>
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, idHex(0xf5), frame.requestId),
                ),
              );
            } else if (frame.payload.kind === "clientHello") {
              const empty = ArcaDocumentSession.create({
                documentIdHex,
                scopeIdHex,
                actorIdHex: idHex(0xf6),
              });
              queueMicrotask(() =>
                s.deliverFrame(relayReply(frame, fakeServerHelloPayload(empty))),
              );
            }
          });
          sockets.push(socket);
          queueMicrotask(() => socket.open());
          return socket;
        },
      });
      t.mock.timers.enable({ apis: ["Date"] });
      t.after(() => client.dispose());
      await client.connect("ws://mock.routine-expiry");
      const untilSettled = async (lose: () => void): Promise<void> => {
        const reconnects = client.getSnapshot().reconnectCount;
        lose();
        await waitForCondition(
          () => {
            const { status, reconnectCount } = client.getSnapshot();
            return (status === "connected" && reconnectCount > reconnects) || status === "failed";
          },
          5000,
          "the client reconnects or gives up",
        );
      };
      return {
        client,
        tickets: () => tickets,
        expire: () =>
          untilSettled(() =>
            sockets.at(-1)!.deliverFrame(
              nackFrame(
                documentIdHex,
                scopeIdHex,
                idHex(client instanceof ArcaThinClient ? 0xf5 : 0xf3),
                null,
                "TokenExpired",
                "room ticket has expired",
              ),
            ),
          ),
        drop: () => untilSettled(() => sockets.at(-1)!.close()),
      };
    }

    for (const [name, create] of Object.entries(clients)) {
      test(`${name} stays connected while idle for as long as its tickets are renewed`, { timeout: 10_000 }, async (t) => {
        const { client, expire } = await openIdle(t, create);
        for (let renewal = 1; renewal <= 6; renewal += 1) {
          t.mock.timers.tick(241_000);
          await expire();
          assert.equal(client.getSnapshot().status, "connected", `renewal ${renewal}`);
        }
      });

      test(`${name} gives up when a relay refuses each new ticket at once, even after a long session`, { timeout: 10_000 }, async (t) => {
        const { client, tickets, expire } = await openIdle(t, create);
        t.mock.timers.tick(241_000);
        while (client.getSnapshot().status !== "failed" && tickets() < 10) {
          await expire();
        }
        assert.equal(client.getSnapshot().status, "failed");
        assert.equal(tickets(), 1 + 3);
      });

      test(`${name} renews its ticket after a long session that ends with a lost connection`, { timeout: 10_000 }, async (t) => {
        const { client, expire, drop } = await openIdle(t, create);
        for (let refusal = 0; refusal < 3; refusal += 1) {
          await expire();
        }
        t.mock.timers.tick(241_000);
        await drop();
        await expire();
        assert.equal(client.getSnapshot().status, "connected");
      });
    }
  });

  test("E1.2a: ArcaThinClient autoReconnect performs exponential backoff via retryScheduler, fetches fresh ticket, rejects in-flight requests without double-applying, and bounds maxReconnectAttempts", async () => {
    const documentIdHex = idHex(0xd1);
    const scopeIdHex = idHex(0xd2);
    const manual = makeManualScheduler();
    let ticketCalls = 0;
    let socketIndex = 0;
    const sockets: MockReconnectWebSocket[] = [];
    const seenCommandRequests: number[] = [];

    const client = new ArcaThinClient({
      documentIdHex,
      scopeIdHex,
      autoReconnect: true,
      reconnectBaseDelayMs: 50,
      reconnectMaxDelayMs: 250,
      retryScheduler: manual.scheduler,
      ticket: async () => {
        ticketCalls += 1;
        return `hdr.payload.sig${ticketCalls}`;
      },
      webSocketFactory: (_url, protocols) => {
        const idx = (socketIndex += 1);
        const actorHex = idHex(0xa0 + idx);
        const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
          if (frame.payload.kind === "clientOpen") {
            if (idx === 1 || idx === 5) {
              queueMicrotask(() => {
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, actorHex, frame.requestId),
                );
              });
            } else if (idx === 2) {
              queueMicrotask(() => s.emitError());
            } else if (idx === 3) {
              queueMicrotask(() => s.close());
            } else if (idx === 4) {
              queueMicrotask(() => {
                s.deliverFrame(
                  nackFrame(
                    documentIdHex,
                    scopeIdHex,
                    "0".repeat(32),
                    frame.requestId,
                    "ProviderUnavailable",
                    "transient storage hiccup",
                  ),
                );
              });
            }
            return;
          }
          if (frame.payload.kind === "commandRequest") {
            seenCommandRequests.push(idx);
            if (idx === 5) {
              queueMicrotask(() => {
                s.deliverFrame({
                  protocolVersion: WIRE_PROTOCOL_VERSION,
                  frameType: ArcaWireFrameType.CommandResponse,
                  sessionIdHex: actorHex,
                  documentIdHex,
                  scopeIdHex,
                  requestId: frame.requestId,
                  payload: {
                    kind: "commandResponse",
                    changeIdHex: "aa".repeat(32),
                    stateHashHex: "bb".repeat(32),
                    patchesBytes: encodeCborValue(Cbor.array([])),
                    createdBytes: encodeCborValue(Cbor.array([])),
                    canUndo: true,
                    canRedo: false,
                  },
                  checksum: null,
                });
              });
            }
          } else if (frame.payload.kind === "readRequest") {
            if (idx === 5) {
              queueMicrotask(() => {
                s.deliverFrame({
                  protocolVersion: WIRE_PROTOCOL_VERSION,
                  frameType: ArcaWireFrameType.ReadResponse,
                  sessionIdHex: actorHex,
                  documentIdHex,
                  scopeIdHex,
                  requestId: frame.requestId,
                  payload: {
                    kind: "readResponse",
                    stateHashHex: "bb".repeat(32),
                    viewBytes: encodeCborValue(Cbor.array([])),
                  },
                  checksum: null,
                });
              });
            }
          }
        });
        sockets.push(sock);
        queueMicrotask(() => sock.open());
        return sock;
      },
    });

    try {
      const initial = await client.connect("ws://mock.reconnect");
      assert.equal(initial.status, "connected");
      assert.equal(initial.reconnectCount, 0);
      assert.equal(initial.isReconnecting, false);
      assert.equal(initial.reconnectAttempt, 0);
      assert.equal(ticketCalls, 1);
      assert.deepEqual(sockets[0]!.protocols, [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}hdr.payload.sig1`,
      ]);

      // Start an in-flight command & read, then drop socket 1 unexpectedly
      const droppedCmd = client.executeStep({ kind: "createRootText" });
      const droppedRead = client.readRootTexts();
      sockets[0]!.close();

      await assert.rejects(
        droppedCmd,
        (err: unknown) => isArcaError(err) && err.code === "Disconnected",
      );
      await assert.rejects(
        droppedRead,
        (err: unknown) => isArcaError(err) && err.code === "Disconnected",
      );

      // Attempt 1 scheduled with base delay 50ms
      assert.equal(client.getSnapshot().status, "connecting");
      assert.equal(client.getSnapshot().isReconnecting, true);
      assert.equal(client.getSnapshot().reconnectAttempt, 1);
      assert.equal(client.getSnapshot().reconnectCount, 0);
      assert.deepEqual(manual.scheduledDelays, [50]);

      // Flush attempt 1 (socket 2 fails with transport error) -> schedules attempt 2 (100ms)
      assert.equal(manual.flushNext(), true);
      await waitForCondition(
        () => manual.scheduledDelays.length === 2,
        1000,
        "attempt 2 scheduled after socket 2 error",
      );
      assert.deepEqual(manual.scheduledDelays, [50, 100]);
      assert.equal(client.getSnapshot().reconnectAttempt, 2);
      assert.equal(client.getSnapshot().isReconnecting, true);

      // Flush attempt 2 (socket 3 closes before ServerOpen) -> schedules attempt 3 (200ms)
      assert.equal(manual.flushNext(), true);
      await waitForCondition(
        () => manual.scheduledDelays.length === 3,
        1000,
        "attempt 3 scheduled after socket 3 close",
      );
      assert.deepEqual(manual.scheduledDelays, [50, 100, 200]);
      assert.equal(client.getSnapshot().reconnectAttempt, 3);

      // Flush attempt 3 (socket 4 gets transient ProviderUnavailable Nack) -> schedules attempt 4 clamped to 250ms
      assert.equal(manual.flushNext(), true);
      await waitForCondition(
        () => manual.scheduledDelays.length === 4,
        1000,
        "attempt 4 scheduled with max delay cap",
      );
      assert.deepEqual(manual.scheduledDelays, [50, 100, 200, 250]);
      assert.equal(client.getSnapshot().reconnectAttempt, 4);

      // Flush attempt 4 (socket 5 completes ServerOpen!)
      assert.equal(manual.flushNext(), true);
      await waitForCondition(
        () => client.getSnapshot().status === "connected",
        1000,
        "reconnected on socket 5",
      );

      const reconnected = client.getSnapshot();
      assert.equal(reconnected.reconnectCount, 1);
      assert.equal(reconnected.isReconnecting, false);
      assert.equal(reconnected.reconnectAttempt, 0);
      assert.equal(reconnected.lastError, null);
      assert.equal(ticketCalls, 5);
      assert.deepEqual(sockets[4]!.protocols, [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}hdr.payload.sig5`,
      ]);
      // Earlier rejected command MUST NOT have been silently re-sent on socket 5!
      assert.deepEqual(seenCommandRequests, [1]);

      // Commands & reads succeed cleanly on the reconnected session
      const cmdOutcome = await client.executeStep({ kind: "createRootText" });
      assert.equal(cmdOutcome.changeIdHex, "aa".repeat(32));
      const rootTexts = await client.readRootTexts();
      assert.deepEqual(rootTexts, []);
      assert.deepEqual(seenCommandRequests, [1, 5]);
    } finally {
      client.dispose();
    }

    // Finite maxReconnectAttempts stops and transitions to "failed"
    const boundedScheduler = makeManualScheduler();
    let boundedSockets = 0;
    let firstBoundedSocket!: MockReconnectWebSocket;
    const boundedClient = new ArcaThinClient({
      documentIdHex,
      scopeIdHex,
      autoReconnect: true,
      maxReconnectAttempts: 2,
      reconnectBaseDelayMs: 25,
      reconnectMaxDelayMs: 100,
      retryScheduler: boundedScheduler.scheduler,
      webSocketFactory: (_url, protocols) => {
        const idx = (boundedSockets += 1);
        const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
          if (frame.payload.kind === "clientOpen") {
            if (idx === 1) {
              queueMicrotask(() =>
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, idHex(0xb1), frame.requestId),
                ),
              );
            } else {
              queueMicrotask(() => s.close());
            }
          }
        });
        if (idx === 1) {
          firstBoundedSocket = sock;
        }
        queueMicrotask(() => sock.open());
        return sock;
      },
    });
    try {
      await boundedClient.connect("ws://mock.bounded");
      firstBoundedSocket.close();
      assert.deepEqual(boundedScheduler.scheduledDelays, [25]);
      assert.equal(boundedScheduler.flushNext(), true);
      await waitForCondition(
        () => boundedScheduler.scheduledDelays.length === 2,
        1000,
        "2nd bounded reconnect scheduled",
      );
      assert.deepEqual(boundedScheduler.scheduledDelays, [25, 50]);
      assert.equal(boundedScheduler.flushNext(), true);
      await waitForCondition(
        () => boundedClient.getSnapshot().status === "failed",
        1000,
        "transitions to failed after exhausting maxReconnectAttempts",
      );
      assert.equal(boundedClient.getSnapshot().isReconnecting, false);
      assert.equal(boundedScheduler.pendingCount(), 0);
      assert.equal(boundedSockets, 3); // 1 initial + 2 retries
    } finally {
      boundedClient.dispose();
    }
  });

  test("E1.2b: ArcaThinClient auto-refreshes ticket on mid-session TokenExpired (fake WS + bounded loop + static ticket + live arca9-relay)", async () => {
    const documentIdHex = idHex(0xd3);
    const scopeIdHex = idHex(0xd4);

    // 1. Fake WS: default autoReconnect=false STILL refreshes on TokenExpired with function ticket provider!
    {
      let ticketCalls = 0;
      let socketCalls = 0;
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        ticket: async () => {
          ticketCalls += 1;
          return `tok.exp.v${ticketCalls}`;
        },
        webSocketFactory: (_url, protocols) => {
          const idx = (socketCalls += 1);
          const actorHex = idHex(0xc0 + idx);
          const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              queueMicrotask(() =>
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, actorHex, frame.requestId),
                ),
              );
              return;
            }
            if (frame.payload.kind === "commandRequest") {
              if (idx === 1) {
                queueMicrotask(() =>
                  s.deliverFrame(
                    nackFrame(
                      documentIdHex,
                      scopeIdHex,
                      actorHex,
                      frame.requestId,
                      "TokenExpired",
                      "room ticket has expired",
                    ),
                  ),
                );
              } else {
                queueMicrotask(() =>
                  s.deliverFrame({
                    protocolVersion: WIRE_PROTOCOL_VERSION,
                    frameType: ArcaWireFrameType.CommandResponse,
                    sessionIdHex: actorHex,
                    documentIdHex,
                    scopeIdHex,
                    requestId: frame.requestId,
                    payload: {
                      kind: "commandResponse",
                      changeIdHex: "cc".repeat(32),
                      stateHashHex: "dd".repeat(32),
                      patchesBytes: encodeCborValue(Cbor.array([])),
                      createdBytes: encodeCborValue(Cbor.array([])),
                      canUndo: true,
                      canRedo: false,
                    },
                    checksum: null,
                  }),
                );
              }
            }
          });
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      try {
        await client.connect("ws://mock.token-expired");
        assert.equal(ticketCalls, 1);
        assert.equal(client.getSnapshot().reconnectCount, 0);

        await assert.rejects(
          () => client.executeStep({ kind: "createRootText" }),
          (err: unknown) => isArcaError(err) && err.code === "TokenExpired",
        );

        await waitForCondition(
          () =>
            client.getSnapshot().status === "connected" &&
            client.getSnapshot().reconnectCount === 1,
          1000,
          "automatic ticket refresh reconnect completes",
        );
        assert.equal(ticketCalls, 2);
        assert.equal(socketCalls, 2);
        assert.equal(client.getSnapshot().isReconnecting, false);
        assert.equal(client.getSnapshot().reconnectAttempt, 0);

        const ok = await client.executeStep({ kind: "createRootText" });
        assert.equal(ok.changeIdHex, "cc".repeat(32));
      } finally {
        client.dispose();
      }
    }

    // 2. Bounded TokenExpired loop stops cleanly after maxTokenRefreshAttempts (default 3)
    {
      const maxRefresh = 3;
      let ticketCalls = 0;
      let socketCalls = 0;
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        maxTokenRefreshAttempts: maxRefresh,
        ticket: async () => {
          ticketCalls += 1;
          return `loop.exp.v${ticketCalls}`;
        },
        webSocketFactory: (_url, protocols) => {
          const idx = (socketCalls += 1);
          const actorHex = idHex(0xd0 + idx);
          const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              queueMicrotask(() => {
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, actorHex, frame.requestId),
                );
                // Immediately send unsolicited TokenExpired on every session -> must stop after maxRefresh
                if (idx <= maxRefresh + 3) {
                  queueMicrotask(() =>
                    s.deliverFrame(
                      nackFrame(
                        documentIdHex,
                        scopeIdHex,
                        actorHex,
                        null,
                        "TokenExpired",
                        "room ticket has expired",
                      ),
                    ),
                  );
                }
              });
            }
          });
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      try {
        await client.connect("ws://mock.token-loop");
        await waitForCondition(
          () => client.getSnapshot().status === "failed" || socketCalls > maxRefresh + 2,
          2000,
          "bounded TokenExpired refresh terminates cleanly",
        );
        assert.equal(client.getSnapshot().status, "failed");
        assert.equal(client.getSnapshot().isReconnecting, false);
        assert.equal(client.getSnapshot().reconnectCount, maxRefresh);
        assert.match(client.getSnapshot().lastError ?? "", /TokenExpired/);
        assert.equal(ticketCalls, 1 + maxRefresh);
        assert.equal(socketCalls, 1 + maxRefresh);
      } finally {
        client.dispose();
      }
    }

    // 3. Static ticket receiving TokenExpired fails terminally without reconnect loop
    {
      let socketCalls = 0;
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        autoReconnect: true,
        ticket: "static.expired.ticket",
        webSocketFactory: (_url, protocols) => {
          socketCalls += 1;
          const actorHex = idHex(0xe5);
          const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              queueMicrotask(() =>
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, actorHex, frame.requestId),
                ),
              );
            } else if (frame.payload.kind === "commandRequest") {
              queueMicrotask(() =>
                s.deliverFrame(
                  nackFrame(
                    documentIdHex,
                    scopeIdHex,
                    actorHex,
                    frame.requestId,
                    "TokenExpired",
                    "room ticket has expired",
                  ),
                ),
              );
            }
          });
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      try {
        await client.connect("ws://mock.static-expired");
        await assert.rejects(
          () => client.executeStep({ kind: "createRootText" }),
          (err: unknown) => isArcaError(err) && err.code === "TokenExpired",
        );
        assert.equal(client.getSnapshot().status, "failed");
        assert.equal(client.getSnapshot().isReconnecting, false);
        assert.equal(socketCalls, 1);
      } finally {
        client.dispose();
      }
    }

    // 4. Live arca9-relay with short-TTL JWT ticket expiring mid-session -> automatic refresh & reconnect!
    const secret = "arcanine-e1-thin-live-refresh-secret-key-at-least-32-bytes";
    const relay = await startLiveRelayServer(
      documentIdHex,
      scopeIdHex,
      [
        "--require-auth",
        "--auth-hs256-secret-env",
        "ARCANINE_TEST_THIN_E1_SECRET",
        "--auth-clock-skew-secs",
        "0",
      ],
      { ARCANINE_TEST_THIN_E1_SECRET: secret },
    );
    let liveTicketCalls = 0;
    const liveThin = new ArcaThinClient({
      documentIdHex,
      scopeIdHex,
      ticket: async () => {
        liveTicketCalls += 1;
        const nowSec = Math.floor(Date.now() / 1000);
        return mintTestRoomTicketHs256(secret, {
          sub: "thin-live-refresh",
          doc: documentIdHex,
          scope: scopeIdHex,
          perms: ["read", "write"],
          exp: liveTicketCalls === 1 ? nowSec + 1 : nowSec + 300,
          jti: `thin-e1-${liveTicketCalls}`,
        });
      },
    });
    try {
      const openSnap = await liveThin.connect(relay.url);
      assert.equal(openSnap.status, "connected");
      assert.equal(openSnap.reconnectCount, 0);
      assert.equal(liveTicketCalls, 1);

      const textIdHex = (await liveThin.executeStep({ kind: "createRootText" })).created[0]!.idHex;
      await liveThin.executeStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: "before-expiry",
      });

      // Wait for arca9-relay's proactive TokenExpired Nack -> thin client auto-refreshes & reconnects!
      await waitForCondition(
        () =>
          liveThin.getSnapshot().status === "connected" &&
          liveThin.getSnapshot().reconnectCount === 1 &&
          liveTicketCalls === 2,
        5000,
        "live thin client auto-reconnected with refreshed JWT on TokenExpired",
      );
      assert.equal(liveThin.getSnapshot().isReconnecting, false);
      assert.equal(liveThin.getSnapshot().reconnectAttempt, 0);
      assert.equal((await liveThin.readText(textIdHex)).visible, "before-expiry");
      await liveThin.executeStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 13,
        text: "-refreshed",
      });
      assert.equal((await liveThin.readText(textIdHex)).visible, "before-expiry-refreshed");

      // Static short-TTL ticket on live arca9-relay fails terminally without reconnect loop
      let staticLiveSockets = 0;
      const staticShortJwt = mintTestRoomTicketHs256(secret, {
        sub: "thin-live-static-exp",
        doc: documentIdHex,
        scope: scopeIdHex,
        perms: ["read", "write"],
        exp: Math.floor(Date.now() / 1000) + 1,
      });
      const staticLiveThin = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        autoReconnect: true,
        ticket: staticShortJwt,
        webSocketFactory: (url, protocols) => {
          staticLiveSockets += 1;
          return defaultWebSocketFactory(url, protocols);
        },
      });
      try {
        await staticLiveThin.connect(relay.url);
        await waitForCondition(
          () => staticLiveThin.getSnapshot().status === "failed",
          5000,
          "live static short-TTL thin client fails terminally on TokenExpired",
        );
        assert.match(staticLiveThin.getSnapshot().lastError ?? "", /TokenExpired/);
        assert.equal(staticLiveThin.getSnapshot().isReconnecting, false);
        assert.equal(staticLiveSockets, 1);
      } finally {
        staticLiveThin.dispose();
      }
    } finally {
      liveThin.dispose();
      await relay.close();
    }
  });

  test("E1.2c: ArcaThinClient.refreshAndReconnect() proactively rotates ticket, rejects in-flight requests cleanly, and increments reconnectCount", async () => {
    const documentIdHex = idHex(0xd5);
    const scopeIdHex = idHex(0xd6);
    let ticketCalls = 0;
    const seenProtocols: string[][] = [];
    const seenCommandSockets: number[] = [];
    let socketIndex = 0;

    const client = new ArcaThinClient({
      documentIdHex,
      scopeIdHex,
      ticket: async () => {
        ticketCalls += 1;
        return `proactive.jwt.v${ticketCalls}`;
      },
      webSocketFactory: (_url, protocols) => {
        const idx = (socketIndex += 1);
        seenProtocols.push(protocols ? [...protocols] : []);
        const actorHex = idHex(0x90 + idx);
        const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
          if (frame.payload.kind === "clientOpen") {
            queueMicrotask(() =>
              s.deliverFrame(
                serverOpenFrame(documentIdHex, scopeIdHex, actorHex, frame.requestId),
              ),
            );
          } else if (frame.payload.kind === "commandRequest") {
            seenCommandSockets.push(idx);
            if (idx >= 2) {
              queueMicrotask(() =>
                s.deliverFrame({
                  protocolVersion: WIRE_PROTOCOL_VERSION,
                  frameType: ArcaWireFrameType.CommandResponse,
                  sessionIdHex: actorHex,
                  documentIdHex,
                  scopeIdHex,
                  requestId: frame.requestId,
                  payload: {
                    kind: "commandResponse",
                    changeIdHex: "ee".repeat(32),
                    stateHashHex: "ff".repeat(32),
                    patchesBytes: encodeCborValue(Cbor.array([])),
                    createdBytes: encodeCborValue(Cbor.array([])),
                    canUndo: true,
                    canRedo: false,
                  },
                  checksum: null,
                }),
              );
            }
          }
        });
        queueMicrotask(() => sock.open());
        return sock;
      },
    });

    try {
      // Calling refreshAndReconnect before connect() rejects with InvalidState
      await assert.rejects(
        () => client.refreshAndReconnect(),
        (err: unknown) => isArcaError(err) && err.code === "InvalidState",
      );

      const s0 = await client.connect("ws://mock.proactive");
      assert.equal(s0.reconnectCount, 0);
      assert.equal(ticketCalls, 1);

      // Start an in-flight command, then call refreshAndReconnect()
      const inFlightCmd = client.executeStep({ kind: "createRootText" });
      const refreshOpts: ClientThinRefreshOptions = {};
      const s1 = await client.refreshAndReconnect(refreshOpts);

      await assert.rejects(
        inFlightCmd,
        (err: unknown) => isArcaError(err) && err.code === "Disconnected",
      );
      assert.equal(s1.status, "connected");
      assert.equal(s1.reconnectCount, 1);
      assert.equal(s1.isReconnecting, false);
      assert.equal(s1.reconnectAttempt, 0);
      assert.equal(ticketCalls, 2);
      assert.deepEqual(seenProtocols[1], [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}proactive.jwt.v2`,
      ]);
      // In-flight command from socket 1 was NOT re-sent on socket 2
      assert.deepEqual(seenCommandSockets, [1]);

      // Override ticket provider on refreshAndReconnect
      const s2 = await client.refreshAndReconnect({
        ticket: "override.jwt.v99",
      });
      assert.equal(s2.status, "connected");
      assert.equal(s2.reconnectCount, 2);
      assert.deepEqual(seenProtocols[2], [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}override.jwt.v99`,
      ]);
      const ok = await client.executeStep({ kind: "createRootText" });
      assert.equal(ok.changeIdHex, "ee".repeat(32));
    } finally {
      client.dispose();
    }
  });

  test("E1.2d: disconnect()/dispose() cancel pending reconnect timers cleanly, and Forbidden/DocumentSealed never loop-reconnect", async () => {
    const documentIdHex = idHex(0xd7);
    const scopeIdHex = idHex(0xd8);

    // 1. disconnect() cancels pending reconnect timer and ignores stale callback
    {
      const manual = makeManualScheduler();
      let socketCalls = 0;
      let firstSock!: MockReconnectWebSocket;
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        autoReconnect: true,
        reconnectBaseDelayMs: 100,
        retryScheduler: manual.scheduler,
        webSocketFactory: (_url, protocols) => {
          socketCalls += 1;
          const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              queueMicrotask(() =>
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, idHex(0x81), frame.requestId),
                ),
              );
            }
          });
          if (socketCalls === 1) {
            firstSock = sock;
          }
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      await client.connect("ws://mock.cancel-disconnect");
      firstSock.close();
      assert.equal(manual.pendingCount(), 1);
      assert.equal(client.getSnapshot().isReconnecting, true);

      client.disconnect();
      assert.equal(manual.pendingCount(), 0);
      assert.equal(manual.cancelCount(), 1);
      assert.equal(client.getSnapshot().status, "disconnected");
      assert.equal(client.getSnapshot().isReconnecting, false);
      assert.equal(client.getSnapshot().reconnectAttempt, 0);

      // Even if a misbehaving scheduler fired the cancelled callback, no socket opens
      manual.forceFireLast();
      await new Promise((r) => setTimeout(r, 20));
      assert.equal(socketCalls, 1);
      assert.equal(client.getSnapshot().status, "disconnected");
    }

    // 2. dispose() cancels pending reconnect timer and clears listeners
    {
      const manual = makeManualScheduler();
      let firstSock!: MockReconnectWebSocket;
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        autoReconnect: true,
        retryScheduler: manual.scheduler,
        webSocketFactory: (_url, protocols) => {
          const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              queueMicrotask(() =>
                s.deliverFrame(
                  serverOpenFrame(documentIdHex, scopeIdHex, idHex(0x82), frame.requestId),
                ),
              );
            }
          });
          firstSock = sock;
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      let notifyCount = 0;
      client.subscribe(() => {
        notifyCount += 1;
      });
      await client.connect("ws://mock.cancel-dispose");
      firstSock.close();
      assert.equal(manual.pendingCount(), 1);
      client.dispose();
      assert.equal(manual.pendingCount(), 0);
      assert.equal(manual.cancelCount(), 1);
      const countAfterDispose = notifyCount;
      client.disconnect();
      assert.equal(notifyCount, countAfterDispose, "dispose() cleared state listeners");
    }

    // 3. Forbidden during reconnect handshake is terminal -> zero further retries!
    {
      const manual = makeManualScheduler();
      let socketCalls = 0;
      let firstSock!: MockReconnectWebSocket;
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        autoReconnect: true,
        retryScheduler: manual.scheduler,
        webSocketFactory: (_url, protocols) => {
          const idx = (socketCalls += 1);
          const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              if (idx === 1) {
                queueMicrotask(() =>
                  s.deliverFrame(
                    serverOpenFrame(documentIdHex, scopeIdHex, idHex(0x83), frame.requestId),
                  ),
                );
              } else {
                queueMicrotask(() =>
                  s.deliverFrame(
                    nackFrame(
                      documentIdHex,
                      scopeIdHex,
                      "0".repeat(32),
                      frame.requestId,
                      "Forbidden",
                      "room access revoked",
                    ),
                  ),
                );
              }
            }
          });
          if (idx === 1) {
            firstSock = sock;
          }
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      try {
        await client.connect("ws://mock.forbidden");
        firstSock.close();
        assert.equal(manual.pendingCount(), 1);
        assert.equal(manual.flushNext(), true);
        await waitForCondition(
          () => client.getSnapshot().status === "failed",
          1000,
          "Forbidden transitions to failed without re-scheduling",
        );
        assert.equal(client.getSnapshot().isReconnecting, false);
        assert.equal(manual.pendingCount(), 0);
        assert.equal(socketCalls, 2);
      } finally {
        client.dispose();
      }
    }

    // 4. DocumentSealed during reconnect handshake is terminal and preserves lineage -> zero further retries!
    {
      const manual = makeManualScheduler();
      let socketCalls = 0;
      let firstSock!: MockReconnectWebSocket;
      const succDoc = idHex(0x71);
      const succScope = idHex(0x72);
      const sealedHash = "99".repeat(32);
      const client = new ArcaThinClient({
        documentIdHex,
        scopeIdHex,
        autoReconnect: true,
        retryScheduler: manual.scheduler,
        webSocketFactory: (_url, protocols) => {
          const idx = (socketCalls += 1);
          const sock = new MockReconnectWebSocket(protocols, (frame, s) => {
            if (frame.payload.kind === "clientOpen") {
              if (idx === 1) {
                queueMicrotask(() =>
                  s.deliverFrame(
                    serverOpenFrame(documentIdHex, scopeIdHex, idHex(0x84), frame.requestId),
                  ),
                );
              } else {
                queueMicrotask(() =>
                  s.deliverFrame(
                    nackFrame(
                      documentIdHex,
                      scopeIdHex,
                      "0".repeat(32),
                      frame.requestId,
                      "DocumentSealed",
                      `successor_document_id=${succDoc};successor_scope_id=${succScope};sealed_state_hash=${sealedHash}`,
                    ),
                  ),
                );
              }
            }
          });
          if (idx === 1) {
            firstSock = sock;
          }
          queueMicrotask(() => sock.open());
          return sock;
        },
      });
      try {
        await client.connect("ws://mock.sealed");
        firstSock.close();
        assert.equal(manual.flushNext(), true);
        await waitForCondition(
          () => client.getSnapshot().status === "failed",
          1000,
          "DocumentSealed transitions to failed without re-scheduling",
        );
        assert.equal(client.getSnapshot().isReconnecting, false);
        assert.equal(manual.pendingCount(), 0);
        assert.equal(socketCalls, 2);
        assert.equal(
          client.getSnapshot().lineage?.seal?.successorDocumentIdHex,
          succDoc,
        );
      } finally {
        client.dispose();
      }
    }
  });
});

describe("G3 relay reconnect policy (pure functions)", () => {
  test("G3.P1: the default policy is 250 ms, a 10 s cap, factor 2, jitter 0.2 and unlimited attempts", () => {
    const expected = {
      initialDelayMs: 250,
      maxDelayMs: 10000,
      factor: 2,
      jitterRatio: 0.2,
      maxAttempts: Number.POSITIVE_INFINITY,
    };
    assert.deepEqual(normalizeArcaReconnectPolicy(undefined), expected);
    assert.deepEqual(normalizeArcaReconnectPolicy({}), expected);
  });

  test("G3.P2: invalid values fall back to the defaults, ranges are clamped and maxAttempts is truncated", () => {
    assert.deepEqual(
      normalizeArcaReconnectPolicy({
        initialDelayMs: -1,
        maxDelayMs: Number.NaN,
        factor: 0.5,
        jitterRatio: Number.NaN,
        maxAttempts: -3,
      }),
      {
        initialDelayMs: 250,
        maxDelayMs: 10000,
        factor: 2,
        jitterRatio: 0.2,
        maxAttempts: Number.POSITIVE_INFINITY,
      },
    );
    assert.equal(normalizeArcaReconnectPolicy({ jitterRatio: 7 }).jitterRatio, 1);
    assert.equal(normalizeArcaReconnectPolicy({ jitterRatio: -1 }).jitterRatio, 0);
    assert.equal(
      normalizeArcaReconnectPolicy({ factor: Number.POSITIVE_INFINITY }).factor,
      2,
    );
    assert.equal(
      normalizeArcaReconnectPolicy({ initialDelayMs: Number.POSITIVE_INFINITY })
        .initialDelayMs,
      250,
    );
    assert.equal(normalizeArcaReconnectPolicy({ maxAttempts: 2.9 }).maxAttempts, 2);
    assert.equal(normalizeArcaReconnectPolicy({ maxAttempts: 0 }).maxAttempts, 0);
    assert.equal(
      normalizeArcaReconnectPolicy({ maxAttempts: Number.NaN }).maxAttempts,
      Number.POSITIVE_INFINITY,
    );
    assert.equal(
      normalizeArcaReconnectPolicy({ maxAttempts: Number.POSITIVE_INFINITY })
        .maxAttempts,
      Number.POSITIVE_INFINITY,
    );
  });

  test("G3.P3: maxDelayMs below initialDelayMs is raised to initialDelayMs", () => {
    const policy = normalizeArcaReconnectPolicy({
      initialDelayMs: 500,
      maxDelayMs: 100,
    });
    assert.equal(policy.initialDelayMs, 500);
    assert.equal(policy.maxDelayMs, 500);
  });

  test("G3.P4: a maxDelayMs above the timer limit is capped at 2147483647 ms", () => {
    assert.equal(normalizeArcaReconnectPolicy({ maxDelayMs: 3e9 }).maxDelayMs, 2147483647);
  });

  test("G3.D1: without jitter the delay doubles per attempt and stops at maxDelayMs", () => {
    const policy = normalizeArcaReconnectPolicy({
      initialDelayMs: 100,
      maxDelayMs: 1000,
      factor: 2,
      jitterRatio: 0,
    });
    const delays = [1, 2, 3, 4, 5, 6].map((attempt) =>
      computeArcaReconnectDelayMs(attempt, policy, () => 0.123),
    );
    assert.deepEqual(delays, [100, 200, 400, 800, 1000, 1000]);
  });

  test("G3.D2: jitter stays inside [1 - ratio, 1 + ratio] of the capped delay and is rounded", () => {
    const policy = normalizeArcaReconnectPolicy({
      initialDelayMs: 1000,
      maxDelayMs: 10000,
      factor: 2,
      jitterRatio: 0.2,
    });
    assert.equal(computeArcaReconnectDelayMs(1, policy, () => 0), 800);
    assert.equal(computeArcaReconnectDelayMs(1, policy, () => 0.5), 1000);
    assert.equal(computeArcaReconnectDelayMs(1, policy, () => 0.999999), 1200);
    assert.equal(computeArcaReconnectDelayMs(3, policy, () => 0), 3200);
    assert.equal(computeArcaReconnectDelayMs(3, policy, () => 0.5), 4000);
    assert.equal(computeArcaReconnectDelayMs(3, policy, () => 0.999999), 4800);
  });

  test("G3.D3: the jittered delay never exceeds maxDelayMs", () => {
    const policy = normalizeArcaReconnectPolicy({
      initialDelayMs: 1000,
      maxDelayMs: 10000,
      factor: 2,
      jitterRatio: 0.2,
    });
    assert.equal(computeArcaReconnectDelayMs(10, policy, () => 0.999999), 10000);
    assert.equal(computeArcaReconnectDelayMs(10, policy, () => 0.5), 10000);
    assert.equal(computeArcaReconnectDelayMs(10, policy, () => 0), 8000);
  });

  test("G3.D4: an overflowing exponent is capped at maxDelayMs", () => {
    const policy = normalizeArcaReconnectPolicy({
      initialDelayMs: 1000,
      maxDelayMs: 10000,
      factor: 2,
      jitterRatio: 0.2,
    });
    assert.equal(computeArcaReconnectDelayMs(5000, policy, () => 0.5), 10000);
  });

  test("G3.D5: a misbehaving random source is clamped or treated as 0.5", () => {
    const policy = normalizeArcaReconnectPolicy({
      initialDelayMs: 1000,
      maxDelayMs: 10000,
      factor: 2,
      jitterRatio: 0.2,
    });
    assert.equal(computeArcaReconnectDelayMs(1, policy, () => Number.NaN), 1000);
    assert.equal(
      computeArcaReconnectDelayMs(1, policy, () => Number.POSITIVE_INFINITY),
      1000,
    );
    assert.equal(computeArcaReconnectDelayMs(1, policy, () => -5), 800);
    assert.equal(computeArcaReconnectDelayMs(1, policy, () => 7), 1200);
  });

  test("G3.D6: a zero initial delay stays zero, even for a huge attempt number", () => {
    const policy = normalizeArcaReconnectPolicy({ initialDelayMs: 0 });
    for (const attempt of [1, 2, 50, 5000]) {
      assert.equal(computeArcaReconnectDelayMs(attempt, policy, () => 0.5), 0);
    }
  });

  test("G3.D7: attempt numbers below 1 or not finite count as attempt 1", () => {
    const policy = normalizeArcaReconnectPolicy({
      initialDelayMs: 100,
      maxDelayMs: 1000,
      factor: 2,
      jitterRatio: 0,
    });
    for (const attempt of [0, -4, Number.NaN, 1.9, Number.POSITIVE_INFINITY]) {
      assert.equal(computeArcaReconnectDelayMs(attempt, policy, () => 0.5), 100);
    }
  });

  test("G3.N1: Nack classification retries only transient codes, SlowConsumer and a refreshable TokenExpired", () => {
    const base = {
      hasTicketFunction: true,
      tokenRefreshAttempts: 0,
      maxTokenRefreshAttempts: 3,
    };
    for (const code of [
      "BlockingCapacityExhausted",
      "PendingDependencies",
      "ProviderUnavailable",
      "AllocationFailed",
      "SlowConsumer",
      "InvalidHello",
      "SessionCapacityExceeded",
    ]) {
      assert.equal(classifyArcaReconnectNack({ ...base, code }), "retry", code);
      assert.equal(
        classifyArcaReconnectNack({ ...base, code, hasTicketFunction: false }),
        "retry",
        `${code} with a static ticket`,
      );
    }
    assert.equal(classifyArcaReconnectNack({ ...base, code: "TokenExpired" }), "retry");
    assert.equal(
      classifyArcaReconnectNack({ ...base, code: "TokenExpired", tokenRefreshAttempts: 2 }),
      "retry",
    );
    assert.equal(
      classifyArcaReconnectNack({ ...base, code: "TokenExpired", tokenRefreshAttempts: 3 }),
      "terminal",
    );
    assert.equal(
      classifyArcaReconnectNack({ ...base, code: "TokenExpired", hasTicketFunction: false }),
      "terminal",
    );
    for (const code of [
      "Forbidden",
      "Unauthorized",
      "DocumentSealed",
      "UnsupportedStateProfile",
      "ComponentRegistryMismatch",
      "LimitExceeded",
      "SomethingNew",
    ]) {
      assert.equal(classifyArcaReconnectNack({ ...base, code }), "terminal", code);
    }
  });
});

describe("G3 ArcaRelaySyncSession automatic reconnection (mocked WebSocket)", () => {
  type G3Listener = (event: unknown) => void;
  type G3SocketEvent = "open" | "message" | "error" | "close";

  /** Scripted WebSocket (style of E1's MockReconnectWebSocket). `close()` also simulates a relay-side drop. */
  class G3Socket implements WebSocketLike {
    binaryType = "arraybuffer";
    readyState = 0;
    readonly protocols: readonly string[];
    readonly sent: ArcaWireFrame[] = [];
    private readonly listeners: Record<G3SocketEvent, Set<G3Listener>> = {
      open: new Set<G3Listener>(),
      message: new Set<G3Listener>(),
      error: new Set<G3Listener>(),
      close: new Set<G3Listener>(),
    };
    private readonly onSendFrame: (frame: ArcaWireFrame, socket: G3Socket) => void;

    constructor(
      protocols: readonly string[] | undefined,
      onSendFrame: (frame: ArcaWireFrame, socket: G3Socket) => void,
    ) {
      this.protocols = protocols ? [...protocols] : [];
      this.onSendFrame = onSendFrame;
    }

    addEventListener(type: G3SocketEvent, listener: G3Listener): void {
      this.listeners[type].add(listener);
    }

    removeEventListener(type: G3SocketEvent, listener: G3Listener): void {
      this.listeners[type].delete(listener);
    }

    send(data: Uint8Array | ArrayBuffer): void {
      const frame = decodeWireFrame(
        data instanceof Uint8Array ? data : new Uint8Array(data),
      );
      this.sent.push(frame);
      this.onSendFrame(frame, this);
    }

    close(): void {
      if (this.readyState === 3) {
        return;
      }
      this.readyState = 3;
      for (const listener of [...this.listeners.close]) {
        listener({});
      }
    }

    open(): void {
      if (this.readyState !== 0) {
        return;
      }
      this.readyState = 1;
      for (const listener of [...this.listeners.open]) {
        listener({});
      }
    }

    emitError(): void {
      for (const listener of [...this.listeners.error]) {
        listener({});
      }
    }

    deliver(frame: ArcaWireFrame): void {
      const encoded = encodeWireFrame(frame);
      for (const listener of [...this.listeners.message]) {
        listener({ data: encoded });
      }
    }
  }

  type G3HelloBehavior = (
    index: number,
    hello: ArcaWireFrame,
    socket: G3Socket,
    relay: G3Relay,
  ) => void;

  /** In-process mini relay: a mirror document supplies hashes, catch-up replies and Acks. */
  class G3Relay {
    readonly sockets: G3Socket[] = [];
    readonly serverDoc: ArcaDocumentSession;
    /** When true, ChangeBatch frames are neither applied nor acknowledged (they stay in flight). */
    swallowChangeBatches = false;
    /** When set, catch-up replies carry this state hash instead of the mirror's. */
    catchUpStateHashHex: string | null = null;
    /** Sockets (1-based) that are closed by the relay when they send a VersionSummary. */
    readonly closeOnVersionSummary = new Set<number>();
    stopped = false;
    /**
     * When true, a ChangeBatch is applied to the mirror and its ids are remembered, but no Ack is sent (the Ack was
     * lost). A later ChangeBatch that resubmits a remembered id is answered with existingIdsHex.
     */
    applyWithoutAck = false;
    /** When true, a ClientHello whose session_id an open socket of this relay still holds is answered InvalidHello (SPEC-007). */
    rejectDuplicateSessionId = false;
    private readonly helloBehavior: G3HelloBehavior | undefined;
    private readonly unackedIds = new Set<string>();
    private readonly helloSessionIdBySocket = new Map<G3Socket, string>();

    constructor(serverDoc: ArcaDocumentSession, helloBehavior?: G3HelloBehavior) {
      this.serverDoc = serverDoc;
      this.helloBehavior = helloBehavior;
    }

    readonly factory = (
      _url: string,
      protocols?: readonly string[],
    ): G3Socket => {
      const index = this.sockets.length + 1;
      const socket = new G3Socket(protocols, (frame, sock) =>
        this.handleFrame(index, frame, sock),
      );
      this.sockets.push(socket);
      queueMicrotask(() => socket.open());
      return socket;
    };

    replyHello(hello: ArcaWireFrame, socket: G3Socket): void {
      socket.deliver(relayReply(hello, fakeServerHelloPayload(this.serverDoc)));
    }

    private holdsOpenSession(socket: G3Socket, sessionIdHex: string): boolean {
      for (const [other, heldSessionIdHex] of this.helloSessionIdBySocket) {
        if (other !== socket && other.readyState !== 3 && heldSessionIdHex === sessionIdHex) {
          return true;
        }
      }
      return false;
    }

    private handleFrame(index: number, frame: ArcaWireFrame, socket: G3Socket): void {
      const payload = frame.payload;
      if (payload.kind === "clientHello") {
        this.helloSessionIdBySocket.set(socket, frame.sessionIdHex);
        queueMicrotask(() => {
          if (this.stopped) {
            return;
          }
          if (this.rejectDuplicateSessionId && this.holdsOpenSession(socket, frame.sessionIdHex)) {
            socket.deliver(
              relayReply(frame, nackPayload("InvalidHello", "duplicate live session_id is not allowed")),
            );
            return;
          }
          if (this.helloBehavior) {
            this.helloBehavior(index, frame, socket, this);
          } else {
            this.replyHello(frame, socket);
          }
        });
      } else if (payload.kind === "versionSummary") {
        queueMicrotask(() => {
          if (this.stopped) {
            return;
          }
          if (this.closeOnVersionSummary.has(index)) {
            socket.close();
            return;
          }
          socket.deliver(
            createCatchUpBatchFrame({
              sessionIdHex: frame.sessionIdHex,
              documentIdHex: frame.documentIdHex,
              scopeIdHex: frame.scopeIdHex!,
              requestId: frame.requestId!,
              changes: [],
              done: true,
              stateHashHex:
                this.catchUpStateHashHex ?? this.serverDoc.stateHashHex(),
            }),
          );
        });
      } else if (payload.kind === "changeBatch" && !this.swallowChangeBatches) {
        if (this.stopped) {
          return;
        }
        const ids = payload.changes.map((change) => computeChangeIdHex(change));
        const existingIdsHex = ids.filter((id) => this.unackedIds.has(id));
        const fresh = payload.changes.filter((_change, k) => !this.unackedIds.has(ids[k]!));
        if (fresh.length > 0) {
          this.serverDoc.applyChanges(fresh);
        }
        if (this.applyWithoutAck) {
          for (const id of ids) {
            this.unackedIds.add(id);
          }
          return;
        }
        const durableIdsHex = ids.filter((id) => !this.unackedIds.has(id));
        queueMicrotask(() => {
          if (this.stopped) {
            return;
          }
          socket.deliver(
            relayReply(frame, { kind: "ack", durableIdsHex, existingIdsHex }),
          );
        });
      }
    }
  }

  function makeG3Scheduler(): {
    readonly scheduler: ArcaRetryScheduler;
    readonly scheduledDelays: number[];
    readonly pendingCount: () => number;
    readonly cancelCount: () => number;
    readonly flushNext: () => boolean;
    readonly forceFireLast: () => void;
  } {
    const queue: Array<{ readonly fn: () => void; cancelled: boolean }> = [];
    const scheduledDelays: number[] = [];
    let cancels = 0;
    let lastEntry: { readonly fn: () => void; cancelled: boolean } | null = null;
    const scheduler: ArcaRetryScheduler = (retry, delayMs) => {
      scheduledDelays.push(delayMs);
      const entry = { fn: retry, cancelled: false };
      queue.push(entry);
      lastEntry = entry;
      return () => {
        if (!entry.cancelled) {
          entry.cancelled = true;
          cancels += 1;
        }
      };
    };
    return {
      scheduler,
      scheduledDelays,
      pendingCount: () => queue.filter((entry) => !entry.cancelled).length,
      cancelCount: () => cancels,
      flushNext: () => {
        while (queue.length > 0) {
          const next = queue.shift()!;
          if (!next.cancelled) {
            next.cancelled = true;
            next.fn();
            return true;
          }
        }
        return false;
      },
      forceFireLast: () => {
        lastEntry?.fn();
      },
    };
  }

  type G3SessionOptions = Omit<
    ConstructorParameters<typeof ArcaRelaySyncSession>[0],
    "sessionIdHex" | "document" | "webSocketFactory" | "retryScheduler"
  >;

  /** Client and mirror documents that start from the same state (one root text, "base"), nothing pending. */
  function seedG3Documents(byte: number): {
    readonly clientDoc: ArcaDocumentSession;
    readonly serverDoc: ArcaDocumentSession;
    readonly textIdHex: string;
  } {
    const clientDoc = ArcaDocumentSession.create(runtimeIds(byte, byte + 1, byte + 2));
    const serverDoc = ArcaDocumentSession.create(runtimeIds(byte, byte + 1, byte + 3));
    const textIdHex = clientDoc.createRootText().created[0]!.idHex;
    clientDoc.insertText(textIdHex, 0, "base");
    serverDoc.applyChanges(clientDoc.drainOutboundChanges());
    assert.equal(
      serverDoc.stateHashHex(),
      clientDoc.stateHashHex(),
      "the mini relay starts from the client's state",
    );
    return { clientDoc, serverDoc, textIdHex };
  }

  function makeG3Rig(
    byte: number,
    hello: G3HelloBehavior | undefined,
    sessionOptions: G3SessionOptions,
  ) {
    const { clientDoc, serverDoc, textIdHex } = seedG3Documents(byte);
    const manual = makeG3Scheduler();
    const relay = new G3Relay(serverDoc, hello);
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(byte + 4),
      document: clientDoc,
      webSocketFactory: relay.factory,
      retryScheduler: manual.scheduler,
      ...sessionOptions,
    });
    const statuses: string[] = [];
    const unsubscribe = sync.subscribe(() => {
      const status = sync.getSnapshot().status;
      if (statuses.at(-1) !== status) {
        statuses.push(status);
      }
    });
    return {
      clientDoc,
      serverDoc,
      textIdHex,
      relay,
      manual,
      sync,
      statuses,
      dispose(): void {
        relay.stopped = true;
        unsubscribe();
        sync.dispose();
        clientDoc.free();
        serverDoc.free();
      },
    };
  }

  type G3Rig = ReturnType<typeof makeG3Rig>;

  /** Socket 1 completes the handshake, every later socket runs `later`. */
  function afterFirst(
    later: (hello: ArcaWireFrame, socket: G3Socket, relay: G3Relay) => void,
  ): G3HelloBehavior {
    return (index, hello, socket, relay) => {
      if (index === 1) {
        relay.replyHello(hello, socket);
      } else {
        later(hello, socket, relay);
      }
    };
  }

  test("G3.1: a dropped socket reconnects with exponential backoff and a fresh ticket per attempt, resubmits the unacknowledged and the queued changes exactly once, keeps the undo stack, and never publishes failed or disconnected", async () => {
    let ticketCalls = 0;
    const rig = makeG3Rig(
      0x30,
      (index, hello, socket, relay) => {
        if (index === 2) {
          socket.emitError(); // transport error during the handshake
        } else if (index === 3) {
          socket.close(); // closed before ServerHello
        } else if (index === 4) {
          socket.deliver(
            relayReply(hello, nackPayload("ProviderUnavailable", "storage hiccup")),
          ); // transient Nack at ClientHello
        } else {
          relay.replyHello(hello, socket); // sockets 1 and 5 complete the handshake
        }
      },
      {
        autoReconnect: true,
        reconnectPolicy: {
          initialDelayMs: 100,
          maxDelayMs: 400,
          factor: 2,
          jitterRatio: 0.2,
        },
        random: () => 0.5,
        ticket: async () => {
          ticketCalls += 1;
          return `aaa.bbb.ccc${ticketCalls}`;
        },
      },
    );
    try {
      const connected = await rig.sync.connect("ws://g3.mock");
      assert.equal(connected.status, "connected");
      assert.equal(connected.reconnectCount, 0);
      assert.equal(connected.isReconnecting, false);
      assert.equal(connected.reconnectAttempt, 0);
      assert.equal(ticketCalls, 1);

      // A change the relay never acknowledges stays in flight when the connection drops.
      rig.relay.swallowChangeBatches = true;
      rig.clientDoc.insertText(rig.textIdHex, 4, "-A");
      assert.equal(rig.sync.getSnapshot().inFlightRequestCount, 1);
      rig.relay.sockets[0]!.close();
      rig.relay.swallowChangeBatches = false;

      assert.equal(rig.sync.getSnapshot().status, "connecting");
      assert.equal(rig.sync.getSnapshot().isReconnecting, true);
      assert.equal(rig.sync.getSnapshot().reconnectAttempt, 1);
      assert.equal(rig.sync.getSnapshot().reconnectCount, 0);
      assert.equal(rig.sync.getSnapshot().lastError, "WebSocket closed unexpectedly");
      assert.deepEqual(rig.manual.scheduledDelays, [100]);
      assert.equal(
        rig.clientDoc.pendingOutboundChangeCount(),
        1,
        "the unacknowledged change is queued again",
      );

      // A change committed during the outage is queued, not sent.
      rig.clientDoc.insertText(rig.textIdHex, 6, "-B");
      assert.equal(rig.clientDoc.pendingOutboundChangeCount(), 2);
      assert.equal(rig.relay.sockets.length, 1);

      // Attempt 1 -> socket 2: transport error during the handshake -> attempt 2 after 200 ms.
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 2,
        2000,
        "attempt 2 scheduled after the transport error",
      );
      assert.deepEqual(rig.manual.scheduledDelays, [100, 200]);
      assert.equal(rig.sync.getSnapshot().reconnectAttempt, 2);

      // Attempt 2 -> socket 3: closed before ServerHello -> attempt 3 after 400 ms (the cap).
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 3,
        2000,
        "attempt 3 scheduled after the early close",
      );
      assert.deepEqual(rig.manual.scheduledDelays, [100, 200, 400]);

      // Attempt 3 -> socket 4: transient Nack at ClientHello -> attempt 4 after 400 ms (capped).
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 4,
        2000,
        "attempt 4 scheduled after the transient Nack",
      );
      assert.deepEqual(rig.manual.scheduledDelays, [100, 200, 400, 400]);
      assert.equal(rig.sync.getSnapshot().reconnectAttempt, 4);
      assert.equal(rig.sync.getSnapshot().reconnectCount, 0);

      // Attempt 4 -> socket 5 completes the handshake and the catch-up; the queued changes flush.
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () =>
          rig.sync.getSnapshot().status === "connected" &&
          rig.clientDoc.pendingOutboundChangeCount() === 0 &&
          rig.sync.getSnapshot().inFlightRequestCount === 0,
        3000,
        "reconnected on socket 5 with the queue flushed",
      );
      const snapshot = rig.sync.getSnapshot();
      assert.equal(snapshot.reconnectCount, 1);
      assert.equal(snapshot.isReconnecting, false);
      assert.equal(snapshot.reconnectAttempt, 0);
      assert.equal(snapshot.lastError, null);
      assert.equal(ticketCalls, 5, "the ticket function runs for every attempt");
      for (const [index, socket] of rig.relay.sockets.entries()) {
        assert.deepEqual(socket.protocols, [
          ARCANINE_WS_SUBPROTOCOL,
          `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}aaa.bbb.ccc${index + 1}`,
        ]);
      }
      await waitForCondition(
        () => rig.serverDoc.stateHashHex() === rig.clientDoc.stateHashHex(),
        3000,
        "the relay holds both changes",
      );
      const sent = rig.relay.sockets.flatMap((s, i) =>
        s.sent.flatMap((f) =>
          f.payload.kind === "changeBatch"
            ? f.payload.changes.map((c) => ({ i, id: computeChangeIdHex(c) }))
            : [],
        ),
      );
      const idA = sent.find((entry) => entry.i === 0)!.id;
      const idB = sent.find((entry) => entry.i === 4 && entry.id !== idA)!.id;
      assert.deepEqual(
        sent.filter((entry) => entry.id === idA).map((entry) => entry.i),
        [0, 4],
        "the -A change is sent on the swallowed socket and resubmitted once on the accepting socket",
      );
      assert.deepEqual(
        sent.filter((entry) => entry.id === idB).map((entry) => entry.i),
        [4],
        "the -B change is sent exactly once, on the accepting socket",
      );
      assert.equal(
        sent.filter((entry) => entry.i >= 1 && entry.i <= 3).length,
        0,
        "nothing is sent on sockets 1 to 3",
      );
      assert.equal(rig.serverDoc.visibleText(rig.textIdHex), "base-A-B");
      assert.equal(rig.clientDoc.visibleText(rig.textIdHex), "base-A-B");
      assert.equal(rig.clientDoc.canUndoLocal(), true, "the local undo stack is untouched");
      assert.deepEqual(
        [...new Set(rig.statuses)].sort(),
        ["connected", "connecting"],
        "no failed or disconnected status was ever published",
      );
    } finally {
      rig.dispose();
    }
  });

  test("G3.2: the delay uses the injected random source (jitter 0.2, random 0 gives 80, 160 and 320 ms)", async () => {
    const rig = makeG3Rig(
      0x40,
      afterFirst((_hello, socket) => socket.close()),
      {
        autoReconnect: true,
        reconnectPolicy: { initialDelayMs: 100, jitterRatio: 0.2 },
        random: () => 0,
      },
    );
    try {
      await rig.sync.connect("ws://g3.jitter");
      rig.relay.sockets[0]!.close();
      assert.deepEqual(rig.manual.scheduledDelays, [80]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 2,
        2000,
        "second delay scheduled",
      );
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 3,
        2000,
        "third delay scheduled",
      );
      assert.deepEqual(rig.manual.scheduledDelays, [80, 160, 320]);
    } finally {
      rig.dispose();
    }
  });

  test("G3.3: maxAttempts bounds the consecutive failed attempts, then the session becomes failed", async () => {
    const rig = makeG3Rig(
      0x50,
      afterFirst((_hello, socket) => socket.close()),
      {
        autoReconnect: true,
        reconnectPolicy: {
          initialDelayMs: 25,
          maxDelayMs: 100,
          jitterRatio: 0,
          maxAttempts: 2,
        },
      },
    );
    try {
      await rig.sync.connect("ws://g3.bounded");
      rig.relay.sockets[0]!.close();
      assert.deepEqual(rig.manual.scheduledDelays, [25]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 2,
        2000,
        "second attempt scheduled",
      );
      assert.deepEqual(rig.manual.scheduledDelays, [25, 50]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.sync.getSnapshot().status === "failed",
        2000,
        "failed once the attempts are exhausted",
      );
      const snapshot = rig.sync.getSnapshot();
      assert.equal(snapshot.isReconnecting, false);
      assert.equal(snapshot.reconnectAttempt, 0);
      assert.equal(snapshot.reconnectCount, 0);
      assert.match(snapshot.lastError ?? "", /closed before ServerHello/);
      assert.equal(rig.manual.pendingCount(), 0);
      assert.equal(rig.relay.sockets.length, 3);
      assert.equal(rig.statuses.includes("disconnected"), false);
    } finally {
      rig.dispose();
    }
  });

  test("G3.4: a connect() that never reached connected is not retried", async () => {
    const rig = makeG3Rig(0x60, (_index, _hello, socket) => socket.emitError(), {
      autoReconnect: true,
    });
    try {
      await assert.rejects(
        () => rig.sync.connect("ws://g3.first"),
        (error: unknown) => isArcaError(error) && error.code === "RelayHandshakeFailed",
      );
      assert.equal(rig.sync.getSnapshot().status, "failed");
      assert.equal(rig.manual.pendingCount(), 0);
      assert.deepEqual(rig.manual.scheduledDelays, []);
      assert.equal(rig.relay.sockets.length, 1);
    } finally {
      rig.dispose();
    }
  });

  test("G3.5: disconnect(), dispose() and a host connect() cancel the reconnect timer and abandon the attempt", async () => {
    // (a) disconnect() during the backoff wait.
    {
      const rig = makeG3Rig(0x70, undefined, { autoReconnect: true });
      try {
        await rig.sync.connect("ws://g3.disconnect");
        rig.relay.sockets[0]!.close();
        assert.equal(rig.manual.pendingCount(), 1);
        rig.sync.disconnect();
        assert.equal(rig.manual.pendingCount(), 0);
        assert.equal(rig.manual.cancelCount(), 1);
        assert.equal(rig.sync.getSnapshot().status, "disconnected");
        assert.equal(rig.sync.getSnapshot().isReconnecting, false);
        assert.equal(rig.sync.getSnapshot().reconnectAttempt, 0);
        rig.manual.forceFireLast(); // even a stale timer callback must not open a socket
        await new Promise((resolve) => setTimeout(resolve, 20));
        assert.equal(rig.relay.sockets.length, 1);
        assert.equal(rig.sync.getSnapshot().status, "disconnected");
      } finally {
        rig.dispose();
      }
    }
    // (b) dispose() while the ticket of an attempt is still pending.
    {
      const gate: { release: ((ticket: string) => void) | null } = { release: null };
      let ticketCalls = 0;
      const rig = makeG3Rig(0x71, undefined, {
        autoReconnect: true,
        ticket: () => {
          ticketCalls += 1;
          if (ticketCalls === 1) {
            return "aaa.bbb.ccc1";
          }
          return new Promise<string>((resolve) => {
            gate.release = resolve;
          });
        },
      });
      try {
        await rig.sync.connect("ws://g3.dispose");
        rig.relay.sockets[0]!.close();
        assert.equal(rig.manual.flushNext(), true);
        assert.equal(ticketCalls, 2);
        rig.sync.dispose();
        assert.equal(rig.manual.pendingCount(), 0);
        gate.release!("aaa.bbb.ccc2");
        await new Promise((resolve) => setTimeout(resolve, 30));
        assert.equal(rig.relay.sockets.length, 1, "no socket is opened for an abandoned attempt");
      } finally {
        rig.dispose();
      }
    }
    // (c) a host connect() during the backoff wait cancels the timer and is not counted as a reconnect.
    {
      const rig = makeG3Rig(0x72, undefined, { autoReconnect: true });
      try {
        await rig.sync.connect("ws://g3.host-connect");
        rig.relay.sockets[0]!.close();
        assert.equal(rig.manual.pendingCount(), 1);
        const snapshot = await rig.sync.connect("ws://g3.host-connect");
        assert.equal(snapshot.status, "connected");
        assert.equal(rig.manual.pendingCount(), 0);
        assert.equal(snapshot.reconnectCount, 0);
        assert.equal(snapshot.isReconnecting, false);
        assert.equal(rig.relay.sockets.length, 2);
      } finally {
        rig.dispose();
      }
    }
  });

  test("G3.6: terminal causes are never retried", async () => {
    interface G3TerminalScenario {
      readonly label: string;
      readonly status: "failed" | "diverged";
      readonly sockets: number;
      readonly later?: (hello: ArcaWireFrame, socket: G3Socket, relay: G3Relay) => void;
      readonly makeOptions?: () => G3SessionOptions;
      readonly check: (rig: G3Rig) => void;
    }
    const scenarios: readonly G3TerminalScenario[] = [
      {
        label: "Forbidden Nack at ClientHello",
        status: "failed",
        sockets: 2,
        later: (hello, socket) =>
          socket.deliver(relayReply(hello, nackPayload("Forbidden", "room access revoked"))),
        check: (rig) =>
          assert.equal(rig.sync.getSnapshot().lastTerminalNack?.code, "Forbidden"),
      },
      {
        label: "Unauthorized Nack at ClientHello",
        status: "failed",
        sockets: 2,
        later: (hello, socket) =>
          socket.deliver(relayReply(hello, nackPayload("Unauthorized", "ticket refused"))),
        check: (rig) =>
          assert.equal(rig.sync.getSnapshot().lastTerminalNack?.code, "Unauthorized"),
      },
      {
        label: "DocumentSealed Nack at ClientHello",
        status: "failed",
        sockets: 2,
        later: (hello, socket) =>
          socket.deliver(relayReply(hello, nackPayload("DocumentSealed", "document sealed"))),
        check: (rig) =>
          assert.equal(rig.sync.getSnapshot().lastTerminalNack?.code, "DocumentSealed"),
      },
      {
        label: "UnsupportedStateProfile Nack at ClientHello",
        status: "failed",
        sockets: 2,
        // The wire codec requires a non-empty `requiredStateProfiles` for this code (wireValidateNackFields).
        later: (hello, socket) =>
          socket.deliver(
            relayReply(hello, {
              kind: "nack",
              code: "UnsupportedStateProfile",
              diagnostic: "profile refused",
              artifact: null,
              offeredVersions: [],
              supportedVersions: [],
              requiredStateProfiles: ["unknown.profile"],
              requiredOfficialRegistrySha256Hex: null,
            }),
          ),
        check: (rig) =>
          assert.equal(
            rig.sync.getSnapshot().lastTerminalNack?.code,
            "UnsupportedStateProfile",
          ),
      },
      {
        label: "ServerHello that names a state profile the client does not execute",
        status: "failed",
        sockets: 2,
        later: (hello, socket, relay) =>
          socket.deliver(
            relayReply(hello, {
              ...fakeServerHelloPayload(relay.serverDoc),
              stateProfiles: ["unknown.profile"],
            }),
          ),
        check: (rig) =>
          assert.match(rig.sync.getSnapshot().lastError ?? "", /state profiles/),
      },
      {
        label: "state hash divergence after catch-up",
        status: "diverged",
        sockets: 2,
        later: (hello, socket, relay) => {
          relay.catchUpStateHashHex = "cd".repeat(32);
          socket.deliver(
            relayReply(hello, {
              ...fakeServerHelloPayload(relay.serverDoc),
              stateHashHex: "ab".repeat(32),
            }),
          );
        },
        check: (rig) =>
          assert.match(rig.sync.getSnapshot().lastError ?? "", /StateHashDiverged/),
      },
    ];
    for (const [index, scenario] of scenarios.entries()) {
      const options = scenario.makeOptions?.() ?? { autoReconnect: true };
      const rig = makeG3Rig(
        0x80 + index,
        afterFirst((hello, socket, relay) =>
          scenario.later ? scenario.later(hello, socket, relay) : socket.close(),
        ),
        options,
      );
      try {
        await rig.sync.connect("ws://g3.terminal");
        rig.relay.sockets[0]!.close();
        assert.equal(rig.manual.scheduledDelays.length, 1, scenario.label);
        assert.equal(rig.manual.flushNext(), true, scenario.label);
        await waitForCondition(
          () => rig.sync.getSnapshot().status === scenario.status,
          3000,
          `${scenario.label}: status ${scenario.status}`,
        );
        await new Promise((resolve) => setTimeout(resolve, 30));
        const snapshot = rig.sync.getSnapshot();
        assert.equal(snapshot.status, scenario.status, scenario.label);
        assert.equal(rig.manual.pendingCount(), 0, `${scenario.label}: no timer`);
        assert.equal(rig.manual.scheduledDelays.length, 1, `${scenario.label}: no second schedule`);
        assert.equal(rig.relay.sockets.length, scenario.sockets, `${scenario.label}: sockets`);
        assert.equal(snapshot.isReconnecting, false, scenario.label);
        assert.equal(snapshot.reconnectAttempt, 0, scenario.label);
        assert.equal(snapshot.reconnectCount, 0, scenario.label);
        scenario.check(rig);
      } finally {
        rig.dispose();
      }
    }

    // A ticket function that throws a plain Error is retried with the reconnect backoff (option (b)).
    {
      let calls = 0;
      const rig = makeG3Rig(
        0x86,
        afterFirst((_hello, socket) => socket.close()),
        {
          autoReconnect: true,
          ticket: async () => {
            calls += 1;
            if (calls >= 2) {
              throw new Error("ticket mint refused");
            }
            return "aaa.bbb.ccc1";
          },
        },
      );
      try {
        await rig.sync.connect("ws://g3.ticket-throws");
        rig.relay.sockets[0]!.close();
        assert.equal(rig.manual.flushNext(), true);
        await waitForCondition(
          () => rig.manual.scheduledDelays.length === 2,
          3000,
          "a throwing ticket function schedules the next attempt",
        );
        const snapshot = rig.sync.getSnapshot();
        assert.equal(snapshot.status, "connecting");
        assert.equal(snapshot.isReconnecting, true);
        assert.equal(snapshot.reconnectAttempt, 2);
        assert.equal(snapshot.lastError, "ticket mint refused");
        assert.equal(calls, 2);
        assert.equal(rig.relay.sockets.length, 1);
        assert.equal(rig.statuses.includes("failed"), false);
      } finally {
        rig.dispose();
      }
    }
  });

  test("G3.7: a mid-session TokenExpired refreshes a function ticket in place (counted as a reconnect) and is terminal for a static ticket", async () => {
    for (const autoReconnect of [false, true]) {
      let ticketCalls = 0;
      const rig = makeG3Rig(autoReconnect ? 0x91 : 0x90, undefined, {
        autoReconnect,
        ticket: async () => {
          ticketCalls += 1;
          return `aaa.bbb.ccc${ticketCalls}`;
        },
      });
      try {
        await rig.sync.connect("ws://g3.token");
        const first = rig.relay.sockets[0]!;
        first.deliver({
          ...relayReply(first.sent[0]!, nackPayload("TokenExpired", "room ticket has expired")),
          requestId: null,
        });
        await waitForCondition(
          () =>
            rig.relay.sockets.length === 2 &&
            rig.sync.getSnapshot().status === "connected",
          3000,
          `autoReconnect ${String(autoReconnect)}: refreshed on a second socket`,
        );
        const snapshot = rig.sync.getSnapshot();
        assert.equal(ticketCalls, 2);
        assert.equal(snapshot.reconnectCount, 1);
        assert.equal(snapshot.isReconnecting, false);
        assert.deepEqual(
          rig.manual.scheduledDelays,
          [],
          "the refresh reconnects at once, without a backoff timer",
        );
      } finally {
        rig.dispose();
      }
    }
    const rig = makeG3Rig(0x92, undefined, {
      autoReconnect: true,
      ticket: "aaa.bbb.ccc",
    });
    try {
      await rig.sync.connect("ws://g3.static");
      const first = rig.relay.sockets[0]!;
      first.deliver({
        ...relayReply(first.sent[0]!, nackPayload("TokenExpired", "room ticket has expired")),
        requestId: null,
      });
      await waitForCondition(
        () => rig.sync.getSnapshot().status === "failed",
        3000,
        "a static ticket cannot be refreshed",
      );
      assert.equal(rig.sync.getSnapshot().lastTerminalNack?.code, "TokenExpired");
      assert.equal(rig.relay.sockets.length, 1);
      assert.equal(rig.manual.pendingCount(), 0);
      assert.deepEqual(rig.manual.scheduledDelays, []);
    } finally {
      rig.dispose();
    }
  });

  test("G3.8: refreshAndReconnect() rotates the ticket on a fresh socket, counts one reconnect each time and keeps the document", async () => {
    let ticketCalls = 0;
    const rig = makeG3Rig(0xa0, undefined, {
      ticket: async () => {
        ticketCalls += 1;
        return `aaa.bbb.ccc${ticketCalls}`;
      },
    });
    try {
      await assert.rejects(
        () => rig.sync.refreshAndReconnect(),
        (error: unknown) => isArcaError(error) && error.code === "InvalidState",
      );
      await rig.sync.connect("ws://g3.refresh");
      rig.clientDoc.insertText(rig.textIdHex, 4, "-A");
      await waitForCondition(
        () =>
          rig.serverDoc.visibleText(rig.textIdHex) === "base-A" &&
          rig.sync.getSnapshot().inFlightRequestCount === 0,
        3000,
        "the first change is acknowledged",
      );
      const refreshed = await rig.sync.refreshAndReconnect();
      assert.equal(refreshed.status, "connected");
      assert.equal(refreshed.reconnectCount, 1);
      assert.equal(refreshed.isReconnecting, false);
      assert.equal(refreshed.reconnectAttempt, 0);
      assert.equal(ticketCalls, 2);
      assert.equal(rig.relay.sockets.length, 2);
      assert.deepEqual(rig.relay.sockets[1]!.protocols, [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}aaa.bbb.ccc2`,
      ]);
      const overridden = await rig.sync.refreshAndReconnect({ ticket: "override.jwt.v9" });
      assert.equal(overridden.status, "connected");
      assert.equal(overridden.reconnectCount, 2);
      assert.deepEqual(rig.relay.sockets[2]!.protocols, [
        ARCANINE_WS_SUBPROTOCOL,
        `${ARCANINE_TICKET_SUBPROTOCOL_PREFIX}override.jwt.v9`,
      ]);
      assert.equal(rig.clientDoc.visibleText(rig.textIdHex), "base-A");
      assert.equal(rig.clientDoc.canUndoLocal(), true);
    } finally {
      rig.dispose();
    }
  });

  test("G3.9: a relay Close frame and the SlowConsumer Nack reconnect when enabled and keep today's statuses when disabled", async () => {
    let scenarioIndex = 0;
    for (const enabled of [true, false]) {
      for (const kind of ["close", "slow-consumer"] as const) {
        const rig = makeG3Rig(0xb0 + scenarioIndex * 8, undefined, {
          autoReconnect: enabled,
        });
        scenarioIndex += 1;
        const label = `${kind} (autoReconnect ${String(enabled)})`;
        try {
          await rig.sync.connect("ws://g3.relay-close");
          const first = rig.relay.sockets[0]!;
          const hello = first.sent[0]!;
          if (kind === "slow-consumer") {
            first.deliver({
              ...relayReply(hello, nackPayload("SlowConsumer", "outbound queue overflow")),
              requestId: null,
            });
          }
          first.deliver(
            createCloseFrame({
              sessionIdHex: hello.sessionIdHex,
              documentIdHex: hello.documentIdHex,
              scopeIdHex: hello.scopeIdHex!,
            }),
          );
          if (enabled) {
            await waitForCondition(
              () => rig.manual.pendingCount() === 1,
              2000,
              `${label}: a reconnect is scheduled`,
            );
            assert.equal(rig.sync.getSnapshot().status, "connecting", label);
            assert.equal(rig.sync.getSnapshot().isReconnecting, true, label);
            assert.equal(rig.sync.getSnapshot().reconnectAttempt, 1, label);
            assert.equal(rig.manual.scheduledDelays.length, 1, label);
            assert.equal(rig.manual.flushNext(), true, label);
            await waitForCondition(
              () =>
                rig.sync.getSnapshot().status === "connected" &&
                rig.relay.sockets.length === 2,
              3000,
              `${label}: reconnected`,
            );
            assert.equal(rig.sync.getSnapshot().reconnectCount, 1, label);
            assert.equal(rig.sync.getSnapshot().lastTerminalNack, null, label);
          } else if (kind === "close") {
            await waitForCondition(
              () => rig.sync.getSnapshot().status === "disconnected",
              2000,
              `${label}: disconnected`,
            );
            assert.deepEqual(rig.manual.scheduledDelays, [], label);
          } else {
            await waitForCondition(
              () => rig.sync.getSnapshot().status === "failed",
              2000,
              `${label}: failed`,
            );
            assert.equal(rig.sync.getSnapshot().lastTerminalNack?.code, "SlowConsumer", label);
            assert.deepEqual(rig.manual.scheduledDelays, [], label);
          }
        } finally {
          rig.dispose();
        }
      }
    }
  });

  test("G3.10: without autoReconnect a dropped socket keeps today's statuses and schedules nothing", async () => {
    {
      const rig = makeG3Rig(0xc0, undefined, {});
      try {
        await rig.sync.connect("ws://g3.default-close");
        rig.relay.sockets[0]!.close();
        const snapshot = rig.sync.getSnapshot();
        assert.equal(snapshot.status, "disconnected");
        assert.equal(snapshot.isReconnecting, false);
        assert.equal(snapshot.reconnectAttempt, 0);
        assert.equal(snapshot.reconnectCount, 0);
        assert.deepEqual(rig.manual.scheduledDelays, []);
      } finally {
        rig.dispose();
      }
    }
    {
      const rig = makeG3Rig(0xc8, undefined, {});
      try {
        await rig.sync.connect("ws://g3.default-error");
        rig.relay.sockets[0]!.emitError();
        const snapshot = rig.sync.getSnapshot();
        assert.equal(snapshot.status, "failed");
        assert.equal(snapshot.lastError, "WebSocket transport error");
        assert.equal(snapshot.isReconnecting, false);
        assert.deepEqual(rig.manual.scheduledDelays, []);
      } finally {
        rig.dispose();
      }
    }
  });

  test("G3.11: a drop during the catch-up of a reconnect attempt schedules the next attempt without publishing failed", async () => {
    const rig = makeG3Rig(0xd0, undefined, {
      autoReconnect: true,
      reconnectPolicy: { initialDelayMs: 50, jitterRatio: 0 },
    });
    try {
      await rig.sync.connect("ws://g3.catch-up");
      rig.relay.sockets[0]!.close();
      // The relay lacks this change, so the next handshake needs a catch-up exchange.
      rig.clientDoc.insertText(rig.textIdHex, 4, "-A");
      rig.relay.closeOnVersionSummary.add(2);
      assert.deepEqual(rig.manual.scheduledDelays, [50]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 2,
        2000,
        "the second attempt is scheduled after the drop during catch-up",
      );
      assert.deepEqual(rig.manual.scheduledDelays, [50, 100]);
      assert.equal(rig.sync.getSnapshot().reconnectAttempt, 2);
      assert.equal(rig.sync.getSnapshot().status, "connecting");
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () =>
          rig.sync.getSnapshot().status === "connected" &&
          rig.clientDoc.pendingOutboundChangeCount() === 0 &&
          rig.sync.getSnapshot().inFlightRequestCount === 0,
        3000,
        "reconnected on socket 3",
      );
      await waitForCondition(
        () => rig.serverDoc.visibleText(rig.textIdHex) === "base-A",
        3000,
        "the relay holds the queued change",
      );
      assert.equal(rig.sync.getSnapshot().reconnectCount, 1);
      assert.equal(rig.statuses.includes("failed"), false);
      assert.equal(rig.statuses.includes("disconnected"), false);
    } finally {
      rig.dispose();
    }
  });

  test("G3.12: TokenExpired at the handshake of a reconnect attempt refreshes the ticket until maxTokenRefreshAttempts, then fails", async () => {
    let ticketCalls = 0;
    const rig = makeG3Rig(
      0xe0,
      afterFirst((hello, socket) =>
        socket.deliver(relayReply(hello, nackPayload("TokenExpired", "room ticket has expired"))),
      ),
      {
        autoReconnect: true,
        maxTokenRefreshAttempts: 2,
        reconnectPolicy: { initialDelayMs: 10, jitterRatio: 0 },
        ticket: async () => {
          ticketCalls += 1;
          return `aaa.bbb.ccc${ticketCalls}`;
        },
      },
    );
    try {
      await rig.sync.connect("ws://g3.token-loop");
      rig.relay.sockets[0]!.close();
      assert.deepEqual(rig.manual.scheduledDelays, [10]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 2,
        2000,
        "second attempt after the first TokenExpired",
      );
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 3,
        2000,
        "third attempt after the second TokenExpired",
      );
      assert.deepEqual(rig.manual.scheduledDelays, [10, 20, 40]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.sync.getSnapshot().status === "failed",
        3000,
        "failed once the refresh budget is spent",
      );
      assert.equal(rig.sync.getSnapshot().lastTerminalNack?.code, "TokenExpired");
      assert.equal(ticketCalls, 4);
      assert.equal(rig.relay.sockets.length, 4);
      assert.equal(rig.manual.pendingCount(), 0);
    } finally {
      rig.dispose();
    }
  });

  test("G3.13: maxAttempts 0 disables automatic reconnection: a drop gives disconnected with no timer, and a SlowConsumer Nack on refreshAndReconnect() is terminal", async () => {
    const rig = makeG3Rig(
      0xa8,
      (index, hello, socket, relay) => {
        if (index === 2) {
          socket.deliver(relayReply(hello, nackPayload("SlowConsumer", "outbound queue overflow")));
        } else {
          relay.replyHello(hello, socket);
        }
      },
      { autoReconnect: true, reconnectPolicy: { maxAttempts: 0 } },
    );
    try {
      await rig.sync.connect("ws://g3.max-zero");
      rig.relay.sockets[0]!.close();
      assert.equal(rig.sync.getSnapshot().status, "disconnected");
      assert.equal(rig.sync.getSnapshot().isReconnecting, false);
      assert.equal(rig.manual.pendingCount(), 0);
      assert.deepEqual(rig.manual.scheduledDelays, []);
      await assert.rejects(() => rig.sync.refreshAndReconnect());
      assert.equal(rig.sync.getSnapshot().status, "failed");
      assert.equal(rig.sync.getSnapshot().lastTerminalNack?.code, "SlowConsumer");
      assert.equal(rig.manual.pendingCount(), 0);
      assert.deepEqual(rig.manual.scheduledDelays, []);
    } finally {
      rig.dispose();
    }
  });

  test("G3.14: maxAttempts 1 allows one retry, then the session becomes failed", async () => {
    const rig = makeG3Rig(
      0xd8,
      afterFirst((_hello, socket) => socket.close()),
      {
        autoReconnect: true,
        reconnectPolicy: { initialDelayMs: 40, jitterRatio: 0, maxAttempts: 1 },
      },
    );
    try {
      await rig.sync.connect("ws://g3.one-retry");
      rig.relay.sockets[0]!.close();
      assert.deepEqual(rig.manual.scheduledDelays, [40]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.sync.getSnapshot().status === "failed",
        2000,
        "failed once the single retry is spent",
      );
      await new Promise((resolve) => setTimeout(resolve, 30));
      assert.deepEqual(rig.manual.scheduledDelays, [40]);
      assert.equal(rig.manual.pendingCount(), 0);
      assert.equal(rig.relay.sockets.length, 2);
    } finally {
      rig.dispose();
    }
  });

  test("G3.15: a ticket function that throws a terminal ArcaError gives failed with no second schedule", async () => {
    let ticketCalls = 0;
    const rig = makeG3Rig(0xe8, undefined, {
      autoReconnect: true,
      reconnectPolicy: { initialDelayMs: 20, jitterRatio: 0 },
      ticket: async () => {
        ticketCalls += 1;
        if (ticketCalls === 1) {
          return "aaa.bbb.ccc1";
        }
        throw createArcaError("Unauthorized", "ticket refused");
      },
    });
    try {
      await rig.sync.connect("ws://g3.terminal-ticket");
      rig.relay.sockets[0]!.close();
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.sync.getSnapshot().status === "failed",
        2000,
        "failed when the ticket function throws a terminal code",
      );
      await new Promise((resolve) => setTimeout(resolve, 30));
      assert.equal(ticketCalls, 2);
      assert.equal(rig.manual.scheduledDelays.length, 1);
      assert.equal(rig.manual.pendingCount(), 0);
      assert.equal(rig.relay.sockets.length, 1);
    } finally {
      rig.dispose();
    }
  });

  test("G3.16: a ticket function that throws TokenExpired spends maxTokenRefreshAttempts and then fails instead of retrying for ever", async () => {
    let ticketCalls = 0;
    const rig = makeG3Rig(0xf0, undefined, {
      autoReconnect: true,
      maxTokenRefreshAttempts: 2,
      reconnectPolicy: { initialDelayMs: 10, jitterRatio: 0 },
      ticket: async () => {
        ticketCalls += 1;
        if (ticketCalls === 1) {
          return "aaa.bbb.ccc1";
        }
        throw createArcaError("TokenExpired", "login expired");
      },
    });
    try {
      await rig.sync.connect("ws://g3.ticket-expired");
      rig.relay.sockets[0]!.close();
      assert.deepEqual(rig.manual.scheduledDelays, [10]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 2,
        2000,
        "second attempt after the first TokenExpired",
      );
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 3,
        2000,
        "third attempt after the second TokenExpired",
      );
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.sync.getSnapshot().status === "failed",
        3000,
        "failed once the refresh budget is spent",
      );
      await new Promise((resolve) => setTimeout(resolve, 30));
      // The initial ticket, the two refreshes that the budget allows, and the call that finds the budget spent.
      assert.equal(ticketCalls, 4);
      assert.deepEqual(rig.manual.scheduledDelays, [10, 20, 40]);
      assert.equal(rig.manual.pendingCount(), 0);
      assert.equal(rig.relay.sockets.length, 1);
    } finally {
      rig.dispose();
    }
  });

  test("G3.17: a transport error followed by close on the same socket schedules exactly one reconnect", async () => {
    const rig = makeG3Rig(0x98, undefined, {
      autoReconnect: true,
      reconnectPolicy: { initialDelayMs: 30, jitterRatio: 0 },
    });
    try {
      await rig.sync.connect("ws://g3.error-then-close");
      const socket = rig.relay.sockets[0]!;
      socket.emitError();
      socket.close();
      assert.equal(rig.manual.scheduledDelays.length, 1);
      assert.equal(rig.manual.pendingCount(), 1);
      assert.equal(rig.sync.getSnapshot().status, "connecting");
      assert.equal(rig.sync.getSnapshot().reconnectAttempt, 1);
    } finally {
      rig.dispose();
    }
  });

  test("G3.18: a ProviderUnavailable Nack or a relay Close frame during the catch-up of a reconnect attempt gives connecting, then connected", async () => {
    for (const scenario of ["nack", "close"] as const) {
      const rig = makeG3Rig(
        scenario === "nack" ? 0x38 : 0x48,
        (index, hello, socket, relay) => {
          relay.replyHello(hello, socket);
          if (index === 2) {
            // Delivered right after the ServerHello, so it arrives while the catch-up exchange is active.
            socket.deliver(
              scenario === "nack"
                ? {
                    ...relayReply(hello, nackPayload("ProviderUnavailable", "storage hiccup")),
                    requestId: null,
                  }
                : createCloseFrame({
                    sessionIdHex: hello.sessionIdHex,
                    documentIdHex: hello.documentIdHex,
                    scopeIdHex: hello.scopeIdHex!,
                  }),
            );
          }
        },
        { autoReconnect: true, reconnectPolicy: { initialDelayMs: 50, jitterRatio: 0 } },
      );
      try {
        await rig.sync.connect(`ws://g3.catch-up-${scenario}`);
        rig.relay.sockets[0]!.close();
        // The relay lacks this change, so the next handshake needs a catch-up exchange.
        rig.clientDoc.insertText(rig.textIdHex, 4, "-A");
        assert.deepEqual(rig.manual.scheduledDelays, [50], scenario);
        assert.equal(rig.manual.flushNext(), true, scenario);
        await waitForCondition(
          () => rig.manual.scheduledDelays.length === 2,
          2000,
          `${scenario}: the catch-up loss schedules the next attempt`,
        );
        assert.equal(rig.sync.getSnapshot().status, "connecting", scenario);
        assert.equal(rig.manual.flushNext(), true, scenario);
        await waitForCondition(
          () =>
            rig.sync.getSnapshot().status === "connected" &&
            rig.clientDoc.pendingOutboundChangeCount() === 0 &&
            rig.sync.getSnapshot().inFlightRequestCount === 0,
          3000,
          `${scenario}: reconnected with the queue flushed`,
        );
        assert.equal(rig.sync.getSnapshot().reconnectCount, 1, scenario);
        assert.equal(rig.statuses.includes("failed"), false, scenario);
      } finally {
        rig.dispose();
      }
    }
  });

  test("G3.19: an InvalidHello Nack at the handshake of a reconnect (the old socket still holds the session_id) is retried, not terminal", async () => {
    const rig = makeG3Rig(
      0x68,
      (index, hello, socket, relay) => {
        if (index === 2) {
          socket.deliver(
            relayReply(hello, nackPayload("InvalidHello", "duplicate live session_id is not allowed")),
          );
        } else {
          relay.replyHello(hello, socket);
        }
      },
      { autoReconnect: true, reconnectPolicy: { initialDelayMs: 100, jitterRatio: 0 } },
    );
    try {
      await rig.sync.connect("ws://g3.invalid-hello");
      rig.relay.sockets[0]!.close();
      assert.deepEqual(rig.manual.scheduledDelays, [100]);
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.manual.scheduledDelays.length === 2,
        2000,
        "the InvalidHello Nack schedules the next attempt",
      );
      assert.equal(rig.sync.getSnapshot().status, "connecting");
      assert.equal(rig.manual.flushNext(), true);
      await waitForCondition(
        () => rig.sync.getSnapshot().status === "connected",
        3000,
        "reconnected on socket 3",
      );
      const snapshot = rig.sync.getSnapshot();
      assert.equal(snapshot.reconnectCount, 1);
      assert.equal(snapshot.lastTerminalNack, null);
      assert.equal(rig.statuses.includes("failed"), false);
    } finally {
      rig.dispose();
    }
  });
});

describe("Wave 1: Scope Policy (ADR-0027 + Addition B), Capabilities (ADR-0028), Media (ADR-0023 Amd. 1), and Structural Authz (SPEC-013)", () => {
  const wave1SectionManifest = manifestJsonToCborValue({
    manifest_format: 1,
    type_id: "com.example.section",
    schema_version: 1,
    state_profile: "core.generic.v1",
    fields: {
      section_key: {
        kind: "profile_state",
        state_class: "replicated",
        required: true,
        immutable: true,
        unique_among_siblings: true,
        value_schema: { type: "text", max_bytes: 64 },
      },
    },
    slots: {
      content: {
        allowed_definitions: [],
        allowed_capabilities: ["core.flow-block"],
        min: 0,
        max: null,
      },
    },
    commands: [],
    anchors: [],
    capabilities: [],
    migration_policy: "explicit_only",
  });

  const wave1FlowCardManifest = manifestJsonToCborValue({
    manifest_format: 1,
    type_id: "com.example.flow-card",
    schema_version: 1,
    state_profile: "core.generic.v1",
    fields: {
      text: {
        kind: "owned_resource",
        state_class: "replicated",
        required: true,
        primitive: "RText",
        text_policy: "rich",
        allowed_marks: ["core.bold"],
        allowed_inlines: [],
      },
    },
    slots: {},
    commands: [],
    anchors: [],
    capabilities: ["core.flow-block"],
    migration_policy: "explicit_only",
  });

  const wave1NonFlowManifest = manifestJsonToCborValue({
    manifest_format: 1,
    type_id: "com.example.non-flow",
    schema_version: 1,
    state_profile: "core.generic.v1",
    fields: {},
    slots: {},
    commands: [],
    anchors: [],
    capabilities: [],
    migration_policy: "explicit_only",
  });

  const samplePolicy: ScopePolicyV1Input = {
    scopeRoot: {
      allowedDefinitions: [{ typeId: "com.example.section", schemaVersion: 1 }],
      max: 16,
      leading: {
        max: 2,
        entries: [
          {
            definition: { typeId: "core.heading", schemaVersion: 1 },
            fieldEquals: { level: Cbor.int(1) },
          },
          {
            definition: { typeId: "core.paragraph", schemaVersion: 1 },
            emptyTexts: ["text"],
          },
        ],
      },
    },
    protectedDefinitions: [
      {
        definition: { typeId: "com.example.section", schemaVersion: 1 },
        protectedActions: ["tombstone", "create", "restore", "attach", "move", "detach"],
        protectedFields: ["section_key"],
      },
    ],
    textPolicyOverrides: [
      {
        definition: { typeId: "core.heading", schemaVersion: 1 },
        field: "text",
        allowedMarks: ["core.bold"],
        allowedInlines: [],
      },
    ],
  };

  test("Wave 1A: room ticket structural permission, scope-policy codec, local authoring privileges, PermissionDenied (4/0), and worker parity", async () => {
    // 1. SPEC-013 room ticket permissions include "structural".
    assert.deepEqual(ARCANINE_ROOM_TICKET_PERMISSIONS, [
      "read",
      "write",
      "comment",
      "seal",
      "presence",
      "structural",
    ]);
    assert.equal(isArcaRoomTicketPermission("structural"), true);
    assert.equal(isArcaRoomTicketPermission("admin"), false);
    assert.deepEqual(validateArcaRoomTicketPermissions(["read", "write", "structural"]), [
      "read",
      "write",
      "structural",
    ]);
    assert.throws(
      () => validateArcaRoomTicketPermissions([]),
      (err: unknown) => isArcaError(err) && err.code === "InvalidRoomTicket",
    );
    assert.throws(
      () => validateArcaRoomTicketPermissions(["read", "superuser"]),
      (err: unknown) => isArcaError(err) && err.code === "InvalidRoomTicket",
    );
    assert.equal(isTransientNackCode("PolicyRefused"), false);
    assert.equal(isTransientNackCode("PermissionDenied"), false);

    // 2. Canonical CBOR encode/decode + strict rejection of malformed scope-policy-v1.
    const encodedPolicy = encodeScopePolicyV1(samplePolicy);
    const decodedPolicy = decodeScopePolicyV1(encodedPolicy);
    assert.deepEqual(decodedPolicy.protectedDefinitions[0]!.protectedActions, [
      "attach",
      "create",
      "detach",
      "move",
      "restore",
      "tombstone",
    ]);
    assert.deepEqual(decodedPolicy.textPolicyOverrides[0]!.allowedMarks, ["core.bold"]);
    assert.deepEqual(decodedPolicy.textPolicyOverrides[0]!.allowedInlines, []);
    assert.deepEqual(
      decodedPolicy.scopeRoot?.leading?.entries[0]?.fieldEquals.get("level"),
      Cbor.uint(1),
    );
    assert.deepEqual(decodedPolicy.scopeRoot?.leading?.entries[1]?.emptyTexts, ["text"]);
    // Round-trip via encodeScopePolicyV1(decodedPolicy) is byte-identical.
    assert.equal(
      bytesToHex(encodeScopePolicyV1(decodedPolicy)),
      bytesToHex(encodedPolicy),
    );
    // Strict decoder rejects empty policy and unsorted protected_actions.
    assert.throws(
      () => decodeScopePolicyV1(encodeCborValue(Cbor.map([]))),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    assert.throws(
      () =>
        decodeScopePolicyV1(
          encodeCborValue(
            Cbor.map([
              [
                Cbor.text("protected_definitions"),
                Cbor.array([
                  Cbor.map([
                    [
                      Cbor.text("definition"),
                      Cbor.map([
                        [Cbor.text("type_id"), Cbor.text("com.example.section")],
                        [Cbor.text("schema_version"), Cbor.uint(1)],
                      ]),
                    ],
                    [
                      Cbor.text("protected_actions"),
                      Cbor.array([Cbor.text("create"), Cbor.text("attach")]),
                    ],
                  ]),
                ]),
              ],
            ]),
          ),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    // Tag 9 query encoding is [9] -> 8109.
    assert.equal(bytesToHex(encodeReadQuery({ kind: "scopePolicy" })), "8109");

    // 3. ArcaRuntime & ArcaDocumentSession authoring privileges + PermissionDenied (status 4, subcode 0).
    const session = ArcaDocumentSession.create({
      documentIdHex: idHex(0x81),
      scopeIdHex: idHex(0x82),
      actorIdHex: idHex(0x83),
    });
    const worker = new ArcaWorkerRuntimeClient();
    try {
      assert.equal(session.hasStructuralPrivilege(), false);
      assert.equal(session.readScopePolicy(), null);
      assert.throws(
        () => session.setScopePolicy(samplePolicy),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "PermissionDenied" &&
          err.status === 4 &&
          err.subcode === 0,
      );

      session.setAuthoringPrivileges(true);
      assert.equal(session.hasStructuralPrivilege(), true);
      session.setScopePolicy(samplePolicy);

      const readState = session.readScopePolicy();
      assert.ok(readState !== null);
      assert.equal(readState.entries.length, 1);
      assert.equal(readState.entries[0]!.operationId.actorIdHex, idHex(0x83));
      assert.deepEqual(readState.effective, decodedPolicy);

      // Append custom definitions and verify effectiveRegistry decodes Wave 1 manifest fields.
      session.transactHostCommand(
        false,
        encodeHostStep({
          kind: "appendRegistryDefinitions",
          definitions: [wave1SectionManifest, wave1FlowCardManifest, wave1NonFlowManifest],
        }),
      );
      const effReg = session.effectiveRegistry();
      assert.ok(effReg.some((e) => e.typeId === "com.example.section"));
      assert.ok(effReg.some((e) => e.typeId === "com.example.flow-card"));

      const sectionDef = session.resolveDefinition("com.example.section", 1);
      // With structural privilege, creating com.example.section succeeds.
      const createdSection = session.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: sectionDef,
          initialFields: [["section_key", Cbor.text("overview")]],
          references: [],
        }),
      );
      assert.equal(createdSection.created[0]!.kind, "component");

      // Dropping structural privilege blocks creating protected com.example.section with PermissionDenied (4/0).
      session.setAuthoringPrivileges(false);
      assert.equal(session.hasStructuralPrivilege(), false);
      assert.throws(
        () =>
          session.transactHostCommand(
            true,
            encodeHostStep({
              kind: "createComponent",
              definition: sectionDef,
              initialFields: [["section_key", Cbor.text("unauthorized")]],
              references: [],
            }),
          ),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "PermissionDenied" &&
          err.status === 4 &&
          err.subcode === 0,
      );

      // 4. Worker client parity for setAuthoringPrivileges / hasStructuralPrivilege / readScopePolicy.
      const wasmBytes = new Uint8Array(readFileSync(WEB_WASM_BIN_PATH));
      await worker.initSync(wasmBytes);
      await worker.create("w1-rt", {
        documentIdHex: idHex(0x84),
        scopeIdHex: idHex(0x85),
        actorIdHex: idHex(0x86),
      });
      assert.equal(await worker.hasStructuralPrivilege("w1-rt"), false);
      assert.equal(await worker.readScopePolicy("w1-rt"), null);
      await worker.setAuthoringPrivileges("w1-rt", true);
      assert.equal(await worker.hasStructuralPrivilege("w1-rt"), true);
      await worker.transactHostCommand(
        "w1-rt",
        false,
        encodeHostStep(setScopePolicyStep(samplePolicy)),
      );
      const workerPolicy = await worker.readScopePolicy("w1-rt");
      assert.ok(workerPolicy !== null);
      assert.deepEqual(workerPolicy.effective, decodedPolicy);
    } finally {
      session.free();
      await worker.close();
    }

    // 5. Verify both browser.bundle.mjs and WASM-free client.bundle.mjs export Wave 1 helpers.
    const clientBundleMod = (await import(
      pathToFileURL(join(__dirname, "../dist/client.bundle.mjs")).href
    )) as Record<string, unknown>;
    const browserBundleMod = (await import(
      pathToFileURL(join(__dirname, "../dist/browser.bundle.mjs")).href
    )) as Record<string, unknown>;
    for (const mod of [clientBundleMod, browserBundleMod]) {
      assert.equal(typeof mod.setScopePolicyStep, "function");
      assert.equal(typeof mod.encodeScopePolicyV1, "function");
      assert.equal(typeof mod.decodeScopePolicyV1, "function");
      assert.equal(typeof mod.decodeScopePolicyView, "function");
      assert.equal(typeof mod.isArcaRoomTicketPermission, "function");
      assert.equal(typeof mod.validateArcaRoomTicketPermissions, "function");
      assert.ok(Array.isArray(mod.ARCANINE_ROOM_TICKET_PERMISSIONS));
    }
  });

  test("Wave 1B: live authenticated relay E2E — structural ticket, PolicyRefused (duplicate key, Addition B h2 & leading paragraph, mark override), Item 2 flow-block in callout, Item 3 media fields", async () => {
    const docHex = "d1".repeat(16);
    const scopeHex = "d2".repeat(16);
    const secret = "arcanine-wave1-live-relay-hs256-secret-key-at-least-32-bytes!";
    const nowSec = Math.floor(Date.now() / 1000);

    const relay = await startLiveRelayServer(
      docHex,
      scopeHex,
      [
        "--require-auth",
        "--auth-hs256-secret-env",
        "ARCANINE_WAVE1_HS256_SECRET",
        "--auth-clock-skew-secs",
        "0",
      ],
      { ARCANINE_WAVE1_HS256_SECRET: secret },
    );

    const structuralTicket = mintTestRoomTicketHs256(secret, {
      sub: "seeder-admin",
      doc: docHex,
      scope: scopeHex,
      perms: ["read", "write", "structural"],
      exp: nowSec + 300,
    });
    const writerTicket = mintTestRoomTicketHs256(secret, {
      sub: "ordinary-writer",
      doc: docHex,
      scope: scopeHex,
      perms: ["read", "write"],
      exp: nowSec + 300,
    });

    const thinAdmin = new ArcaThinClient({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      ticket: structuralTicket,
    });
    const thinWriter = new ArcaThinClient({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      ticket: writerTicket,
    });
    const embeddedWriterDoc = ArcaDocumentSession.create({
      documentIdHex: docHex,
      scopeIdHex: scopeHex,
      actorIdHex: "e1".repeat(16),
    });
    let embeddedSocketCalls = 0;
    const embeddedWriterSync = new ArcaRelaySyncSession({
      sessionIdHex: "e2".repeat(16),
      document: embeddedWriterDoc,
      ticket: writerTicket,
      autoReconnect: true,
      webSocketFactory: (url, protocols) => {
        embeddedSocketCalls += 1;
        return defaultWebSocketFactory(url, protocols);
      },
    });

    try {
      await thinAdmin.connect(relay.url);
      await thinWriter.connect(relay.url);

      // Initially no scope policy set.
      assert.equal(await thinWriter.readScopePolicy(), null);

      // 1. Write-only ticket CANNOT setScopePolicy (tag 19) -> Forbidden.
      await assert.rejects(
        () => thinWriter.setScopePolicy(samplePolicy),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(await thinWriter.readScopePolicy(), null);

      // 2. Structural ticket sets genesis scope policy -> readable via tag 9 on both clients!
      await thinAdmin.setScopePolicy(samplePolicy);
      const thinPolicy = await thinWriter.readScopePolicy();
      assert.ok(thinPolicy !== null);
      assert.equal(thinPolicy.entries.length, 1);
      assert.deepEqual(
        thinPolicy.effective.protectedDefinitions[0]!.protectedFields,
        ["section_key"],
      );
      assert.deepEqual(
        thinPolicy.effective.textPolicyOverrides[0]!.allowedMarks,
        ["core.bold"],
      );

      // Append Wave 1 custom definitions (section, flow-card, non-flow).
      await thinAdmin.executeStep({
        kind: "appendRegistryDefinitions",
        definitions: [wave1SectionManifest, wave1FlowCardManifest, wave1NonFlowManifest],
      });
      const keys = await thinAdmin.readRegistryKeys();
      const sectionDef = resolveDefinition(keys, "com.example.section", 1);
      const headingDef = resolveDefinition(keys, "core.heading", 1);
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const flowCardDef = resolveDefinition(keys, "com.example.flow-card", 1);
      const nonFlowDef = resolveDefinition(keys, "com.example.non-flow", 1);
      const imageDef = resolveDefinition(keys, "core.image", 1);

      // 3. Write-only ticket CANNOT create protected com.example.section -> Forbidden.
      await assert.rejects(
        () =>
          thinWriter.executeStep({
            kind: "createComponent",
            definition: sectionDef,
            initialFields: [["section_key", Cbor.text("blocked-by-writer")]],
            references: [],
          }),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );

      // 4. Structural ticket seeds leading H1, leading empty paragraph, and section "intro".
      const h1Created = await thinAdmin.executeStep({
        kind: "createComponent",
        definition: headingDef,
        initialFields: [["level", Cbor.int(1)]],
        references: [],
      });
      const h1Id = h1Created.created[0]!.idHex;
      const h1TextId = h1Created.created[1]!.idHex;
      await thinAdmin.executeStep({
        kind: "attachComponent",
        componentIdHex: h1Id,
        target: { kind: "scopeRoot" },
        before: { kind: "start" },
        after: { kind: "end" },
      });
      await thinAdmin.executeStep({
        kind: "insertText",
        textIdHex: h1TextId,
        scalarIndex: 0,
        text: "Document Title",
      });

      const leadParaCreated = await thinAdmin.executeStep({
        kind: "createComponent",
        definition: paraDef,
        initialFields: [],
        references: [],
      });
      const leadParaId = leadParaCreated.created[0]!.idHex;
      const leadParaTextId = leadParaCreated.created[1]!.idHex;
      await thinAdmin.executeStep({
        kind: "attachComponent",
        componentIdHex: leadParaId,
        target: { kind: "scopeRoot" },
        before: { kind: "component", componentIdHex: h1Id },
        after: { kind: "end" },
      });

      const introCreated = await thinAdmin.executeStep({
        kind: "createComponent",
        definition: sectionDef,
        initialFields: [["section_key", Cbor.text("intro")]],
        references: [],
      });
      const introId = introCreated.created[0]!.idHex;
      await thinAdmin.executeStep({
        kind: "attachComponent",
        componentIdHex: introId,
        target: { kind: "scopeRoot" },
        before: { kind: "component", componentIdHex: leadParaId },
        after: { kind: "end" },
      });

      // 5. PolicyRefused cases (zero persistence on relay):
      const hashBeforeRefusals = (await thinAdmin.readChildren({ kind: "scopeRoot" })).join(",");
      assert.equal(hashBeforeRefusals, [h1Id, leadParaId, introId].join(","));

      // 5a. Duplicate section_key ("intro") -> PolicyRefused!
      const dupSection = await thinAdmin.executeStep({
        kind: "createComponent",
        definition: sectionDef,
        initialFields: [["section_key", Cbor.text("intro")]],
        references: [],
      });
      await assert.rejects(
        () =>
          thinAdmin.executeStep({
            kind: "attachComponent",
            componentIdHex: dupSection.created[0]!.idHex,
            target: { kind: "scopeRoot" },
            before: { kind: "component", componentIdHex: introId },
            after: { kind: "end" },
          }),
        (err: unknown) => isArcaError(err) && err.code === "PolicyRefused",
      );

      // 5b. Addition B: H2 heading at scope root (only level=1 allowed in leading) -> PolicyRefused!
      const h2Created = await thinWriter.executeStep({
        kind: "createComponent",
        definition: headingDef,
        initialFields: [["level", Cbor.int(2)]],
        references: [],
      });
      await assert.rejects(
        () =>
          thinWriter.executeStep({
            kind: "attachComponent",
            componentIdHex: h2Created.created[0]!.idHex,
            target: { kind: "scopeRoot" },
            before: { kind: "start" },
            after: { kind: "component", componentIdHex: h1Id },
          }),
        (err: unknown) => isArcaError(err) && err.code === "PolicyRefused",
      );

      // 5c. Addition B: inserting text into empty_texts leading paragraph -> PolicyRefused!
      await assert.rejects(
        () =>
          thinWriter.executeStep({
            kind: "insertText",
            textIdHex: leadParaTextId,
            scalarIndex: 0,
            text: "illegal text in empty leading paragraph",
          }),
        (err: unknown) => isArcaError(err) && err.code === "PolicyRefused",
      );
      assert.equal((await thinWriter.readText(leadParaTextId)).visible, "");

      // 5d. text_policy_overrides: core.bold allowed on H1, core.italic refused with PolicyRefused!
      await thinWriter.executeStep({
        kind: "setMark",
        textIdHex: h1TextId,
        startScalar: 0,
        endScalar: 8,
        key: "core.bold",
        value: Cbor.bool(true),
        boundaryMode: "Expanding",
      });
      await assert.rejects(
        () =>
          thinWriter.executeStep({
            kind: "setMark",
            textIdHex: h1TextId,
            startScalar: 0,
            endScalar: 8,
            key: "core.italic",
            value: Cbor.bool(true),
            boundaryMode: "Expanding",
          }),
        (err: unknown) => isArcaError(err) && err.code === "PolicyRefused",
      );

      // 6. Item 2 (ADR-0028): custom block with "core.flow-block" attaches inside core.callout.content!
      const calloutCreated = await thinWriter.executeStep({
        kind: "createComponent",
        definition: calloutDef,
        initialFields: [],
        references: [],
      });
      const calloutId = calloutCreated.created[0]!.idHex;
      await thinWriter.executeStep({
        kind: "attachComponent",
        componentIdHex: calloutId,
        target: { kind: "slot", parentIdHex: introId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      });

      const flowCardCreated = await thinWriter.executeStep({
        kind: "createComponent",
        definition: flowCardDef,
        initialFields: [],
        references: [],
      });
      const flowCardId = flowCardCreated.created[0]!.idHex;
      await thinWriter.executeStep({
        kind: "attachComponent",
        componentIdHex: flowCardId,
        target: { kind: "slot", parentIdHex: calloutId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      });
      assert.deepEqual(
        await thinWriter.readChildren({
          kind: "slot",
          parentIdHex: calloutId,
          slot: "content",
        }),
        [flowCardId],
      );

      // Non-flow custom block is rejected in core.callout.content.
      const nonFlowCreated = await thinWriter.executeStep({
        kind: "createComponent",
        definition: nonFlowDef,
        initialFields: [],
        references: [],
      });
      await assert.rejects(
        () =>
          thinWriter.executeStep({
            kind: "attachComponent",
            componentIdHex: nonFlowCreated.created[0]!.idHex,
            target: { kind: "slot", parentIdHex: calloutId, slot: "content" },
            before: { kind: "component", componentIdHex: flowCardId },
            after: { kind: "end" },
          }),
        (err: unknown) => isArcaError(err),
      );

      // 7. Item 3 (ADR-0023 Amd. 1): core.image alt, asset_ref, and width: "50%" & decorative alt: "".
      const imageCreated = await thinWriter.executeStep({
        kind: "createComponent",
        definition: imageDef,
        initialFields: [
          ["alt", Cbor.text("Hero diagram")],
          ["asset_ref", Cbor.text("asset://hero-1")],
          ["width", Cbor.text("50%")],
        ],
        references: [],
      });
      const imageId = imageCreated.created[0]!.idHex;
      await thinWriter.executeStep({
        kind: "attachComponent",
        componentIdHex: imageId,
        target: { kind: "slot", parentIdHex: calloutId, slot: "content" },
        before: { kind: "component", componentIdHex: flowCardId },
        after: { kind: "end" },
      });
      const imgView = await thinWriter.readComponent(imageId);
      assert.deepEqual(imgView.fields.get("alt"), {
        kind: "value",
        isSet: true,
        value: Cbor.text("Hero diagram"),
      });
      assert.deepEqual(imgView.fields.get("asset_ref"), {
        kind: "value",
        isSet: true,
        value: Cbor.text("asset://hero-1"),
      });
      assert.deepEqual(imgView.fields.get("width"), {
        kind: "value",
        isSet: true,
        value: Cbor.text("50%"),
      });

      const decorativeImg = await thinWriter.executeStep({
        kind: "createComponent",
        definition: imageDef,
        initialFields: [
          ["alt", Cbor.text("")],
          ["width", Cbor.text("480")],
        ],
        references: [],
      });
      const decoView = await thinWriter.readComponent(decorativeImg.created[0]!.idHex);
      assert.deepEqual(decoView.fields.get("alt"), {
        kind: "value",
        isSet: true,
        value: Cbor.text(""),
      });

      // 8. Embedded replica without "structural" ticket attempting protected create -> terminal Forbidden, 0 reconnect loop!
      await embeddedWriterSync.connect(relay.url);
      assert.ok(embeddedWriterDoc.readScopePolicy() !== null);
      embeddedWriterDoc.setAuthoringPrivileges(true);
      embeddedWriterDoc.transactHostCommand(
        true,
        encodeHostStep({
          kind: "createComponent",
          definition: sectionDef,
          initialFields: [["section_key", Cbor.text("spoofed-local")]],
          references: [],
        }),
      );
      await waitForCondition(
        () =>
          embeddedWriterSync.getSnapshot().status === "failed" &&
          embeddedWriterSync.getSnapshot().lastTerminalNack?.code === "Forbidden",
        5000,
        "embedded writer fails terminally with Forbidden on protected definition without structural ticket",
      );
      assert.equal(
        embeddedSocketCalls,
        1,
        "Forbidden on structural violation must never trigger reconnect loop",
      );
    } finally {
      embeddedWriterSync.dispose();
      embeddedWriterDoc.free();
      thinAdmin.disconnect();
      thinWriter.disconnect();
      await relay.close();
    }
  });
});

describe("Wave 0 Item 11 & Item 13: Deferred state_hash and single-binary WASM dist layout", () => {
  test("ArcaRuntime deferred-hash methods produce byte-identical changes, patches, and on-demand stateHashHex to eager methods", () => {
    const docId = idHex(0x71);
    const scopeId = idHex(0x72);
    const authorId = idHex(0x73);
    const peerId = idHex(0x74);

    const eager = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: authorId,
    });
    const deferred = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: authorId,
    });
    const peerEager = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: peerId,
    });
    const peerDeferred = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: peerId,
    });

    try {
      const createCmd = encodeHostStep(createRootTextStep());
      const eCreate = eager.transactHostCommand(true, createCmd);
      const dCreate = deferred.transactHostCommandDeferredHash(true, createCmd);
      assert.equal(dCreate.changeIdHex, eCreate.changeIdHex);
      assert.deepEqual(dCreate.outboundChange, eCreate.outboundChange);
      assert.deepEqual(dCreate.patchesBytes, eCreate.patchesBytes);
      assert.deepEqual(dCreate.createdBytes, eCreate.createdBytes);
      const textIdHex = dCreate.created[0]!.idHex;
      assert.equal(deferred.stateHashHex(), eCreate.stateHashHex);

      eager.closeUndoGroup();
      deferred.closeUndoGroup();
      const txE = eager.beginTransaction(true);
      const txD = deferred.beginTransaction(true);
      eager.executeCommand(txE, {
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: "hello",
      });
      deferred.executeCommand(txD, {
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: "hello",
      });
      const eTx = eager.commitTransaction(txE);
      const dTx = deferred.commitTransactionDeferredHash(txD);
      assert.equal(dTx.changeIdHex, eTx.changeIdHex);
      assert.deepEqual(dTx.outboundChange, eTx.outboundChange);
      assert.deepEqual(dTx.patchesBytes, eTx.patchesBytes);
      assert.equal(deferred.stateHashHex(), eTx.stateHashHex);

      eager.closeUndoGroup();
      deferred.closeUndoGroup();
      const eBatch = eager.transact(true, [
        { kind: "insertText", textIdHex, scalarIndex: 5, text: " deferred" },
      ]);
      const dBatch = deferred.transactDeferredHash(true, [
        { kind: "insertText", textIdHex, scalarIndex: 5, text: " deferred" },
      ]);
      assert.equal(dBatch.changeIdHex, eBatch.changeIdHex);
      assert.deepEqual(dBatch.outboundChange, eBatch.outboundChange);
      assert.deepEqual(dBatch.patchesBytes, eBatch.patchesBytes);
      assert.equal(deferred.stateHashHex(), eBatch.stateHashHex);

      const eUndo = eager.undoSession()!;
      const dUndo = deferred.undoSessionDeferredHash()!;
      assert.equal(dUndo.changeIdHex, eUndo.changeIdHex);
      assert.deepEqual(dUndo.outboundChange, eUndo.outboundChange);
      assert.equal(deferred.stateHashHex(), eUndo.stateHashHex);

      const eRedo = eager.redoSession()!;
      const dRedo = deferred.redoSessionDeferredHash()!;
      assert.equal(dRedo.changeIdHex, eRedo.changeIdHex);
      assert.deepEqual(dRedo.outboundChange, eRedo.outboundChange);
      assert.equal(deferred.stateHashHex(), eRedo.stateHashHex);

      const eUndoChange = eager.undoChange(eRedo.changeIdHex);
      const dUndoChange = deferred.undoChangeDeferredHash(dRedo.changeIdHex);
      assert.equal(dUndoChange.changeIdHex, eUndoChange.changeIdHex);
      assert.deepEqual(dUndoChange.outboundChange, eUndoChange.outboundChange);
      assert.equal(deferred.stateHashHex(), eUndoChange.stateHashHex);

      const projStep = encodeHostStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 5,
        text: "!",
      });
      const eCur = eager.projectionCursor();
      const dCur = deferred.projectionCursor();
      const eProj = eager.transactProjectedHostCommand(
        eCur.instanceIdHex,
        eCur.revision,
        true,
        projStep,
      );
      const dProj = deferred.transactProjectedHostCommandDeferredHash(
        dCur.instanceIdHex,
        dCur.revision,
        true,
        projStep,
      );
      assert.equal(dProj.commit.changeIdHex, eProj.commit.changeIdHex);
      assert.deepEqual(dProj.commit.outboundChange, eProj.commit.outboundChange);
      assert.deepEqual(dProj.commit.patchesBytes, eProj.commit.patchesBytes);
      assert.equal(deferred.stateHashHex(), eProj.commit.stateHashHex);

      const eApply1 = peerEager.applyChange(dCreate.outboundChange);
      const dApply1 = peerDeferred.applyChangeDeferredHash(dCreate.outboundChange);
      assert.equal(dApply1.acceptedChanges, eApply1.acceptedChanges);
      assert.deepEqual(dApply1.patchesBytes, eApply1.patchesBytes);
      assert.equal(peerDeferred.stateHashHex(), eApply1.stateHashHex);

      const midChanges = [dTx.outboundChange, dBatch.outboundChange, dUndo.outboundChange];
      const eApplyMid = peerEager.applyChanges(midChanges);
      const dApplyMid = peerDeferred.applyChangesDeferredHash(midChanges);
      assert.equal(dApplyMid.acceptedChanges, eApplyMid.acceptedChanges);
      assert.deepEqual(dApplyMid.patchesBytes, eApplyMid.patchesBytes);
      assert.equal(peerDeferred.stateHashHex(), eApplyMid.stateHashHex);

      const tailChanges = [
        dRedo.outboundChange,
        dUndoChange.outboundChange,
        dProj.commit.outboundChange,
      ];
      const eApplyTail = peerEager.applyChangesProjected(tailChanges);
      const dApplyTail = peerDeferred.applyChangesProjectedDeferredHash(tailChanges);
      assert.equal(dApplyTail.apply.acceptedChanges, eApplyTail.apply.acceptedChanges);
      assert.deepEqual(dApplyTail.apply.patchesBytes, eApplyTail.apply.patchesBytes);
      assert.equal(peerDeferred.stateHashHex(), deferred.stateHashHex());
      assert.equal(peerDeferred.visibleText(textIdHex), "hello!");
    } finally {
      eager.free();
      deferred.free();
      peerEager.free();
      peerDeferred.free();
    }
  });

  test("ArcaDocumentSession deferred mode avoids eager hashing, caches explicit stateHashHex(), and eager mode preserves legacy per-edit hashing", () => {
    const ids = runtimeIds(0x75, 0x76, 0x77);
    const rtDeferred = ArcaRuntime.create(ids);
    const origStateHash = rtDeferred.stateHashHex.bind(rtDeferred);
    let deferredHashCalls = 0;
    rtDeferred.stateHashHex = () => {
      deferredHashCalls += 1;
      return origStateHash();
    };

    const deferredSession = new ArcaDocumentSession(rtDeferred, ids);
    const eagerSession = ArcaDocumentSession.create(ids, undefined, {
      hashMode: "eager",
    });

    try {
      assert.equal(deferredSession.hashMode, "deferred");
      assert.equal(eagerSession.hashMode, "eager");
      assert.equal(deferredHashCalls, 0);
      assert.equal(deferredSession.getSnapshot().stateHashHex, null);
      assert.equal(typeof eagerSession.getSnapshot().stateHashHex, "string");
      assert.equal(eagerSession.getSnapshot().stateHashHex!.length, 64);

      const patchEvents: ArcaPatchStreamEvent[] = [];
      const unsub = deferredSession.subscribePatches((ev) => patchEvents.push(ev));

      const dRoot = deferredSession.createRootText();
      const eRoot = eagerSession.createRootText();
      const textIdHex = dRoot.created[0]!.idHex;
      assert.equal(dRoot.stateHashHex, null);
      assert.equal(typeof eRoot.stateHashHex, "string");

      deferredSession.closeUndoGroup();
      eagerSession.closeUndoGroup();
      deferredSession.insertText(textIdHex, 0, "typing");
      eagerSession.insertText(textIdHex, 0, "typing");
      deferredSession.setMark(textIdHex, 0, 6, "core.bold", true, "Expanding");
      eagerSession.setMark(textIdHex, 0, 6, "core.bold", true, "Expanding");
      deferredSession.createParagraph(0);
      eagerSession.createParagraph(0);

      const txD = deferredSession.beginTransaction(true);
      deferredSession.executeCommand(txD, {
        kind: "insertText",
        textIdHex,
        scalarIndex: 6,
        text: " fast",
      });
      deferredSession.abortTransaction(txD);

      deferredSession.undoSession();
      eagerSession.undoSession();
      deferredSession.redoSession();
      eagerSession.redoSession();

      unsub();
      assert.equal(
        deferredHashCalls,
        0,
        "deferred mode must execute 0 runtime.stateHashHex() calls across local mutations, abort, undo, and redo",
      );
      assert.equal(deferredSession.getSnapshot().stateHashHex, null);
      assert.ok(patchEvents.every((ev) => ev.stateHashHex === null));

      const snapBeforeHash = deferredSession.getSnapshot();
      let stateNotifDuringHash = 0;
      const offState = deferredSession.subscribe(() => {
        stateNotifDuringHash += 1;
      });
      const computedHash = deferredSession.stateHashHex();
      offState();
      assert.equal(deferredHashCalls, 1);
      assert.equal(computedHash, eagerSession.stateHashHex());
      assert.equal(
        Object.is(deferredSession.getSnapshot(), snapBeforeHash),
        true,
        "stateHashHex() must be purely read-only and never replace getSnapshot() identity out-of-band",
      );
      assert.equal(
        deferredSession.getSnapshot().stateHashHex,
        null,
        "deferred getSnapshot().stateHashHex must stay null across read-only stateHashHex()",
      );
      assert.equal(
        stateNotifDuringHash,
        0,
        "stateHashHex() must not emit state listener notifications",
      );
      // Repeated reads hit private cache without replacing snapshot identity
      assert.equal(deferredSession.stateHashHex(), computedHash);
      assert.equal(deferredHashCalls, 1);
      assert.equal(Object.is(deferredSession.getSnapshot(), snapBeforeHash), true);

      // Draining outbound changes in deferred mode still keeps getSnapshot().stateHashHex === null
      deferredSession.drainOutboundChanges();
      assert.equal(deferredSession.getSnapshot().stateHashHex, null);

      // Next mutation invalidates cached hash without computing a new one
      deferredSession.insertText(textIdHex, 6, "!");
      eagerSession.insertText(textIdHex, 6, "!");
      assert.equal(deferredHashCalls, 1);
      assert.equal(deferredSession.getSnapshot().stateHashHex, null);
      const snapBeforeSecondHash = deferredSession.getSnapshot();
      assert.equal(deferredSession.stateHashHex(), eagerSession.stateHashHex());
      assert.equal(deferredHashCalls, 2);
      assert.equal(
        Object.is(deferredSession.getSnapshot(), snapBeforeSecondHash),
        true,
      );
      assert.equal(deferredSession.getSnapshot().stateHashHex, null);

      // replaceFromSnapshot updates the private hash cache without leaving stale hash and keeps deferred snapshot pure
      const freshSnapBytes = eagerSession.snapshot().snapshotBlobBytes;
      const replaceRes = deferredSession.replaceFromSnapshot(freshSnapBytes);
      assert.equal(replaceRes.finalStateHashHex, eagerSession.stateHashHex());
      assert.equal(deferredSession.getSnapshot().stateHashHex, null);
      const snapAfterReplace = deferredSession.getSnapshot();
      assert.equal(deferredSession.stateHashHex(), eagerSession.stateHashHex());
      assert.equal(Object.is(deferredSession.getSnapshot(), snapAfterReplace), true);
    } finally {
      deferredSession.free();
      eagerSession.free();
    }
  });

  test("ArcaRelaySyncSession with default deferred ArcaDocumentSession avoids per-edit hashing over live arca9-relay and converges bit-for-bit", async () => {
    const relay = await startMultiRoomLiveRelayServer();
    const docId = idHex(0x78);
    const scopeId = idHex(0x79);

    const rtA = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x7a),
    });
    const rtB = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x7b),
    });
    const origHashA = rtA.stateHashHex.bind(rtA);
    const origHashB = rtB.stateHashHex.bind(rtB);
    let hashCallsA = 0;
    let hashCallsB = 0;
    rtA.stateHashHex = () => {
      hashCallsA += 1;
      return origHashA();
    };
    rtB.stateHashHex = () => {
      hashCallsB += 1;
      return origHashB();
    };

    const docA = new ArcaDocumentSession(rtA);
    const docB = new ArcaDocumentSession(rtB);
    const syncA = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x7c),
      document: docA,
    });
    const syncB = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x7d),
      document: docB,
    });

    try {
      await syncA.connect(relay.url);
      await syncB.connect(relay.url);

      // Reset counters after handshake sync boundaries.
      hashCallsA = 0;
      hashCallsB = 0;

      const rootCommit = docA.createRootText();
      const textIdHex = rootCommit.created[0]!.idHex;
      for (let i = 0; i < 10; i += 1) {
        docA.insertText(textIdHex, i, String(i));
      }

      await waitForCondition(
        () => docB.visibleText(textIdHex) === "0123456789",
        5000,
        "deferred replica B receives all live edits from A",
      );
      await waitForCondition(
        () =>
          syncA.getSnapshot().inFlightRequestCount === 0 &&
          docA.pendingOutboundChangeCount() === 0,
        5000,
        "deferred replica A drains all outbound changes",
      );

      assert.equal(
        hashCallsA,
        0,
        "replica A must not compute stateHashHex during live interactive edits and acks",
      );
      assert.equal(
        hashCallsB,
        0,
        "replica B must not compute stateHashHex during live fanout ChangeBatch delivery",
      );
      assert.equal(syncA.getSnapshot().localStateHashHex, null);
      assert.equal(syncB.getSnapshot().localStateHashHex, null);

      const finalHashA = docA.stateHashHex();
      const finalHashB = docB.stateHashHex();
      assert.equal(finalHashA, finalHashB);
      assert.equal(hashCallsA, 1);
      assert.equal(hashCallsB, 1);
    } finally {
      syncA.dispose();
      syncB.dispose();
      docA.free();
      docB.free();
      await relay.close();
    }
  });

  test("Item 13 single-binary dist layout emits exactly one collab_wasm_bg.wasm and zero ../generated/ references in dist/index.js", () => {
    const distDir = join(__dirname, "../dist");
    assert.equal(existsSync(join(distDir, "collab_wasm_bg.wasm")), true);
    assert.equal(existsSync(join(distDir, "esm/collab_wasm_bg.wasm")), false);
    assert.equal(existsSync(join(distDir, "collab_wasm_node.js")), true);
    assert.equal(existsSync(join(distDir, "esm/collab_wasm.mjs")), true);

    const distIndexSource = readFileSync(join(distDir, "index.js"), "utf8");
    assert.doesNotMatch(distIndexSource, /\.\.\/generated\//);

    const esmGlueSource = readFileSync(join(distDir, "esm/collab_wasm.mjs"), "utf8");
    assert.match(esmGlueSource, /\.\.\/collab_wasm_bg\.wasm/);
  });
});

describe("Wave 3 (ADR-0029 Group 2A): Bulk Reads, Conditional Writes, UndoMark, Budget, SuccessorIdMap, Device Actor Reuse, and Large Writes", () => {
  const START_REF = { kind: "start" } as const;
  const END_REF = { kind: "end" } as const;
  const blockRef = (componentIdHex: string) => ({ kind: "component", componentIdHex } as const);
  const createCompStep = (definition: ReturnType<typeof resolveDefinition>): HostStepCommand => ({
    kind: "createComponent",
    definition,
    initialFields: [],
    references: [],
  });

  test("Item 6: readSubtree, readDocument, readBatch, and >1 MiB DocumentRead streaming over live arca9-relay", async () => {
    const docId = idHex(0x81);
    const scopeId = idHex(0x82);
    const relay = await startLiveRelayServer(docId, scopeId);
    let streamStartFrames = 0;
    let streamChunkFrames = 0;

    const observingWsFactory = (
      url: string,
      protocols?: readonly string[],
    ): WebSocketLike => {
      const ws = defaultWebSocketFactory(url, protocols);
      return {
        get binaryType() {
          return ws.binaryType;
        },
        set binaryType(v: string) {
          ws.binaryType = v;
        },
        get readyState() {
          return ws.readyState;
        },
        send(data: Uint8Array) {
          ws.send(data);
        },
        close(code?: number, reason?: string) {
          ws.close(code, reason);
        },
        addEventListener(type: any, listener: any) {
          if (type === "message") {
            ws.addEventListener("message", (event: any) => {
              const raw = event?.data;
              if (raw instanceof ArrayBuffer || ArrayBuffer.isView(raw)) {
                const bytes =
                  raw instanceof ArrayBuffer
                    ? new Uint8Array(raw)
                    : new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
                try {
                  const frame = decodeWireFrame(bytes);
                  if (frame.frameType === ArcaWireFrameType.ReadStreamStart) {
                    streamStartFrames += 1;
                  } else if (frame.frameType === ArcaWireFrameType.ReadStreamChunk) {
                    streamChunkFrames += 1;
                  }
                } catch {
                  // Ignore non-wire frames in observer.
                }
              }
              listener(event);
            });
            return;
          }
          ws.addEventListener(type, listener);
        },
        removeEventListener(type: any, listener: any) {
          ws.removeEventListener(type, listener);
        },
      } as WebSocketLike;
    };

    const thin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      webSocketFactory: observingWsFactory,
    });
    const embeddedSession = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x83),
    });
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x84),
      document: embeddedSession,
    });

    try {
      await thin.connect(relay.url);
      await sync.connect(relay.url);
      const keys = await thin.readRegistryKeys();
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);

      // Build a section (core.callout) with a child paragraph + comment.
      const createdCallout = await thin.executeStep(createCompStep(calloutDef));
      const calloutId = createdCallout.created.find((c) => c.kind === "component")!.idHex;
      await thin.executeStep(attachToScopeRootStep(calloutId, START_REF, END_REF));

      const createdPara = await thin.executeStep(createCompStep(paraDef));
      const paraId = createdPara.created.find((c) => c.kind === "component")!.idHex;
      const paraTextId = createdPara.created.find((c) => c.kind === "text")!.idHex;
      await thin.executeTransaction([
        {
          kind: "attachComponent",
          componentIdHex: paraId,
          target: { kind: "slot", parentIdHex: calloutId, slot: "content" },
          before: START_REF,
          after: END_REF,
        },
        { kind: "insertText", textIdHex: paraTextId, scalarIndex: 0, text: "Section body" },
        {
          kind: "createComment",
          textIdHex: paraTextId,
          startScalar: 0,
          endScalar: 7,
          body: "Check section",
          createdBy: "alice",
          quotedContext: "Section",
        },
      ]);

      await waitForCondition(
        () => embeddedSession.rootChildren().includes(calloutId),
        5000,
        "embedded session catches up section",
      );

      // Verify readSubtree, readDocument, readBatch across thin + embedded.
      const thinSubtree = await thin.readSubtree(calloutId, {
        includeTexts: true,
        includeComments: true,
      });
      const embSubtree = embeddedSession.readSubtree(calloutId, {
        includeTexts: true,
        includeComments: true,
      });
      assert.equal(thinSubtree.rootComponentIdHex, calloutId);
      assert.equal(thinSubtree.components.length, 2);
      assert.equal(embSubtree.components.length, 2);
      assert.equal(
        thinSubtree.texts.find((t) => t.textIdHex === paraTextId)?.visible,
        "Section body",
      );
      assert.equal(thinSubtree.comments.length, 1);
      assert.equal(thinSubtree.comments[0]!.messages[0]!.body, "Check section");

      const thinDoc = await thin.readDocument({
        includeTexts: true,
        includeComments: true,
      });
      const embDoc = embeddedSession.readDocument({
        includeTexts: true,
        includeComments: true,
      });
      assert.deepEqual(thinDoc.rootChildrenIdHex, [calloutId]);
      assert.deepEqual(embDoc.rootChildrenIdHex, [calloutId]);
      assert.equal(
        thinDoc.texts.find((t) => t.textIdHex === paraTextId)?.visible,
        "Section body",
      );

      const batchViews = await thin.readBatch([
        { kind: "component", componentIdHex: calloutId },
        { kind: "text", textIdHex: paraTextId },
        readSubtreeStep(calloutId, { includeTexts: true }),
      ]);
      assert.equal(batchViews.length, 3);
      assert.equal(decodeComponentView(batchViews[0]!).componentIdHex, calloutId);
      assert.equal(decodeTextView(batchViews[1]!).visible, "Section body");
      assert.equal(decodeSubtreeView(batchViews[2]!).components.length, 2);

      // Populate >1.1 MiB of text across 6 paragraphs so DocumentRead exceeds the 1 MiB frame cap
      // and forces ReadStreamStart (31) + ReadStreamChunk (32) streaming with SHA-256 verification.
      const chunkPayload = "A".repeat(200_000);
      const bigTextIds: string[] = [];
      for (let i = 0; i < 6; i += 1) {
        const p = await thin.executeStep(createCompStep(paraDef));
        const pid = p.created.find((c) => c.kind === "component")!.idHex;
        const tid = p.created.find((c) => c.kind === "text")!.idHex;
        bigTextIds.push(tid);
        await thin.executeStep(attachToScopeRootStep(pid, START_REF, END_REF));
        await thin.executeStep({
          kind: "insertText",
          textIdHex: tid,
          scalarIndex: 0,
          text: chunkPayload,
        });
      }

      streamStartFrames = 0;
      streamChunkFrames = 0;
      const streamedDoc = await thin.readDocument({ includeTexts: true });
      assert.equal(
        streamStartFrames >= 1,
        true,
        `expected >=1 ReadStreamStart frame for >1.2 MiB DocumentRead, got ${streamStartFrames}`,
      );
      assert.equal(
        streamChunkFrames >= 2,
        true,
        `expected >=2 ReadStreamChunk frames for >1.2 MiB DocumentRead, got ${streamChunkFrames}`,
      );
      for (const tid of bigTextIds) {
        assert.equal(
          streamedDoc.texts.find((t) => t.textIdHex === tid)?.visible.length,
          200_000,
        );
      }
      assert.equal(
        streamedDoc.texts.find((t) => t.textIdHex === paraTextId)?.visible,
        "Section body",
      );
    } finally {
      thin.disconnect();
      sync.dispose();
      embeddedSession.free();
      await relay.close();
    }
  });

  test("Item 4: all 8 host-precondition codecs, SubtreeHashEquals CAS on concurrent sections, and ConditionalChangeBatch (frame 26)", async () => {
    // 1. Round-trip all 8 precondition builders (tags 0..=7).
    const sampleId = idHex(0x11);
    const sampleHash = "ab".repeat(32);
    const allPreconditions = [
      preconditionFrontierEquals([sampleHash]),
      preconditionStateHashEquals(sampleHash),
      preconditionTextEquals(sampleId, "hello"),
      preconditionTextHashEquals(sampleId, computeTextViewHashHex(new Uint8Array([0x80]))),
      preconditionComponentLifecycle(sampleId, "attached"),
      preconditionFieldValueEquals(sampleId, "level", null, { kind: "set", value: Cbor.uint(2) }),
      preconditionSlotChildrenEquals({ kind: "scopeRoot" }, [sampleId]),
      preconditionSubtreeHashEquals(sampleId, sampleHash),
    ];
    for (const precond of allPreconditions) {
      const encoded = encodeHostPrecondition(precond);
      const decoded = decodeHostPrecondition(encoded);
      assert.equal(decoded.kind, precond.kind);
    }

    const docId = idHex(0x85);
    const scopeId = idHex(0x86);
    const relay = await startLiveRelayServer(docId, scopeId);
    const thinA = new ArcaThinClient({ documentIdHex: docId, scopeIdHex: scopeId });
    const thinB = new ArcaThinClient({ documentIdHex: docId, scopeIdHex: scopeId });
    const embSession = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x87),
    });
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x88),
      document: embSession,
    });

    try {
      await thinA.connect(relay.url);
      await thinB.connect(relay.url);
      await sync.connect(relay.url);

      const keys = await thinA.readRegistryKeys();
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);

      const makeSection = async (label: string) => {
        const sec = await thinA.executeStep(createCompStep(calloutDef));
        const secId = sec.created.find((c) => c.kind === "component")!.idHex;
        await thinA.executeStep(attachToScopeRootStep(secId, START_REF, END_REF));
        const p = await thinA.executeStep(createCompStep(paraDef));
        const pId = p.created.find((c) => c.kind === "component")!.idHex;
        const tId = p.created.find((c) => c.kind === "text")!.idHex;
        await thinA.executeTransaction([
          {
            kind: "attachComponent",
            componentIdHex: pId,
            target: { kind: "slot", parentIdHex: secId, slot: "content" },
            before: START_REF,
            after: END_REF,
          },
          { kind: "insertText", textIdHex: tId, scalarIndex: 0, text: label },
        ]);
        return { secId, pId, tId };
      };

      const secA = await makeSection("Section A v1");
      const secB = await makeSection("Section B v1");

      // Capture Section A subtree hash before concurrent Section B mutation.
      const snapA = await thinA.readSubtreeWithHash(secA.secId);

      // Client B concurrently edits Section B.
      await thinB.executeStep({
        kind: "insertText",
        textIdHex: secB.tId,
        scalarIndex: "Section B v1".length,
        text: " + concurrent B edit",
      });

      // Client A CAS on Section A MUST SUCCEED even though Section B changed!
      const casOk = await thinA.executeConditionalTransaction(
        [preconditionSubtreeHashEquals(secA.secId, snapA.subtreeHashHex)],
        [
          {
            kind: "insertText",
            textIdHex: secA.tId,
            scalarIndex: "Section A v1".length,
            text: " + CAS ok",
          },
        ],
      );
      assert.ok(casOk.changeIdHex);
      assert.equal((await thinA.readText(secA.tId)).visible, "Section A v1 + CAS ok");

      // Reusing stale snapA.subtreeHashHex MUST fail with PreconditionFailed without mutating or closing thinA!
      await assert.rejects(
        () =>
          thinA.executeConditionalTransaction(
            [preconditionSubtreeHashEquals(secA.secId, snapA.subtreeHashHex)],
            [{ kind: "insertText", textIdHex: secA.tId, scalarIndex: 0, text: "STALE!" }],
          ),
        (err: unknown) =>
          isArcaError(err) &&
          (err.code === "PreconditionFailed" || err.message.includes("PreconditionFailed")),
      );
      assert.equal(thinA.getSnapshot().status, "connected");
      assert.equal((await thinA.readText(secA.tId)).visible, "Section A v1 + CAS ok");

      // Subsequent edit on the same thinA session still succeeds.
      await thinA.executeStep({
        kind: "insertText",
        textIdHex: secA.tId,
        scalarIndex: "Section A v1 + CAS ok".length,
        text: "!",
      });
      assert.equal((await thinA.readText(secA.tId)).visible, "Section A v1 + CAS ok!");

      // Embedded local ConditionalTransaction failure returns PreconditionFailed (12, 1) without mutating.
      await waitForCondition(
        () => embSession.visibleText(secA.tId) === "Section A v1 + CAS ok!",
        5000,
        "embedded catches up Section A",
      );
      const embSnapA = embSession.readSubtreeWithHash(secA.secId);
      assert.throws(
        () =>
          embSession.transactConditionalHostCommand(
            true,
            [preconditionSubtreeHashEquals(secA.secId, snapA.subtreeHashHex)],
            [{ kind: "insertText", textIdHex: secA.tId, scalarIndex: 0, text: "NOPE" }],
          ),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "PreconditionFailed" &&
          err.status === 12 &&
          err.subcode === 1,
      );
      assert.equal(embSession.visibleText(secA.tId), "Section A v1 + CAS ok!");

      // ConditionalChangeBatch (frame 26) on ArcaRelaySyncSession:
      // Build a local change on an isolated runtime forked from current snapshot so we control sending it.
      const helperRt = ArcaRuntime.fromSnapshot(
        embSession.snapshot().snapshotBlobBytes,
        idHex(0x89),
      );
      try {
        const goodChange = helperRt.insertText(secA.tId, 0, "[frame26] ").outboundChange;
        // First try with stale hash -> Nack PreconditionFailed, session stays connected.
        await assert.rejects(
          () =>
            sync.sendConditionalChanges(
              [goodChange],
              [preconditionSubtreeHashEquals(secA.secId, snapA.subtreeHashHex)],
            ),
          (err: unknown) =>
            isArcaError(err) &&
            (err.code === "PreconditionFailed" || err.message.includes("PreconditionFailed")),
        );
        assert.equal(sync.getSnapshot().status, "connected");
        // Now send with current Section A subtree hash -> accepted & broadcast to peers!
        const ack = await sync.sendConditionalChanges(
          [goodChange],
          [preconditionSubtreeHashEquals(secA.secId, embSnapA.subtreeHashHex)],
        );
        assert.equal(ack.durableIdsHex.length, 1);
        assert.equal(
          (await thinA.readText(secA.tId)).visible,
          "[frame26] Section A v1 + CAS ok!",
        );
        assert.equal(
          (await thinB.readText(secA.tId)).visible,
          "[frame26] Section A v1 + CAS ok!",
        );
      } finally {
        helperRt.free();
      }
    } finally {
      thinA.disconnect();
      thinB.disconnect();
      sync.dispose();
      embSession.free();
      await relay.close();
    }
  });

  test("Item 10: UndoMark / UndoToMark mid-session, UndoMarkEvicted, UndoMarkStale, placement diagnostics, and structured refusal messages", async () => {
    // 1. Embedded deferred + eager UndoMark/UndoToMark + UndoMarkStale + UndoMarkEvicted.
    for (const hashMode of ["deferred", "eager"] as const) {
      const session = ArcaDocumentSession.create(
        { documentIdHex: idHex(0x8a), scopeIdHex: idHex(0x8b), actorIdHex: idHex(0x8c) },
        undefined,
        { hashMode },
      );
      try {
        const textId = session.createRootText().created[0]!.idHex;
        session.closeUndoGroup();
        session.insertText(textId, 0, "Base");
        session.closeUndoGroup();
        const baseDepth = session.undoDepth();
        assert.equal(baseDepth >= 1, true);

        const markMid = session.undoMark();
        session.insertText(textId, 4, " +A");
        session.closeUndoGroup();
        session.insertText(textId, 7, " +B");
        session.closeUndoGroup();
        assert.equal(session.visibleText(textId), "Base +A +B");
        assert.equal(session.undoDepth(), baseDepth + 2);

        const unwound = session.undoToMark(markMid);
        assert.equal(unwound.changeIdsHex.length, 2);
        assert.equal(unwound.undoDepth, baseDepth);
        assert.equal(session.visibleText(textId), "Base");
        if (hashMode === "deferred") {
          assert.equal(unwound.stateHashHex, null);
        } else {
          assert.equal(unwound.stateHashHex, session.stateHashHex());
        }

        // UndoMarkStale: undo past markMid and push a new branch edit.
        session.undoSession();
        assert.equal(session.visibleText(textId), "");
        session.insertText(textId, 0, "Branched");
        session.closeUndoGroup();
        assert.throws(
          () => session.undoToMark(markMid),
          (err: unknown) =>
            isArcaError(err) &&
            err.code === "UndoMarkStale" &&
            err.status === 12 &&
            err.subcode === 4,
        );
        const lastMsg = session.lastErrorMessage();
        assert.ok(
          lastMsg && lastMsg.includes("reason=undo_mark_stale;"),
          `expected structured key=value refusal, got ${lastMsg}`,
        );
      } finally {
        session.free();
      }
    }

    // 2. UndoMarkEvicted (>1,000 undo stack entries).
    const evictSession = ArcaDocumentSession.create({
      documentIdHex: idHex(0x8d),
      scopeIdHex: idHex(0x8e),
      actorIdHex: idHex(0x8f),
    });
    try {
      const textId = evictSession.createRootText().created[0]!.idHex;
      evictSession.closeUndoGroup();
      const earlyMark = evictSession.undoMark();
      for (let i = 0; i < 1005; i += 1) {
        evictSession.insertText(textId, i, "x");
        evictSession.closeUndoGroup();
      }
      assert.throws(
        () => evictSession.undoToMark(earlyMark),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "UndoMarkEvicted" &&
          err.status === 12 &&
          err.subcode === 3,
      );
    } finally {
      evictSession.free();
    }

    // 3. Placement diagnostics on concurrent mutual parent-child cycle (CycleDetected).
    const docDiag = idHex(0x90);
    const scopeDiag = idHex(0x91);
    const rtA = ArcaRuntime.create({ documentIdHex: docDiag, scopeIdHex: scopeDiag, actorIdHex: idHex(0x92) });
    const rtB = ArcaRuntime.create({ documentIdHex: docDiag, scopeIdHex: scopeDiag, actorIdHex: idHex(0x93) });
    try {
      const keys = rtA.registryKeys();
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const createC1 = rtA.transactHostCommand(
        true,
        encodeHostStep(createCompStep(calloutDef)),
      );
      const c1Id = createC1.created.find((c) => c.kind === "component")!.idHex;
      const createC2 = rtA.transactHostCommand(
        true,
        encodeHostStep(createCompStep(calloutDef)),
      );
      const c2Id = createC2.created.find((c) => c.kind === "component")!.idHex;
      const attachC1 = rtA.transactHostCommand(
        true,
        encodeHostStep(attachToScopeRootStep(c1Id, START_REF, END_REF)),
      );
      const attachC2 = rtA.transactHostCommand(
        true,
        encodeHostStep(attachToScopeRootStep(c2Id, blockRef(c1Id), END_REF)),
      );
      for (const ch of [
        createC1.outboundChange,
        createC2.outboundChange,
        attachC1.outboundChange,
        attachC2.outboundChange,
      ]) {
        rtB.applyChange(ch);
      }

      // Concurrently move c1 into c2.content on rtA and c2 into c1.content on rtB -> CycleDetected!
      const moveA = rtA.transactHostCommand(
        true,
        encodeHostStep({
          kind: "moveComponent",
          componentIdHex: c1Id,
          target: { kind: "slot", parentIdHex: c2Id, slot: "content" },
          before: START_REF,
          after: END_REF,
        }),
      );
      const moveB = rtB.transactHostCommand(
        true,
        encodeHostStep({
          kind: "moveComponent",
          componentIdHex: c2Id,
          target: { kind: "slot", parentIdHex: c1Id, slot: "content" },
          before: START_REF,
          after: END_REF,
        }),
      );
      rtA.applyChange(moveB.outboundChange);
      rtB.applyChange(moveA.outboundChange);

      const diagsA = rtA.readPlacementDiagnostics();
      const diagsB = rtB.readPlacementDiagnostics();
      assert.ok(diagsA.length >= 1, "expected at least one placement diagnostic on rtA");
      assert.deepEqual(diagsA, diagsB);
      assert.ok(
        diagsA.some((d) => d.reason === "CycleDetected"),
        `expected CycleDetected diagnostic, got ${JSON.stringify(diagsA)}`,
      );
    } finally {
      rtA.free();
      rtB.free();
    }

    // 4. Live-relay thin client UndoMark / UndoToMark (frame 42) + UndoMarkStale + readPlacementDiagnostics.
    const docId = idHex(0x94);
    const scopeId = idHex(0x95);
    const relay = await startLiveRelayServer(docId, scopeId);
    const thin = new ArcaThinClient({ documentIdHex: docId, scopeIdHex: scopeId });
    try {
      await thin.connect(relay.url);
      const root = await thin.executeStep(createRootTextStep());
      const tid = root.created[0]!.idHex;
      await thin.closeUndoGroup();
      await thin.executeStep({ kind: "insertText", textIdHex: tid, scalarIndex: 0, text: "Keep" });
      await thin.closeUndoGroup();

      const markOutcome = await thin.undoMark();
      assert.ok(markOutcome.markId > 0n);
      const thinBaseDepth = markOutcome.undoDepth;
      assert.equal(thinBaseDepth >= 1, true);

      await thin.executeStep({ kind: "insertText", textIdHex: tid, scalarIndex: 4, text: " One" });
      await thin.closeUndoGroup();
      await thin.executeStep({ kind: "insertText", textIdHex: tid, scalarIndex: 8, text: " Two" });
      await thin.closeUndoGroup();
      assert.equal((await thin.readText(tid)).visible, "Keep One Two");

      const rewind = await thin.undoToMark(markOutcome.markId);
      assert.equal(rewind.changeIdsHex.length, 2);
      assert.equal(rewind.undoDepth, thinBaseDepth);
      assert.equal((await thin.readText(tid)).visible, "Keep");

      // Undo past mark + branch -> UndoMarkStale without disconnecting.
      await thin.undo();
      await thin.executeStep({ kind: "insertText", textIdHex: tid, scalarIndex: 0, text: "NewBranch" });
      await assert.rejects(
        () => thin.undoToMark(markOutcome.markId),
        (err: unknown) =>
          isArcaError(err) &&
          (err.code === "UndoMarkStale" || err.message.includes("undo_mark_stale")),
      );
      assert.equal(thin.getSnapshot().status, "connected");
      assert.deepEqual(await thin.readPlacementDiagnostics(), []);
    } finally {
      thin.disconnect();
      await relay.close();
    }
  });

  test("Item 8 + Addition A (MANDATORY DONE CRITERION E2E): budget telemetry, tombstoneSubtree, and sealed-scope SuccessorIdMap for both connected and offline reconnecting hosts", async () => {
    const docOld = idHex(0x96);
    const scopeOld = idHex(0x97);
    const docNew = idHex(0x98);
    const scopeNew = idHex(0x99);
    const relay = await startLiveRelayServer(docOld, scopeOld, [
      "--seal-policy",
      "anytime",
    ]);

    const connectedThin = new ArcaThinClient({ documentIdHex: docOld, scopeIdHex: scopeOld });
    const connectedEmb = ArcaDocumentSession.create({
      documentIdHex: docOld,
      scopeIdHex: scopeOld,
      actorIdHex: idHex(0x9a),
    });
    const connectedSync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x9b),
      document: connectedEmb,
    });
    const offlineThin = new ArcaThinClient({ documentIdHex: docOld, scopeIdHex: scopeOld });
    const offlineEmb = ArcaDocumentSession.create({
      documentIdHex: docOld,
      scopeIdHex: scopeOld,
      actorIdHex: idHex(0x9c),
    });
    const offlineSync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x9d),
      document: offlineEmb,
    });

    try {
      await connectedThin.connect(relay.url);
      await connectedSync.connect(relay.url);
      const keys = await connectedThin.readRegistryKeys();
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);
      const imageDef = resolveDefinition(keys, "core.image", 1);

      // 1. Build a section to test tombstoneSubtree + budget telemetry.
      const throwawaySec = await connectedThin.executeStep(createCompStep(calloutDef));
      const throwawaySecId = throwawaySec.created.find((c) => c.kind === "component")!.idHex;
      await connectedThin.executeStep(attachToScopeRootStep(throwawaySecId, START_REF, END_REF));
      const throwawayChild = await connectedThin.executeStep(createCompStep(paraDef));
      const throwawayChildId = throwawayChild.created.find((c) => c.kind === "component")!.idHex;
      await connectedThin.executeStep({
        kind: "attachComponent",
        componentIdHex: throwawayChildId,
        target: { kind: "slot", parentIdHex: throwawaySecId, slot: "content" },
        before: START_REF,
        after: END_REF,
      });

      const budgetBefore = await connectedThin.readBudgetReport();
      assert.equal(budgetBefore.version, BUDGET_REPORT_VIEW_VERSION);
      assert.equal(budgetBefore.dimensions.length, 5);
      await connectedThin.tombstoneSubtree(throwawaySecId);
      assert.equal((await connectedThin.readComponent(throwawaySecId)).lifecycle.state, "tombstoned");
      assert.equal((await connectedThin.readComponent(throwawayChildId)).lifecycle.state, "tombstoned");

      // 2. Build live sections, comments, and media (asset_ref) that will carry into the successor!
      const liveSec = await connectedThin.executeStep(createCompStep(calloutDef));
      const liveSecId = liveSec.created.find((c) => c.kind === "component")!.idHex;
      await connectedThin.executeStep(attachToScopeRootStep(liveSecId, START_REF, END_REF));

      const livePara = await connectedThin.executeStep(createCompStep(paraDef));
      const liveParaId = livePara.created.find((c) => c.kind === "component")!.idHex;
      const liveParaTextId = livePara.created.find((c) => c.kind === "text")!.idHex;
      const paraAttachAndComment = await connectedThin.executeTransaction([
        {
          kind: "attachComponent",
          componentIdHex: liveParaId,
          target: { kind: "slot", parentIdHex: liveSecId, slot: "content" },
          before: START_REF,
          after: END_REF,
        },
        {
          kind: "insertText",
          textIdHex: liveParaTextId,
          scalarIndex: 0,
          text: "Launch architecture review notes",
        },
        {
          kind: "createComment",
          textIdHex: liveParaTextId,
          startScalar: 0,
          endScalar: 6,
          body: "Confirm media asset_ref",
          createdBy: "reviewer",
          quotedContext: "Launch",
        },
      ]);
      const liveCommentId = paraAttachAndComment.created.find((c) => c.kind === "comment")!.idHex;

      const liveImg = await connectedThin.executeStep(createCompStep(imageDef));
      const liveImgId = liveImg.created.find((c) => c.kind === "component")!.idHex;
      const liveImgCaptionTextId = liveImg.created.find((c) => c.kind === "text")?.idHex ?? null;
      await connectedThin.executeTransaction([
        {
          kind: "attachComponent",
          componentIdHex: liveImgId,
          target: { kind: "slot", parentIdHex: liveSecId, slot: "content" },
          before: blockRef(liveParaId),
          after: END_REF,
        },
        {
          kind: "setField",
          componentIdHex: liveImgId,
          field: "asset_ref",
          key: null,
          value: { kind: "set", value: Cbor.text("asset://media/hero-diagram-01.png") },
        },
      ]);

      const relayPreSealHash = (
        await connectedThin.readBytes(encodeReadQuery({ kind: "rootTexts" }))
      ).stateHashHex;
      await waitForCondition(
        () => connectedEmb.stateHashHex() === relayPreSealHash,
        5000,
        "connected embedded replica catches up full live document including media asset_ref",
      );

      // Verify embedded budgetUsage / budgetReport / checkedBudgetReport.
      const embUsage = connectedEmb.budgetUsage();
      assert.equal(embUsage.liveComponents >= 3, true);
      assert.equal(embUsage.tombstonedComponents >= 2, true);
      const embBudget = connectedEmb.budgetReport();
      const embChecked = connectedEmb.checkedBudgetReport();
      assert.equal(embBudget.metrics.length, 5);
      assert.equal(embChecked.metrics.length, 5);

      // Verify local seedSuccessor also returns deterministic successorIdMap!
      const localSeeded = connectedEmb.seedSuccessor(docNew, scopeNew, idHex(0x9e));
      try {
        assert.equal(localSeeded.successorIdMap.version, SUCCESSOR_ID_MAP_VERSION);
        assert.ok(localSeeded.successorIdMapCbor.byteLength > 0);
        const wasmValidated = ArcaRuntime.decodeSuccessorIdMap(localSeeded.successorIdMapCbor);
        assert.equal(wasmValidated.components.size, localSeeded.successorIdMap.components.size);

        // 3. Seal the live relay room -> connected clients receive ScopeLineage WITH successorIdMap!
        const sealLineage = await connectedThin.sealDocument(docNew, scopeNew);
        assert.ok(sealLineage.seal);
        assert.ok(
          sealLineage.successorIdMap,
          "connected thin client must receive successorIdMap on ScopeLineage (frame 23)",
        );
        assert.equal(sealLineage.successorIdMap.version, SUCCESSOR_ID_MAP_VERSION);
        assert.equal(sealLineage.successorIdMap.components.get(liveSecId), localSeeded.successorIdMap.components.get(liveSecId));
        assert.equal(sealLineage.successorIdMap.components.get(liveParaId), localSeeded.successorIdMap.components.get(liveParaId));
        assert.equal(sealLineage.successorIdMap.components.get(liveImgId), localSeeded.successorIdMap.components.get(liveImgId));
        assert.equal(sealLineage.successorIdMap.texts.get(liveParaTextId), localSeeded.successorIdMap.texts.get(liveParaTextId));
        assert.equal(sealLineage.successorIdMap.comments.get(liveCommentId), localSeeded.successorIdMap.comments.get(liveCommentId));
        assert.equal(sealLineage.successorIdMap.components.has(throwawaySecId), false, "tombstoned section must not appear in successorIdMap");

        // Connected embedded sync client also receives ScopeLineage with successorIdMap.
        const syncLineage = await connectedSync.queryLineage();
        assert.ok(syncLineage.successorIdMap);
        assert.equal(syncLineage.successorIdMap.components.get(liveImgId), localSeeded.successorIdMap.components.get(liveImgId));

        // 4. Separate OFFLINE host reconnects LATER to the sealed room and calls readSuccessorIdMap()!
        await offlineThin.connect(relay.url);
        const thinMapOutcome = await offlineThin.readSuccessorIdMap();
        assert.equal(thinMapOutcome.successorDocumentIdHex, docNew);
        assert.equal(thinMapOutcome.successorScopeIdHex, scopeNew);
        assert.equal(thinMapOutcome.successorIdMap.version, SUCCESSOR_ID_MAP_VERSION);

        await offlineSync.connect(relay.url);
        const syncMapOutcome = await offlineSync.readSuccessorIdMap();
        assert.equal(syncMapOutcome.successorDocumentIdHex, docNew);
        assert.equal(syncMapOutcome.successorScopeIdHex, scopeNew);

        for (const reconstructed of [thinMapOutcome.successorIdMap, syncMapOutcome.successorIdMap]) {
          // Every live component (section, paragraph, media image), text, comment, and seeded text run is mapped!
          const newSecId = reconstructed.components.get(liveSecId);
          const newParaId = reconstructed.components.get(liveParaId);
          const newImgId = reconstructed.components.get(liveImgId);
          const newParaTextId = reconstructed.texts.get(liveParaTextId);
          const newCommentId = reconstructed.comments.get(liveCommentId);
          assert.ok(newSecId && newParaId && newImgId && newParaTextId && newCommentId);
          assert.equal(newSecId, localSeeded.successorIdMap.components.get(liveSecId));
          assert.equal(newParaId, localSeeded.successorIdMap.components.get(liveParaId));
          assert.equal(newImgId, localSeeded.successorIdMap.components.get(liveImgId));
          assert.equal(newParaTextId, localSeeded.successorIdMap.texts.get(liveParaTextId));
          assert.equal(newCommentId, localSeeded.successorIdMap.comments.get(liveCommentId));
          if (liveImgCaptionTextId) {
            assert.equal(
              reconstructed.texts.get(liveImgCaptionTextId),
              localSeeded.successorIdMap.texts.get(liveImgCaptionTextId),
            );
          }
          const runs = reconstructed.seedTextRuns.get(newParaTextId);
          assert.ok(runs && runs.length >= 1, "seeded text runs must be present for live text");
          assert.equal(
            runs.reduce((sum, run) => sum + run.scalarLen, 0),
            "Launch architecture review notes".length,
          );
          assert.deepEqual(runs, localSeeded.successorIdMap.seedTextRuns.get(newParaTextId));
          assert.equal(localSeeded.session.readText(newParaTextId).visible, "Launch architecture review notes");
          const newImgView = localSeeded.session.readComponent(newImgId);
          const assetField = newImgView.fields.get("asset_ref");
          assert.equal(assetField?.kind, "value");
          assert.equal(assetField.isSet, true);
          assert.equal(assetField.value.kind, "text");
          assert.equal(assetField.value.value, "asset://media/hero-diagram-01.png");
        }
      } finally {
        localSeeded.session.free();
      }
    } finally {
      connectedThin.disconnect();
      connectedSync.dispose();
      connectedEmb.free();
      offlineThin.disconnect();
      offlineSync.dispose();
      offlineEmb.free();
      await relay.close();
    }
  });

  test("Q(a) + Addition C (MANDATORY DONE CRITERION E2E): service-writer 50 writes -> 1 actor, and 1,000 open/close sessions + 2 concurrent tabs on one device -> <= 3 actors and 0 ActorFork", async () => {
    // Part A: service-writer mode (50 thin sessions -> 1 actor in room).
    const docSvc = idHex(0xa1);
    const scopeSvc = idHex(0xa2);
    const relaySvc = await startLiveRelayServer(docSvc, scopeSvc);
    const inspectorSvc = ArcaDocumentSession.create({
      documentIdHex: docSvc,
      scopeIdHex: scopeSvc,
      actorIdHex: idHex(0xa3),
    });
    const inspectorSvcSync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0xa4),
      document: inspectorSvc,
    });
    try {
      const seedClient = new ArcaThinClient({
        documentIdHex: docSvc,
        scopeIdHex: scopeSvc,
        actorMode: "service-writer",
      });
      await seedClient.connect(relaySvc.url);
      const serviceActorId = seedClient.getSnapshot().actorIdHex!;
      const rootText = await seedClient.executeStep(createRootTextStep());
      const tid = rootText.created[0]!.idHex;
      assert.equal(rootText.canUndo, false, "service-writer forces undoable=false");
      seedClient.disconnect();

      for (let i = 0; i < 49; i += 1) {
        const w = new ArcaThinClient({
          documentIdHex: docSvc,
          scopeIdHex: scopeSvc,
          actorMode: "service-writer",
        });
        await w.connect(relaySvc.url);
        const stepOut = await w.executeStep({
          kind: "insertText",
          textIdHex: tid,
          scalarIndex: i,
          text: "s",
        });
        assert.equal(stepOut.canUndo, false);
        w.disconnect();
      }
      assert.ok(serviceActorId);

      await inspectorSvcSync.connect(relaySvc.url);
      assert.equal(inspectorSvc.visibleText(tid).length, 49);
      const svcCov = extractSnapshotCoverage(inspectorSvc.snapshot().snapshotBlobBytes);
      const svcActors = new Set([...svcCov.actorClock.keys()].map((k) => k.split(":")[0]!));
      assert.equal(svcActors.size, 1, `expected 1 actor across 50 service-writer writes, got ${svcActors.size}`);
      assert.equal(svcCov.quarantinedHex.size, 0, "expected 0 quarantined / ActorFork entries");
    } finally {
      inspectorSvcSync.dispose();
      inspectorSvc.free();
      await relaySvc.close();
    }

    // Part B: 1,000 open/close sessions + 2 concurrent tabs on ONE device (embedded ArcaDeviceActorLeaseManager
    // against live arca9-relay) -> <= 3 actors from that device and 0 ActorFork!
    const docDev = idHex(0xa5);
    const scopeDev = idHex(0xa6);
    const relayDev = await startLiveRelayServer(docDev, scopeDev);
    const deviceStorage = createMemoryDeviceActorStorage();
    const deviceLock = createMemoryDeviceActorLock();
    const observedDeviceActors = new Set<string>();
    let cachedDeviceSnapshot: Uint8Array | null = null;
    let sharedTextId = "";

    try {
      // Seed one root text via an initial open on Tab 1.
      const initDoc = ArcaDocumentSession.create({
        documentIdHex: docDev,
        scopeIdHex: scopeDev,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const initSync = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: initDoc,
        deviceActor: { storage: deviceStorage, lock: deviceLock },
      });
      await initSync.connect(relayDev.url);
      observedDeviceActors.add(initDoc.ids.actorIdHex);
      sharedTextId = initDoc.createRootText().created[0]!.idHex;
      await waitForCondition(
        () =>
          initDoc.pendingOutboundChangeCount() === 0 &&
          initSync.getSnapshot().inFlightRequestCount === 0,
        5000,
        "initial root text acked",
      );
      cachedDeviceSnapshot = initDoc.snapshot().snapshotBlobBytes;
      initSync.dispose();
      initDoc.free();

      // Run 999 more sequential open/close sessions (1,000 total opens!) with Tab 1 reusing the device actor,
      // PLUS 2 concurrent tabs (Tab 1 + Tab 2 open simultaneously on the same device!) at cycles 250 and 750.
      for (let openIdx = 1; openIdx < 1000; openIdx += 1) {
        const doc1 = ArcaDocumentSession.fromSnapshot(
          cachedDeviceSnapshot!,
          randomNonZeroId16Hex(),
        );
        const sync1 = new ArcaRelaySyncSession({
          sessionIdHex: randomNonZeroId16Hex(),
          document: doc1,
          deviceActor: { storage: deviceStorage, lock: deviceLock },
        });
        await sync1.connect(relayDev.url);
        const lease1 = sync1.deviceActorLease()!;
        assert.equal(lease1.reused, true, `Tab 1 open #${openIdx} must reuse persisted device actor`);
        assert.equal(lease1.holdsExclusiveLock, true);
        observedDeviceActors.add(doc1.ids.actorIdHex);

        // Make periodic edits (every 20th open + both concurrent-tab points) so the relay records real changes!
        if (openIdx % 20 === 0 || openIdx === 250 || openIdx === 750) {
          doc1.insertText(sharedTextId, 0, "a");
          await waitForCondition(
            () =>
              doc1.pendingOutboundChangeCount() === 0 &&
              sync1.getSnapshot().inFlightRequestCount === 0,
            5000,
            `Tab 1 edit at open #${openIdx} acked`,
          );
        }

        // At opens #250 and #750, open Tab 2 CONCURRENTLY on the SAME device while Tab 1 holds the lock!
        if (openIdx === 250 || openIdx === 750) {
          const doc2 = ArcaDocumentSession.fromSnapshot(
            doc1.snapshot().snapshotBlobBytes,
            randomNonZeroId16Hex(),
          );
          const sync2 = new ArcaRelaySyncSession({
            sessionIdHex: randomNonZeroId16Hex(),
            document: doc2,
            deviceActor: { storage: deviceStorage, lock: deviceLock },
          });
          await sync2.connect(relayDev.url);
          const lease2 = sync2.deviceActorLease()!;
          assert.equal(lease2.reused, false, "concurrent Tab 2 must NOT reuse locked Tab 1 actor");
          assert.equal(lease2.rotatedReason, "lock-busy");
          assert.notEqual(doc2.ids.actorIdHex, doc1.ids.actorIdHex);
          observedDeviceActors.add(doc2.ids.actorIdHex);

          doc2.insertText(sharedTextId, 0, "b");
          await waitForCondition(
            () =>
              doc2.pendingOutboundChangeCount() === 0 &&
              sync2.getSnapshot().inFlightRequestCount === 0,
            5000,
            `Tab 2 concurrent edit at open #${openIdx} acked`,
          );
          await waitForCondition(
            () => doc1.visibleText(sharedTextId).length === doc2.visibleText(sharedTextId).length,
            5000,
            `Tab 1 receives Tab 2 edit at open #${openIdx}`,
          );
          sync2.dispose();
          doc2.free();
        }

        cachedDeviceSnapshot = doc1.snapshot().snapshotBlobBytes;
        sync1.dispose();
        doc1.free();
      }

      // Assert <= 3 unique device actors across all 1,000 opens + 2 concurrent tabs AND 0 ActorFork!
      assert.equal(
        observedDeviceActors.size <= 3,
        true,
        `expected <= 3 actors across 1,000 open/close + 2 concurrent tabs, got ${observedDeviceActors.size}`,
      );
      const cov = extractSnapshotCoverage(cachedDeviceSnapshot!);
      const roomActors = new Set([...cov.actorClock.keys()].map((k) => k.split(":")[0]!));
      assert.equal(roomActors.size <= 3, true, `expected <= 3 room actors, got ${roomActors.size}`);
      assert.equal(cov.quarantinedHex.size, 0, "expected 0 ActorFork / quarantined changes");

      // Also test thin client deviceId reuse + concurrent tabs over live relay.
      const thinDevActors = new Set<string>();
      for (let i = 0; i < 10; i += 1) {
        const tc = new ArcaThinClient({
          documentIdHex: docDev,
          scopeIdHex: scopeDev,
          deviceId: "macbook-pro-01",
        });
        await tc.connect(relayDev.url);
        thinDevActors.add(tc.getSnapshot().actorIdHex!);
        await tc.executeStep({ kind: "insertText", textIdHex: sharedTextId, scalarIndex: 0, text: "t" });
        tc.disconnect();
      }
      assert.equal(thinDevActors.size, 1, "10 sequential thin opens with same deviceId reuse 1 actor");

      const tabA = new ArcaThinClient({
        documentIdHex: docDev,
        scopeIdHex: scopeDev,
        deviceId: "macbook-pro-01",
      });
      const tabB = new ArcaThinClient({
        documentIdHex: docDev,
        scopeIdHex: scopeDev,
        deviceId: "macbook-pro-01",
      });
      await tabA.connect(relayDev.url);
      await tabB.connect(relayDev.url);
      assert.notEqual(
        tabA.getSnapshot().actorIdHex,
        tabB.getSnapshot().actorIdHex,
        "2 concurrent thin tabs with same deviceId get distinct slot actors",
      );
      tabA.disconnect();
      tabB.disconnect();
    } finally {
      await relayDev.close();
    }

    // Part C: Fail-closed unit tests for ArcaDeviceActorLeaseManager (ambiguous drop, pre-catchup edit, WebLocks adapter).
    const unitStorage = createMemoryDeviceActorStorage();
    const unitLock = createMemoryDeviceActorLock();
    const mgr = new ArcaDeviceActorLeaseManager({ storage: unitStorage, lock: unitLock });
    const l1 = await mgr.acquire(docDev, scopeDev);
    await l1.markCaughtUp();
    await l1.markAmbiguous();
    await l1.release();
    const l2 = await mgr.acquire(docDev, scopeDev);
    assert.equal(l2.reused, false);
    assert.equal(l2.rotatedReason, "ambiguous-prior-session");
    assert.notEqual(l2.actorIdHex, l1.actorIdHex);
    const beforePreCatchup = l2.actorIdHex;
    const rotatedPreCatchup = await l2.onLocalCommitBeforeCatchUp();
    assert.notEqual(rotatedPreCatchup, beforePreCatchup);
    assert.equal(rotatedPreCatchup, l2.actorIdHex);
    assert.equal(l2.rotatedReason, "local-edit-before-catchup");
    await l2.release();

    // Verify browser localStorage + WebLocks adapters with mocked DOM objects.
    const backing = new Map<string, string>();
    const fakeLocalStorage = createBrowserLocalStorageDeviceActorStorage({
      getItem: (k) => backing.get(k) ?? null,
      setItem: (k, v) => {
        backing.set(k, v);
      },
      removeItem: (k) => {
        backing.delete(k);
      },
    });
    assert.ok(fakeLocalStorage);
    const heldNames = new Set<string>();
    const fakeWebLocks = createWebLocksDeviceActorLock({
      request: async (name, _opts, cb) => {
        if (heldNames.has(name)) {
          return cb(null);
        }
        heldNames.add(name);
        try {
          return await cb({ name });
        } finally {
          heldNames.delete(name);
        }
      },
    });
    assert.ok(fakeWebLocks);
    const browserMgr = new ArcaDeviceActorLeaseManager({
      storage: fakeLocalStorage,
      lock: fakeWebLocks,
    });
    const b1 = await browserMgr.acquire(docDev, scopeDev);
    assert.equal(b1.holdsExclusiveLock, true);
    const b2 = await browserMgr.acquire(docDev, scopeDev);
    assert.equal(b2.holdsExclusiveLock, false);
    assert.equal(b2.rotatedReason, "lock-busy");
    await b1.release();
    await b2.release();
  });

  test("Item 7: >256 KiB InsertText, >5,000-op commitTransactionChunked + ChangeGroup (36..38), BulkCommand (33..35), and advisory arcanine.atomic-group.v1 inbound buffering", async () => {
    const docId = idHex(0xa8);
    const scopeId = idHex(0xa9);
    const relay = await startLiveRelayServer(docId, scopeId);
    const docA = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0xaa),
    });
    const docB = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0xab),
    });
    const syncA = new ArcaRelaySyncSession({ sessionIdHex: idHex(0xac), document: docA });
    const syncB = new ArcaRelaySyncSession({ sessionIdHex: idHex(0xad), document: docB });
    const thin = new ArcaThinClient({ documentIdHex: docId, scopeIdHex: scopeId });

    try {
      await syncA.connect(relay.url);
      await syncB.connect(relay.url);
      await thin.connect(relay.url);

      const root = docA.createRootText();
      const textId = root.created[0]!.idHex;
      await waitForCondition(
        () => docB.readRootTexts().includes(textId),
        5000,
        "replica B receives root text",
      );

      // 1. >256 KiB InsertText via BulkCommandStart/Chunk/Commit (frames 33..35) on thin client!
      const bigString = "Z".repeat(300_000);
      const bulkCmdBytes = encodeHostStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: bigString,
      });
      const bulkOutcome = await thin.executeBulkCommand(bulkCmdBytes, {
        undoable: true,
        chunkBytes: 64 * 1024,
      });
      assert.ok(bulkOutcome.changeIdHex);
      await waitForCondition(
        () => docA.visibleText(textId).length === 300_000 && docB.visibleText(textId).length === 300_000,
        10_000,
        "both embedded replicas receive >256 KiB bulk InsertText",
      );

      // 2. >5,000-op transaction via commitTransactionChunked + ChangeGroupStart/Chunk/Commit (frames 36..38)!
      // Build on an isolated snapshot runtime so we can upload explicitly via syncA.sendChangeGroup
      // AND verify syncB buffers all chunks of arcanine.atomic-group.v1 until index == count - 1!
      const bulkRt = ArcaRuntime.fromSnapshot(
        docA.snapshot().snapshotBlobBytes,
        idHex(0xae),
      );
      let chunkedChanges: readonly Uint8Array[] = [];
      let groupIdHex = "";
      try {
        const tx = bulkRt.beginTransaction(true);
        for (let i = 0; i < 5050; i += 1) {
          bulkRt.executeHostCommand(
            tx,
            encodeHostStep({ kind: "insertText", textIdHex: textId, scalarIndex: i, text: "q" }),
          );
        }
        const chunked = bulkRt.commitTransactionChunked(tx);
        assert.equal(
          chunked.outboundChanges.length >= 2,
          true,
          `expected >=2 atomic-group chunks for 5,050 ops, got ${chunked.outboundChanges.length}`,
        );
        const firstExt = extractAtomicGroupExtension(chunked.outboundChanges[0]!);
        assert.ok(firstExt, "chunked change must carry arcanine.atomic-group.v1 extension");
        assert.equal(firstExt.groupIdHex, chunked.groupIdHex);
        assert.equal(firstExt.index, 0);
        assert.equal(firstExt.count, chunked.outboundChanges.length);
        chunkedChanges = chunked.outboundChanges;
        groupIdHex = chunked.groupIdHex;
      } finally {
        bulkRt.free();
      }

      // Observe patch events on docB during delivery of the multi-chunk ChangeGroup!
      const docBLengthsObservedDuringGroup: number[] = [];
      const unsubPatches = docB.subscribePatches(() => {
        docBLengthsObservedDuringGroup.push(docB.visibleText(textId).length);
      });
      try {
        const groupAck = await syncA.sendChangeGroup(groupIdHex, chunkedChanges);
        assert.equal(groupAck.durableIdsHex.length, chunkedChanges.length);
        await waitForCondition(
          () => docB.visibleText(textId).length === 305_050,
          10_000,
          "replica B receives complete 5,050-op ChangeGroup",
        );
        // Advisory buffering ensures docB never flashes an intermediate partial length!
        assert.deepEqual(
          docBLengthsObservedDuringGroup,
          [305_050],
          `expected single atomic patch delivery on replica B without partial flash, got ${JSON.stringify(docBLengthsObservedDuringGroup)}`,
        );
      } finally {
        unsubPatches();
      }
      assert.equal(docB.stateHashHex(), (await thin.readBytes(encodeReadQuery({ kind: "rootTexts" }))).stateHashHex);

      // 3. Also test session.commitTransactionChunked directly on an embedded session (deferred mode).
      const localBulkSession = ArcaDocumentSession.create({
        documentIdHex: idHex(0xaf),
        scopeIdHex: idHex(0xb0),
        actorIdHex: idHex(0xb1),
      });
      try {
        const tId = localBulkSession.createRootText().created[0]!.idHex;
        const tx = localBulkSession.beginTransaction(true);
        for (let i = 0; i < 5010; i += 1) {
          localBulkSession.executeHostCommand(
            tx,
            encodeHostStep({ kind: "insertText", textIdHex: tId, scalarIndex: i, text: "m" }),
          );
        }
        const res = localBulkSession.commitTransactionChunked(tx);
        assert.equal(res.stateHashHex, null);
        assert.equal(res.outboundChanges.length >= 2, true);
        assert.equal(localBulkSession.visibleText(tId).length, 5010);
        assert.equal(localBulkSession.pendingOutboundChangeCount(), 1 + res.outboundChanges.length);
      } finally {
        localBulkSession.free();
      }
    } finally {
      thin.disconnect();
      syncA.dispose();
      syncB.dispose();
      docA.free();
      docB.free();
      await relay.close();
    }
  });

  test("Wave 3 worker client: readSubtree, readDocument, readBatch, budgetReport, undoMark/undoToMark, tombstoneSubtree, and decodeSuccessorIdMap", async () => {
    const wasmBytes = readFileSync(join(__dirname, "../dist/collab_wasm_bg.wasm"));
    const worker = new ArcaWorkerRuntimeClient();
    const rtId = "wave3-worker-rt";
    try {
      await worker.initSync(wasmBytes);
      await worker.create(rtId, {
        documentIdHex: idHex(0xb2),
        scopeIdHex: idHex(0xb3),
        actorIdHex: idHex(0xb4),
      });
      const keys = decodeRegistryKeys(await worker.registryKeysBytes(rtId));
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);
      const created = await worker.transactHostCommand(
        rtId,
        true,
        encodeHostStep(createCompStep(paraDef)),
      );
      const paraId = created.created.find((c) => c.kind === "component")!.idHex;
      const textId = created.created.find((c) => c.kind === "text")!.idHex;
      await worker.transactHostCommand(
        rtId,
        true,
        encodeHostStep(attachToScopeRootStep(paraId, START_REF, END_REF)),
      );
      await worker.insertText(rtId, textId, 0, "WorkerBase");
      const markId = await worker.undoMark(rtId);
      assert.equal(await worker.undoDepth(rtId), 3);
      await worker.insertText(rtId, textId, 10, " +Extra");
      const unwound = await worker.undoToMarkDeferredHash(rtId, markId);
      assert.equal(unwound.changeIdsHex.length, 1);
      assert.equal(await worker.visibleText(rtId, textId), "WorkerBase");

      const sub = await worker.readSubtree(rtId, paraId, { includeTexts: true });
      assert.equal(
        sub.texts.find((t) => t.textIdHex === textId)?.visible,
        "WorkerBase",
      );
      const doc = await worker.readDocument(rtId, { includeTexts: true });
      assert.deepEqual(doc.rootChildrenIdHex, [paraId]);
      const batch = await worker.readBatch(rtId, [
        { kind: "component", componentIdHex: paraId },
        { kind: "text", textIdHex: textId },
      ]);
      assert.equal(batch.length, 2);

      const usage = await worker.budgetUsage(rtId);
      assert.equal(usage.liveComponents, 1);
      const report = await worker.checkedBudgetReport(rtId);
      assert.equal(report.metrics.length, 5);
      const wireReport = await worker.readBudgetReport(rtId);
      assert.equal(wireReport.dimensions.length, 5);

      await worker.tombstoneSubtree(rtId, paraId, true);
      assert.equal((await worker.budgetUsage(rtId)).tombstonedComponents, 1);

      const emptyMapBytes = encodeSuccessorIdMap({
        version: SUCCESSOR_ID_MAP_VERSION,
        components: new Map(),
        texts: new Map(),
        comments: new Map(),
        seedTextRuns: new Map(),
      });
      const decodedMap = await worker.decodeSuccessorIdMap(emptyMapBytes);
      assert.equal(decodedMap.version, SUCCESSOR_ID_MAP_VERSION);
    } finally {
      await worker.close();
    }
  });

  test("Wave A Item 17: core.toc@1 optional color round-trips in Plate bridge and validates ASCII <= 64 bytes via SetField", async () => {
    const relay = await startMultiRoomLiveRelayServer(["--max-rooms", "8"]);
    const client = new ArcaThinClient({
      documentIdHex: idHex(0xc8),
      scopeIdHex: idHex(0xd8),
    });
    try {
      await client.connect(relay.url);

      // Invalid color values rejected upfront with zero writes.
      const beforeHash = client.getSnapshot().stateHashHex;
      for (const badColor of ["a".repeat(65), "café", "red\nblue"]) {
        await assert.rejects(
          () =>
            importPlateDocumentToThinClient(client, [
              { type: "toc", color: badColor, children: [{ text: "" }] },
            ]),
          (err: unknown) => isArcaError(err) && err.code === "InvalidArgument",
        );
      }
      assert.equal(client.getSnapshot().stateHashHex, beforeHash);

      // Round-trip both plain TOC (no color) and colored TOC.
      const inputDoc: PlateElement[] = [
        { type: "toc", children: [{ text: "" }] },
        { type: "toc", color: "#2563eb", children: [{ text: "" }] },
      ];
      const imported = await importPlateDocumentToThinClient(client, inputDoc);
      assert.equal(imported.rootComponentIdsHex.length, 2);

      const exported = await exportThinClientToPlateDocument(client);
      assert.deepEqual(exported, inputDoc);

      // Mutating color on existing core.toc@1 via SetField works for valid ASCII <= 64 and rejects invalid values.
      const plainTocId = imported.rootComponentIdsHex[0]!;
      await client.executeStep({
        kind: "setField",
        componentIdHex: plainTocId,
        field: "color",
        key: null,
        value: { kind: "set", value: Cbor.text("rgb(16, 185, 129)") },
      });
      const updatedExport = await exportThinClientToPlateDocument(client);
      assert.deepEqual(updatedExport, [
        { type: "toc", color: "rgb(16, 185, 129)", children: [{ text: "" }] },
        { type: "toc", color: "#2563eb", children: [{ text: "" }] },
      ]);

      await assert.rejects(() =>
        client.executeStep({
          kind: "setField",
          componentIdHex: plainTocId,
          field: "color",
          key: null,
          value: { kind: "set", value: Cbor.text("a".repeat(65)) },
        }),
      );
      await assert.rejects(() =>
        client.executeStep({
          kind: "setField",
          componentIdHex: plainTocId,
          field: "color",
          key: null,
          value: { kind: "set", value: Cbor.text("café") },
        }),
      );

      // Clearing color via SetField restores plain TOC export with no color key.
      await client.executeStep({
        kind: "setField",
        componentIdHex: plainTocId,
        field: "color",
        key: null,
        value: { kind: "clear" },
      });
      assert.deepEqual(await exportThinClientToPlateDocument(client), inputDoc);
    } finally {
      client.disconnect();
      await relay.close();
    }
  });
});

const presenceHuman = { kind: "human", name: "Zoë", color: "#3B82F6" } as const;
const presenceAgent = { kind: "agent", name: "Atlas", color: "#0e7490" } as const;

test("collaborative presence and anchor reads match the shared v1 fixture in both browser bundles", async () => {
  const fixture = JSON.parse(readFileSync(
    join(__dirname, "../../../tests/conformance/vectors/presence-v1.json"), "utf8",
  ));
  const anchorBytes = hexToBytes(fixture.anchor_hex);
  const textIdHex = fixture.text_id_hex;
  const selection = { textIdHex, startAnchorBytes: anchorBytes, endAnchorBytes: anchorBytes };
  const cases: [string, ArcaPresenceBody][] = [
    [fixture.active_hex, { profile: presenceHuman, status: "active", selection }],
    [fixture.idle_hex, { profile: presenceAgent, status: "idle", selection: null }],
    [fixture.leave_hex, { profile: presenceHuman, status: "leave", selection: null }],
  ];
  for (const filename of ["client.bundle.mjs", "browser.bundle.mjs"]) {
    const bundle = await importEsm(pathToFileURL(join(__dirname, "../dist", filename)).href) as
      unknown as typeof import("./thin_client");
    assert.equal(typeof bundle.ArcaPresenceController, "function");
    for (const [hex, body] of cases) {
      assert.equal(bytesToHex(bundle.encodePresenceBody(body)), hex);
      assert.deepEqual(bundle.decodePresenceBody(hexToBytes(hex)), body);
    }
    for (const hex of fixture.invalid_hex) assert.throws(() => bundle.decodePresenceBody(hexToBytes(hex)));
    assert.equal(bytesToHex(bundle.encodeReadQuery({
      kind: "anchorAt", textIdHex, scalarIndex: 0, association: "AfterConcurrent",
    })), fixture.capture_query_hex);
    assert.equal(bytesToHex(bundle.encodeReadQuery({
      kind: "resolveAnchor", anchorBytes,
    })), fixture.resolve_query_hex);
    assert.deepEqual(bundle.decodeAnchorAtView(hexToBytes(fixture.capture_view_hex)), anchorBytes);
    assert.equal(bundle.decodeResolveAnchorView(hexToBytes(fixture.resolve_view_hex)), 0);
  }
  for (const name of ["", "a\n", "x\u061c", "\u0085", "\u200f", "\u2069", "\ud800", "🌊".repeat(17)]) {
    assert.throws(() => encodePresenceBody({ profile: { ...presenceHuman, name }, status: "active", selection }));
  }
  assert.throws(() => encodePresenceBody({ profile: presenceAgent, status: "leave", selection }));
  assert.throws(() => decodePresenceBody(new Uint8Array(769)));
  assert.throws(() => decodeAnchorAtView(hexToBytes(fixture.capture_view_hex), idHex(55)));
  assert.throws(() => decodeResolveAnchorView(encodeCborValue(Cbor.uint(2 ** 32))));
  assert.throws(() => encodeReadQuery({ kind: "resolveAnchor", anchorBytes: Uint8Array.of(0x80) }));
  assert.throws(() => encodeReadQuery({
    kind: "anchorAt", textIdHex, scalarIndex: -1, association: "BeforeConcurrent",
  }));
});

test("collaborative presence coalesces, idles, expires by actual arrival, and ignores unrelated payloads", async t => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const document = ArcaDocumentSession.create(runtimeIds(1, 2, 3));
  const textIdHex = document.createRootText().created[0]!.idHex;
  document.insertText(textIdHex, 0, "abc");
  const peerPresence: Record<string, Uint8Array> = {};
  const sent: ArcaPresenceBody[] = [];
  const listeners = new Set<() => void>();
  const notify = () => listeners.forEach(listener => listener());
  const controller = new ArcaPresenceController({
    document,
    sessionIdHex: idHex(1),
    getSnapshot: () => ({ status: "connected", peerPresence }),
    subscribe: listener => { listeners.add(listener); return () => listeners.delete(listener); },
    sendPresence: body => sent.push(decodePresenceBody(body)),
  }, presenceAgent);
  try {
    const heartbeat = encodePresenceBody({ profile: presenceHuman, status: "active", selection: null });
    peerPresence[idHex(2)] = heartbeat;
    notify();
    const first = controller.getSnapshot();
    assert.equal(first.peers.length, 1);
    peerPresence[idHex(3)] = new TextEncoder().encode("custom payload");
    notify();
    assert.equal(first, controller.getSnapshot());
    for (const scalar of [0, 1, 2, 3]) {
      controller.setSelection({ textIdHex, startScalar: scalar, endScalar: scalar }, "abc");
    }
    t.mock.timers.tick(66);
    assert.equal(sent.length, 1);
    t.mock.timers.tick(1);
    await new Promise<void>(resolve => setImmediate(resolve));
    assert.equal(sent.length, 2);
    const selection = sent[1]!.selection!;
    assert.equal(document.resolveAnchor(selection.startAnchorBytes), 3);
    assert.deepEqual(selection.startAnchorBytes, selection.endAnchorBytes);
    t.mock.timers.tick(5000);
    assert.deepEqual(sent[2], sent[1]);
    peerPresence[idHex(2)] = heartbeat.slice();
    notify();
    assert.equal(controller.getSnapshot(), first);
    t.mock.timers.tick(10000);
    assert.equal(sent.at(-1)?.status, "idle");
    notify();
    t.mock.timers.tick(9999);
    assert.equal(controller.getSnapshot(), first);
    t.mock.timers.tick(1);
    assert.equal(controller.getSnapshot().peers.length, 0);
    notify();
    assert.equal(controller.getSnapshot().peers.length, 0);
    controller.setSelection(null);
    t.mock.timers.tick(67);
    assert.deepEqual(sent.at(-1), { profile: presenceAgent, status: "active", selection: null });
  } finally {
    controller.dispose();
    document.free();
  }
  assert.equal(listeners.size, 0);
  assert.deepEqual(sent.at(-1), { profile: presenceAgent, status: "leave", selection: null });
  const count = sent.length;
  t.mock.timers.tick(30000);
  assert.equal(sent.length, count);
});

test("collaborative presence shares anchored emoji selections across live thin and embedded sessions", async () => {
  const ids = runtimeIds(0x91, 0x92, 0x93);
  const relay = await startLiveRelayServer(ids.documentIdHex, ids.scopeIdHex);
  const document = ArcaDocumentSession.create(ids);
  const sync = new ArcaRelaySyncSession({ document, sessionIdHex: idHex(0x94) });
  const thin = new ArcaThinClient(ids);
  const human = new ArcaPresenceController(sync, presenceHuman);
  const agent = new ArcaPresenceController(thin, presenceAgent);
  const humanView = () => human.getSnapshot().peers[0];
  const agentView = () => agent.getSnapshot().peers[0];
  try {
    await Promise.all([thin.connect(relay.url), sync.connect(relay.url)]);
    const textIdHex = document.createRootText().created[0]!.idHex;
    document.insertText(textIdHex, 0, "A👋bc");
    const initial = document.stateHashHex();
    await waitForCondition(() => thin.getSnapshot().stateHashHex === initial, 5000, "initial text");
    const anchorBytes = await thin.anchorAt(textIdHex, 2, "AfterConcurrent");
    assert.deepEqual(anchorBytes, document.anchorAt(textIdHex, 2, "AfterConcurrent"));
    assert.equal(await thin.resolveAnchor(anchorBytes), 2);
    const missing = new Uint8Array(anchorBytes);
    missing[2] = missing[2]! ^ 1;
    const batch = await thin.readBatch([
      { kind: "resolveAnchor", anchorBytes: missing },
      { kind: "resolveAnchor", anchorBytes },
    ]);
    assert.deepEqual(batch.map(decodeResolveAnchorView), [null, 2]);
    human.setSelection({ textIdHex, startScalar: 1, endScalar: 3 }, "A👋bc");
    agent.setSelection({ textIdHex, startScalar: 2, endScalar: 2 }, "A👋bc");
    await waitForCondition(() => agentView()?.selection?.startScalar === 1 &&
      humanView()?.selection?.startScalar === 2, 5000, "bidirectional anchored selection");
    assert.equal(agentView()?.selection?.endScalar, 3);
    assert.deepEqual(agentView()?.profile, presenceHuman);
    assert.deepEqual(humanView()?.profile, presenceAgent);
    assert.equal(initial, document.stateHashHex());
    assert.equal(initial, thin.getSnapshot().stateHashHex);
    document.insertText(textIdHex, 0, "🐙");
    await waitForCondition(() => agentView()?.selection?.startScalar === 2 &&
      humanView()?.selection?.startScalar === 3, 5000, "selection moves after emoji prefix");
    assert.equal(agentView()?.selection?.endScalar, 4);
    assert.equal(await thin.resolveAnchor(anchorBytes), 3);
    agent.setSelection({ textIdHex, startScalar: 0, endScalar: 0 }, "A👋bc");
    await waitForCondition(() => humanView()?.selection === null, 5000, "stale capture suppressed");
    sync.disconnect();
    assert.deepEqual(human.getSnapshot().peers, []);
    human.setProfile({ ...presenceHuman, name: "Reconnected" });
    await sync.connect(relay.url);
    await waitForCondition(() => agentView()?.profile.name === "Reconnected" &&
      agentView()?.selection?.startScalar === 2, 5000, "same-session reannouncement");
    human.dispose();
    await waitForCondition(() => agent.getSnapshot().peers.length === 0, 5000, "leave");
  } finally {
    human.dispose();
    agent.dispose();
    thin.dispose();
    sync.dispose();
    document.free();
    await relay.close();
  }
});

test("collaborative presence discards superseded thin captures and batched resolutions", async t => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const ids = runtimeIds(0x11, 0x22, 0x33);
  const document = ArcaDocumentSession.create(ids);
  const textIdHex = document.createRootText().created[0]!.idHex;
  document.insertText(textIdHex, 0, "abc");
  const socket = new FakeRelaySocket();
  const thin = new ArcaThinClient({ ...ids, webSocketFactory: () => socket });
  const controller = new ArcaPresenceController(thin, presenceHuman);
  const stateHashHex = document.stateHashHex();
  const point = (n: number) => ({ textIdHex, startScalar: n, endScalar: n });
  const peer = (sequence: number, n: number | null) => socket.deliver(createPresenceUpdateFrame({
    ...ids, sequence, sessionIdHex: idHex(0x55),
    body: encodePresenceBody({
      profile: presenceAgent, status: n === null ? "leave" : "active",
      selection: n === null ? null : document.captureSelectionAnchors(textIdHex, point(n), "forward"),
    }),
  }));
  const reads = () => socket.sent.filter(frame => frame.payload.kind === "readRequest");
  const updates = () => socket.sent.flatMap(({ payload }) => payload.kind === "presenceUpdate"
    ? [decodePresenceBody(payload.body)] : []);
  const respond = (index: number, views: CborValue[], hash = stateHashHex) => socket.deliver({
    ...reads()[index]!, frameType: ArcaWireFrameType.ReadResponse,
    payload: {
      kind: "readResponse", stateHashHex: hash,
      viewBytes: encodeCborValue(Cbor.array(views.map(value => Cbor.bytes(encodeCborValue(value))))),
    },
  });
  const anchor = (n: number) => Cbor.bytes(document.anchorAt(textIdHex, n, "AfterConcurrent"));
  const resolved = (n: number) => [Cbor.uint(n), Cbor.uint(n)];
  const current = () => controller.getSnapshot().peers[0]?.selection;
  try {
    const connect = async () => {
      const connected = thin.connect("ws://fake-presence");
      socket.open();
      await socket.deliver({
        ...socket.sent.at(-1)!, frameType: ArcaWireFrameType.ServerOpen, sessionIdHex: idHex(0x44),
        payload: {
          kind: "serverOpen", maxFrameBytes: DEFAULT_MAX_FRAME_BYTES, presence: true,
          stateHashHex, registryKeysBytes: encodeCborValue(Cbor.array([])),
        },
      });
      await connected;
    };
    await connect();
    controller.setSelection(point(1));
    t.mock.timers.tick(67);
    controller.setSelection(point(2));
    controller.setSelection(point(3));
    await respond(0, [anchor(1)]);
    assert.equal(updates().length, 1, "superseded point was never announced");
    assert.equal(reads().length, 1, "capture reads are also throttled");
    t.mock.timers.tick(67);
    await respond(1, [anchor(3)]);
    assert.equal(document.resolveAnchor(updates().at(-1)!.selection!.startAnchorBytes), 3);
    controller.setSelection(point(0));
    t.mock.timers.tick(67);
    await respond(2, [anchor(0)], "ab".repeat(32));
    assert.equal(updates().at(-1)!.selection, null);
    assert.equal(thin.getSnapshot().stateHashHex, stateHashHex);

    await peer(1, 1);
    await peer(2, 2);
    await peer(3, 3);
    assert.equal(reads().length, 4, "only one resolution batch in flight");
    await respond(3, resolved(1));
    assert.equal(current(), null, "an older response must not paint the wrong point");
    await respond(4, resolved(3));
    assert.deepEqual(current(), point(3));
    const stable = controller.getSnapshot();
    await peer(4, 3);
    assert.equal(reads().length, 5, "identical heartbeat did not trigger a read");
    assert.equal(controller.getSnapshot(), stable);
    await peer(5, 2);
    assert.equal(controller.getSnapshot(), stable);
    assert.deepEqual(current(), point(3), "last resolved point remains visible until its replacement");
    await respond(5, [Cbor.null(), Cbor.null()]);
    assert.equal(current(), null);
    await peer(6, 1);
    await peer(7, null);
    await respond(6, resolved(1));
    assert.equal(controller.getSnapshot().peers.length, 0, "late resolution did not revive a departed peer");
    await peer(8, 2);
    thin.disconnect();
    assert.equal(controller.getSnapshot().peers.length, 0);
    await connect();
    await respond(7, resolved(2));
    assert.equal(controller.getSnapshot().peers.length, 0, "previous connection work is invalid");
    const sequences = socket.sent.flatMap(({ payload }) =>
      payload.kind === "presenceUpdate" ? [payload.sequence] : []);
    assert.ok(sequences.at(-1)! > sequences.at(-2)!, "a reused device slot keeps increasing its sequence");
    controller.setSelection(point(1));
    t.mock.timers.tick(67);
    controller.dispose();
    await respond(8, [anchor(1)]);
    assert.equal(updates().at(-1)?.status, "leave");
  } finally {
    controller.dispose();
    thin.dispose();
    document.free();
  }
});

test("collaborative presence accepts reused peer ids only after typed leave or expiry on both transports", async t => {
  t.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const ids = runtimeIds(0x21, 0x22, 0x23);
  const document = ArcaDocumentSession.create(ids);
  const embeddedSocket = new FakeRelaySocket();
  const embedded = await connectToFakeRelay(document, embeddedSocket);
  const thinSocket = new FakeRelaySocket();
  const thin = new ArcaThinClient({ ...ids, webSocketFactory: () => thinSocket });
  try {
    const connected = thin.connect("ws://fake-presence");
    thinSocket.open();
    await thinSocket.deliver({
      ...thinSocket.frame(0), frameType: ArcaWireFrameType.ServerOpen, sessionIdHex: idHex(0x24),
      payload: {
        kind: "serverOpen", maxFrameBytes: DEFAULT_MAX_FRAME_BYTES, presence: true,
        stateHashHex: document.stateHashHex(), registryKeysBytes: encodeCborValue(Cbor.array([])),
      },
    });
    await connected;
    const first = encodePresenceBody({ profile: presenceAgent, status: "active", selection: null });
    const returned = encodePresenceBody({ profile: presenceHuman, status: "active", selection: null });
    const leave = encodePresenceBody({ profile: presenceAgent, status: "leave", selection: null });
    const raw = Uint8Array.of(0x80);
    for (const [transport, socket] of [[thin, thinSocket], [embedded, embeddedSocket]] as const) {
      const controller = new ArcaPresenceController(transport, presenceHuman);
      try {
        const sessionIdHex = idHex(0x25);
        const send = (sequence: number, body: Uint8Array) =>
          socket.deliver(createPresenceUpdateFrame({ ...ids, sessionIdHex, sequence, body }));
        const received = () => transport.getSnapshot().peerPresence[sessionIdHex];
        const profile = () => controller.getSnapshot().peers[0]?.profile;
        await send(90, first);
        const original = received();
        await send(90, returned);
        await send(1, leave);
        assert.equal(received(), original);
        assert.deepEqual(profile(), presenceAgent);
        await send(91, leave);
        assert.equal(profile(), undefined);
        await send(1, raw);
        assert.deepEqual(received(), leave);
        await send(1, returned);
        assert.deepEqual(profile(), presenceHuman);
        await send(2, first);
        t.mock.timers.tick(19999);
        await send(1, returned);
        assert.deepEqual(profile(), presenceAgent);
        t.mock.timers.tick(1);
        assert.equal(profile(), undefined);
        await send(1, raw);
        assert.deepEqual(received(), first);
        await send(1, returned);
        assert.deepEqual(profile(), presenceHuman);
        await send(120, raw);
        t.mock.timers.tick(20000);
        await send(1, first);
        await send(2, Uint8Array.of(1));
        assert.deepEqual(received(), raw);
      } finally {
        controller.dispose();
      }
    }
  } finally {
    thin.dispose();
    embedded.dispose();
    document.free();
  }
});
