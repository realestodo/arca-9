import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const __dirname = dirname(fileURLToPath(import.meta.url));
const rootDir = join(__dirname, "..");
const srcDir = join(rootDir, "src");
const distDir = join(rootDir, "dist");
const esmDir = join(distDir, "esm");
const nodeWasmJsPath = join(rootDir, "generated", "collab_wasm.js");
const nodeWasmDtsPath = join(rootDir, "generated", "collab_wasm.d.ts");
const nodeWasmBinPath = join(rootDir, "generated", "collab_wasm_bg.wasm");
const nodeWasmBinDtsPath = join(rootDir, "generated", "collab_wasm_bg.wasm.d.ts");
const webWasmJsPath = join(rootDir, "generated", "web", "collab_wasm.js");
const webWasmDtsPath = join(rootDir, "generated", "web", "collab_wasm.d.ts");
const webWasmBinPath = join(rootDir, "generated", "web", "collab_wasm_bg.wasm");

const BROWSER_MODULES = [
  "core_types",
  "cbor_codec",
  "host_command",
  "reapply_plan",
  "read_surface",
  "presence",
  "patch_codec",
  "wire_frames",
  "runtime_core",
  "conformance",
  "document_session",
  "relay_reconnect",
  "device_actor",
  "relay_sync",
  "multi_feed_client",
  "thin_client",
  "plate_bridge",
  "web_worker_client",
  "browser",
];

const CLIENT_MODULES = [
  "core_types",
  "cbor_codec",
  "host_command",
  "reapply_plan",
  "read_surface",
  "presence",
  "patch_codec",
  "wire_frames",
  "multi_feed_client",
  "thin_client",
  "plate_bridge",
];

function transpileToEsm(sourceText, fileName) {
  const result = ts.transpileModule(sourceText, {
    fileName,
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.ES2022,
      strict: true,
    },
  });
  return result.outputText;
}

function rewriteRelativeImportsToMjs(code) {
  return code.replace(
    /((?:import|export)\s+(?:[^'"]*?\s+from\s+)?['"])(\.\/[a-zA-Z0-9_]+)(['"])/g,
    "$1$2.mjs$3",
  );
}

function assertBrowserClean(code, label) {
  if (/\brequire\s*\(/.test(code)) {
    throw new Error(`${label} contains forbidden CommonJS require()`);
  }
  if (/['"]node:[^'"]+['"]/.test(code)) {
    throw new Error(`${label} contains forbidden node:* built-in import`);
  }
}

mkdirSync(esmDir, { recursive: true });

// 1. Emit ONE canonical WASM binary at dist/collab_wasm_bg.wasm plus Node CJS and Web ESM glue
const nodeWasmBytes = readFileSync(nodeWasmBinPath);
const webWasmBytes = readFileSync(webWasmBinPath);
if (!nodeWasmBytes.equals(webWasmBytes)) {
  throw new Error(
    "generated/collab_wasm_bg.wasm and generated/web/collab_wasm_bg.wasm differ; single-binary dist layout requires byte-identical outputs",
  );
}
copyFileSync(webWasmBinPath, join(distDir, "collab_wasm_bg.wasm"));
copyFileSync(nodeWasmBinDtsPath, join(distDir, "collab_wasm_bg.wasm.d.ts"));

const rawNodeGlue = readFileSync(nodeWasmJsPath, "utf8");
const distNodeGlue = rawNodeGlue.replace(
  /@ts-self-types="\.\/collab_wasm\.d\.ts"/g,
  '@ts-self-types="./collab_wasm_node.d.ts"',
);
if (!distNodeGlue.includes("collab_wasm_bg.wasm")) {
  throw new Error(
    "generated/collab_wasm.js does not reference collab_wasm_bg.wasm",
  );
}
writeFileSync(join(distDir, "collab_wasm_node.js"), distNodeGlue, "utf8");
copyFileSync(nodeWasmDtsPath, join(distDir, "collab_wasm_node.d.ts"));

const rawWebGlue = readFileSync(webWasmJsPath, "utf8");
assertBrowserClean(rawWebGlue, "generated/web/collab_wasm.js");
const esmWebGlue = rawWebGlue.replace(
  /new URL\(\s*(['"])(?:\.\/)?collab_wasm_bg\.wasm\1\s*,\s*import\.meta\.url\s*\)/g,
  'new URL("../collab_wasm_bg.wasm", import.meta.url)',
);
if (esmWebGlue === rawWebGlue) {
  throw new Error(
    "failed to rewrite collab_wasm_bg.wasm URL in dist/esm/collab_wasm.mjs to ../collab_wasm_bg.wasm",
  );
}
assertBrowserClean(esmWebGlue, "dist/esm/collab_wasm.mjs");
writeFileSync(join(esmDir, "collab_wasm.mjs"), esmWebGlue, "utf8");
copyFileSync(webWasmDtsPath, join(esmDir, "collab_wasm.d.ts"));

// 2. Emit individual ESM modules in dist/esm/*.mjs
const CLIENT_MODULE_SET = new Set(CLIENT_MODULES);
const transpiledModules = new Map();
for (const modName of BROWSER_MODULES) {
  const tsPath = join(srcDir, `${modName}.ts`);
  const source = readFileSync(tsPath, "utf8");
  const rawTranspiled = transpileToEsm(source, `${modName}.ts`);
  const esmCode = rewriteRelativeImportsToMjs(rawTranspiled);
  assertBrowserClean(esmCode, `dist/esm/${modName}.mjs`);
  if (
    CLIENT_MODULE_SET.has(modName) &&
    /WebAssembly|collab_wasm|WasmRuntime|__arca_web_wasm/.test(esmCode)
  ) {
    throw new Error(
      `dist/esm/${modName}.mjs contains forbidden WASM reference`,
    );
  }
  writeFileSync(join(esmDir, `${modName}.mjs`), esmCode, "utf8");
  transpiledModules.set(modName, rawTranspiled);
}

// 3. Emit self-contained single-file browser ESM bundle: dist/browser.bundle.mjs
//    Strips intra-bundle imports/exports from internal modules and exposes the
//    complete public browser API plus `initArcaBrowserBundle(wasmInput?)`.
function stripInternalImportsAndExports(code) {
  return code
    .replace(/^\s*import\s+[^;]*?from\s+['"]\.\/[^'"]+['"];\s*$/gm, "")
    .replace(/^\s*export\s+\{[^}]*\}\s+from\s+['"]\.\/[^'"]+['"];\s*$/gm, "")
    .replace(/^\s*export\s+\*\s+from\s+['"]\.\/[^'"]+['"];\s*$/gm, "")
    .replace(/^\s*export\s+\{[^}]*\};\s*$/gm, "")
    .replace(
      /^\s*export\s+(async\s+function|function|class|const|let|var|enum)\s+/gm,
      "$1 ",
    );
}

const bundledWebGlue = rawWebGlue
  .replace(/^\s*export\s+class\s+/gm, "class ")
  .replace(/^\s*export\s+function\s+/gm, "function ")
  .replace(/^\s*export\s+\{[^}]*\};\s*$/gm, "")
  .replace(/^\s*export\s+default\s+__wbg_init;\s*$/gm, "");

const bundleParts = [
  "// Auto-generated self-contained browser ESM bundle for @arca9/collab.",
  "// Contains zero Node.js dependencies and loads collab_wasm_bg.wasm via WebAssembly.",
  "",
  "// --- [1] wasm-bindgen --target web glue ---",
  "const __arca_web_wasm = (() => {",
  bundledWebGlue,
  "  return Object.freeze({",
  "    default: __wbg_init,",
  "    initSync,",
  "    abiLayout,",
  "    abiVersion,",
  "    checkAbiVersion,",
  "    abiCapabilities,",
  "    validatePatchBatch,",
  "    decodeSuccessorIdMap,",
  "    seedAgentEntropy,",
  "    ArcaRuntime,",
  "    Command,",
  "    CommandBatch,",
  "  });",
  "})();",
  "",
];

for (const modName of BROWSER_MODULES) {
  bundleParts.push(`// --- [${modName}] ---`);
  bundleParts.push(
    stripInternalImportsAndExports(transpiledModules.get(modName)),
  );
  bundleParts.push("");
}

bundleParts.push(`
export const bundledWebWasmBindings = __arca_web_wasm;

export async function initArcaBrowserBundle(wasmInput) {
  const resolvedInput =
    wasmInput !== undefined
      ? wasmInput
      : new URL("./collab_wasm_bg.wasm", import.meta.url);
  return initializeBrowserWasmBindings(__arca_web_wasm, resolvedInput);
}

export function initArcaBrowserBundleSync(wasmBytesOrModule) {
  return initializeBrowserWasmBindingsSync(__arca_web_wasm, wasmBytesOrModule);
}

export {
  ArcaRuntime,
  ArcaWebRuntimeHost,
  EXPECTED_ABI_LAYOUT,
  MAX_SCALAR_INDEX,
  PATCH_LIST_FORMAT_VERSION,
  PROJECTION_PATCH_BATCH_VERSION,
  assertValidScalarIndex,
  createArcaError,
  encodeChangeBatchCbor,
  isArcaError,
  normalizeArcaError,
  randomNonZeroId16Hex,
  registerDefaultWasmBindings,
  sha256Bytes,
  sha256DomainSeparatedBytes,
  sha256Hex,
  verifyBindingLayout,
  applyConnectorTextPatches,
  commandBaseIdentities,
  connectorPermutations,
  runConnectorConformanceSuite,
  CBOR_MAX_INPUT_BYTES,
  CBOR_MAX_NESTING_DEPTH,
  CBOR_MAX_TOTAL_VALUES,
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  ATOMIC_GROUP_EXTENSION_KIND,
  HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG,
  HOST_COMMAND_TRANSACTION_TAG,
  INLINE_KINDS,
  MAX_HOST_PRECONDITIONS,
  PROTECTED_ACTIONS,
  SCOPE_POLICY_MARK_CATALOG_KEYS,
  appendCommentStep,
  attachToScopeRootStep,
  blockNeighbors,
  computeSubtreeViewHashHex,
  computeTextViewHashHex,
  conditionalTransactionStep,
  createChartViewStep,
  createDatasetStep,
  createHeadingStep,
  createParagraphStep,
  createRootTextStep,
  createTableViewStep,
  datasetCellKey,
  dateValue,
  decodeCreatedIdentities,
  decodeHostCommand,
  decodeHostPrecondition,
  decodeHostPreconditionValue,
  decodeRegistryKeys,
  decodeScopePolicyV1,
  decodeScopePolicyV1Value,
  encodeHostConditionalTransaction,
  encodeHostPrecondition,
  encodeHostPreconditionValue,
  encodeHostStep,
  encodeHostTransaction,
  encodeScopePolicyV1,
  extractAtomicGroupExtension,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  footnoteReferenceValue,
  inlineEquationValue,
  insertInlineStep,
  mentionValue,
  preconditionComponentLifecycle,
  preconditionFieldValueEquals,
  preconditionFrontierEquals,
  preconditionSlotChildrenEquals,
  preconditionStateHashEquals,
  preconditionSubtreeHashEquals,
  preconditionTextEquals,
  preconditionTextHashEquals,
  resolveDefinition,
  scopeIdHexOfSnapshot,
  scopePolicyV1ToCborValue,
  setCommentStatusStep,
  setDatasetCellStep,
  setScopePolicyStep,
  SUCCESSOR_ID_MAP_VERSION,
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  decodeDocumentSeal,
  decodeDocumentSealValue,
  decodePredecessorLink,
  decodePredecessorLinkValue,
  decodeSuccessorIdMap,
  decodeSuccessorIdMapValue,
  decodeSuccessorReapplyPlan,
  encodeDocumentSeal,
  encodeDocumentSealValue,
  encodePredecessorLink,
  encodePredecessorLinkValue,
  encodeSuccessorIdMap,
  encodeSuccessorIdMapValue,
  encodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  BUDGET_REPORT_VIEW_VERSION,
  MAX_READ_BATCH_QUERIES,
  decodeAnchorAtView,
  decodeResolveAnchorView,
  decodeBudgetReportView,
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeDocumentView,
  decodeEffectiveRegistryView,
  decodePlacementDiagnosticsView,
  decodeReadBatchView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeScopePolicyView,
  decodeSubtreeView,
  decodeTextView,
  encodeDocumentReadQuery,
  encodePlacementDiagnosticsQuery,
  encodeReadBatchQuery,
  encodeReadQuery,
  encodeSubtreeReadQuery,
  readSubtreeStep,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  ArcaDeviceActorLeaseManager,
  createBrowserLocalStorageDeviceActorStorage,
  createMemoryDeviceActorLock,
  createMemoryDeviceActorStorage,
  createWebLocksDeviceActorLock,
  ArcaDocumentSession,
  ArcaTextBridge,
  IMECompositionState,
  bytesToLowerHex,
  hexToFixedBytes,
  ArcaArtifactKind,
  ArcaRelaySyncSession,
  ArcaPresenceController,
  decodePresenceBody,
  encodePresenceBody,
  ArcaThinClient,
  ArcaWireFrameType,
  ARCANINE_ROOM_TICKET_PERMISSIONS,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_CHECKPOINT_LABEL_BYTES,
  MAX_CLIENT_DEVICE_ID_BYTES,
  MAX_CLIENT_OPERATION_ID_BYTES,
  MAX_FEED_BATCH_CHANGES,
  MAX_MULTI_FEED_DOCUMENT_FILTER,
  MAX_READ_STREAM_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_FRAME_TAGS,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createBulkCommandChunkFrame,
  createBulkCommandCommitFrame,
  createBulkCommandStartFrame,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createChangeGroupChunkFrame,
  createChangeGroupCommitFrame,
  createChangeGroupStartFrame,
  createCheckpointCreateFrame,
  createCheckpointDeleteFrame,
  createCheckpointListFrame,
  createCheckpointResponseFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandCreateUndoMarkFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createCommandUndoToMarkFrame,
  createConditionalChangeBatchFrame,
  createFeedBatchFrame,
  createFeedCursorExpiredFrame,
  createFeedSubscribeFrame,
  createFeedUnsubscribeFrame,
  createLineageRequestFrame,
  createMultiFeedBatchFrame,
  createMultiFeedCursorExpiredFrame,
  createMultiFeedSubscribeFrame,
  createMultiFeedUnsubscribeFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadAsOfCheckpointFrame,
  createReadBudgetReportFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createReadStreamChunkFrame,
  createReadStreamStartFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealFromCheckpointRequestFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createSuccessorIdMapRequestFrame,
  createSuccessorIdMapResponseFrame,
  createUndoMarkResponseFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  deriveServiceWriterActorId,
  encodeWireFrame,
  extractBinaryFrameData,
  extractTicketAttribution,
  extractTicketSubject,
  isArcaRoomTicketPermission,
  isTransientNackCode,
  isStateProfileIdentifier,
  parsePreconditionFailedDiagnostic,
  parseRoomLeaseHeldDiagnostic,
  validateArcaRoomTicketPermissions,
  validateServerHello,
  ArcaMultiFeedClient,
  manifestJsonToCborValue,
  flattenClassicPlateLists,
  nestClassicPlateLists,
  importPlateDocumentToThinClient,
  exportThinClientToPlateDocument,
  ArcaBrowserWorkerClient,
  attachBrowserWorkerHost,
  createWorkerRequestDispatcher,
  initializeBrowserWasmBindings,
  initializeBrowserWasmBindingsSync,
};
`);

const finalBundle = bundleParts.join("\n");
assertBrowserClean(finalBundle, "dist/browser.bundle.mjs");
writeFileSync(join(distDir, "browser.bundle.mjs"), finalBundle, "utf8");

const browserBundleDts = `// Auto-generated TypeScript declarations for @arca9/collab/browser (dist/browser.bundle.mjs).
import type {
  ArcaWebRuntimeHost,
  WasmWebModuleBindings,
  WebInitInput,
  WebSyncInitInput,
} from "./runtime_core";

export * from "./browser";

/**
 * Pre-bundled \`--target web\` \`wasm-bindgen\` bindings shipped inside \`dist/browser.bundle.mjs\`.
 */
export declare const bundledWebWasmBindings: Readonly<WasmWebModuleBindings>;

/**
 * Initializes the bundled WebAssembly runtime asynchronously (defaulting to
 * \`./collab_wasm_bg.wasm\` relative to \`dist/browser.bundle.mjs\`) and registers
 * it as the default WASM bindings for \`ArcaRuntime\` and \`ArcaDocumentSession\`.
 */
export declare function initArcaBrowserBundle(
  wasmInput?: WebInitInput | Promise<WebInitInput>,
): Promise<ArcaWebRuntimeHost>;

/**
 * Initializes the bundled WebAssembly runtime synchronously from a \`BufferSource\`
 * or \`WebAssembly.Module\` and registers it as the default WASM bindings for
 * \`ArcaRuntime\` and \`ArcaDocumentSession\`.
 */
export declare function initArcaBrowserBundleSync(
  wasmBytesOrModule: WebSyncInitInput,
): ArcaWebRuntimeHost;
`;
writeFileSync(join(distDir, "browser.bundle.d.ts"), browserBundleDts, "utf8");

// 4. Emit WASM-free thin-client ESM bundle: dist/client.bundle.mjs
const clientParts = [
  "// Auto-generated WASM-free thin-client ESM bundle for @arca9/collab/client.",
  "",
];

for (const modName of CLIENT_MODULES) {
  clientParts.push(`// --- [${modName}] ---`);
  clientParts.push(
    stripInternalImportsAndExports(transpiledModules.get(modName)),
  );
  clientParts.push("");
}

clientParts.push(`
export {
  CBOR_MAX_INPUT_BYTES,
  CBOR_MAX_NESTING_DEPTH,
  CBOR_MAX_TOTAL_VALUES,
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  MAX_SCALAR_INDEX,
  assertValidScalarIndex,
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  isArcaError,
  normalizeArcaError,
  randomNonZeroId16Hex,
  sha256Bytes,
  sha256DomainSeparatedBytes,
  sha256Hex,
  ATOMIC_GROUP_EXTENSION_KIND,
  HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG,
  HOST_COMMAND_TRANSACTION_TAG,
  INLINE_KINDS,
  MAX_HOST_PRECONDITIONS,
  PROTECTED_ACTIONS,
  SCOPE_POLICY_MARK_CATALOG_KEYS,
  appendCommentStep,
  attachToScopeRootStep,
  blockNeighbors,
  computeSubtreeViewHashHex,
  computeTextViewHashHex,
  conditionalTransactionStep,
  createChartViewStep,
  createDatasetStep,
  createHeadingStep,
  createParagraphStep,
  createRootTextStep,
  createTableViewStep,
  datasetCellKey,
  dateValue,
  decodeCreatedIdentities,
  decodeHostCommand,
  decodeHostPrecondition,
  decodeHostPreconditionValue,
  decodeRegistryKeys,
  decodeScopePolicyV1,
  decodeScopePolicyV1Value,
  encodeHostConditionalTransaction,
  encodeHostPrecondition,
  encodeHostPreconditionValue,
  encodeHostStep,
  encodeHostTransaction,
  encodeScopePolicyV1,
  extractAtomicGroupExtension,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  footnoteReferenceValue,
  inlineEquationValue,
  insertInlineStep,
  mentionValue,
  preconditionComponentLifecycle,
  preconditionFieldValueEquals,
  preconditionFrontierEquals,
  preconditionSlotChildrenEquals,
  preconditionStateHashEquals,
  preconditionSubtreeHashEquals,
  preconditionTextEquals,
  preconditionTextHashEquals,
  resolveDefinition,
  scopeIdHexOfSnapshot,
  scopePolicyV1ToCborValue,
  setCommentStatusStep,
  setDatasetCellStep,
  setScopePolicyStep,
  PATCH_LIST_FORMAT_VERSION,
  PROJECTION_PATCH_BATCH_VERSION,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  SUCCESSOR_ID_MAP_VERSION,
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  decodeDocumentSeal,
  decodeDocumentSealValue,
  decodePredecessorLink,
  decodePredecessorLinkValue,
  decodeSuccessorIdMap,
  decodeSuccessorIdMapValue,
  decodeSuccessorReapplyPlan,
  encodeDocumentSeal,
  encodeDocumentSealValue,
  encodePredecessorLink,
  encodePredecessorLinkValue,
  encodeSuccessorIdMap,
  encodeSuccessorIdMapValue,
  encodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  BUDGET_REPORT_VIEW_VERSION,
  MAX_READ_BATCH_QUERIES,
  decodeAnchorAtView,
  decodeResolveAnchorView,
  decodeBudgetReportView,
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeDocumentView,
  decodeEffectiveRegistryView,
  decodePlacementDiagnosticsView,
  decodeReadBatchView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeScopePolicyView,
  decodeSubtreeView,
  decodeTextView,
  encodeDocumentReadQuery,
  encodePlacementDiagnosticsQuery,
  encodeReadBatchQuery,
  encodeReadQuery,
  encodeSubtreeReadQuery,
  readSubtreeStep,
  ArcaArtifactKind,
  ArcaPresenceController,
  decodePresenceBody,
  encodePresenceBody,
  ArcaThinClient,
  ArcaWireFrameType,
  ARCANINE_ROOM_TICKET_PERMISSIONS,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_CHECKPOINT_LABEL_BYTES,
  MAX_CLIENT_DEVICE_ID_BYTES,
  MAX_CLIENT_OPERATION_ID_BYTES,
  MAX_FEED_BATCH_CHANGES,
  MAX_MULTI_FEED_DOCUMENT_FILTER,
  MAX_READ_STREAM_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_FRAME_TAGS,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createBulkCommandChunkFrame,
  createBulkCommandCommitFrame,
  createBulkCommandStartFrame,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createChangeGroupChunkFrame,
  createChangeGroupCommitFrame,
  createChangeGroupStartFrame,
  createCheckpointCreateFrame,
  createCheckpointDeleteFrame,
  createCheckpointListFrame,
  createCheckpointResponseFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandCreateUndoMarkFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createCommandUndoToMarkFrame,
  createConditionalChangeBatchFrame,
  createFeedBatchFrame,
  createFeedCursorExpiredFrame,
  createFeedSubscribeFrame,
  createFeedUnsubscribeFrame,
  createLineageRequestFrame,
  createMultiFeedBatchFrame,
  createMultiFeedCursorExpiredFrame,
  createMultiFeedSubscribeFrame,
  createMultiFeedUnsubscribeFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadAsOfCheckpointFrame,
  createReadBudgetReportFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createReadStreamChunkFrame,
  createReadStreamStartFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealFromCheckpointRequestFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createSuccessorIdMapRequestFrame,
  createSuccessorIdMapResponseFrame,
  createUndoMarkResponseFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  deriveServiceWriterActorId,
  encodeWireFrame,
  extractBinaryFrameData,
  extractTicketAttribution,
  extractTicketSubject,
  isArcaRoomTicketPermission,
  isTransientNackCode,
  isStateProfileIdentifier,
  parsePreconditionFailedDiagnostic,
  parseRoomLeaseHeldDiagnostic,
  validateArcaRoomTicketPermissions,
  validateServerHello,
  ArcaMultiFeedClient,
  manifestJsonToCborValue,
  flattenClassicPlateLists,
  nestClassicPlateLists,
  importPlateDocumentToThinClient,
  exportThinClientToPlateDocument,
};
`);

const clientBundle = clientParts.join("\n");
assertBrowserClean(clientBundle, "dist/client.bundle.mjs");
if (/WebAssembly|collab_wasm|WasmRuntime|__arca_web_wasm/.test(clientBundle)) {
  throw new Error("dist/client.bundle.mjs contains forbidden WASM reference");
}
writeFileSync(join(distDir, "client.bundle.mjs"), clientBundle, "utf8");
