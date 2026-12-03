import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const __dirname = dirname(fileURLToPath(import.meta.url));
const rootDir = join(__dirname, "..");
const srcDir = join(rootDir, "src");
const distDir = join(rootDir, "dist");
const esmDir = join(distDir, "esm");
const webWasmJsPath = join(rootDir, "generated", "web", "collab_wasm.js");
const webWasmBinPath = join(rootDir, "generated", "web", "collab_wasm_bg.wasm");

const BROWSER_MODULES = [
  "core_types",
  "cbor_codec",
  "host_command",
  "reapply_plan",
  "read_surface",
  "patch_codec",
  "wire_frames",
  "runtime_core",
  "conformance",
  "document_session",
  "relay_sync",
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
  "patch_codec",
  "wire_frames",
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

// 1. Copy generated web WASM glue + binary into dist/ and dist/esm/
const rawWebGlue = readFileSync(webWasmJsPath, "utf8");
assertBrowserClean(rawWebGlue, "generated/web/collab_wasm.js");
writeFileSync(join(esmDir, "collab_wasm.mjs"), rawWebGlue, "utf8");
copyFileSync(webWasmBinPath, join(esmDir, "collab_wasm_bg.wasm"));
copyFileSync(webWasmBinPath, join(distDir, "collab_wasm_bg.wasm"));

// 2. Emit individual ESM modules in dist/esm/*.mjs
const transpiledModules = new Map();
for (const modName of BROWSER_MODULES) {
  const tsPath = join(srcDir, `${modName}.ts`);
  const source = readFileSync(tsPath, "utf8");
  const rawTranspiled = transpileToEsm(source, `${modName}.ts`);
  const esmCode = rewriteRelativeImportsToMjs(rawTranspiled);
  assertBrowserClean(esmCode, `dist/esm/${modName}.mjs`);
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
  registerDefaultWasmBindings,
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
  HOST_COMMAND_TRANSACTION_TAG,
  INLINE_KINDS,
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
  dateValue,
  decodeCreatedIdentities,
  decodeHostCommand,
  decodeRegistryKeys,
  encodeHostStep,
  encodeHostTransaction,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  footnoteReferenceValue,
  inlineEquationValue,
  insertInlineStep,
  mentionValue,
  resolveDefinition,
  scopeIdHexOfSnapshot,
  setCommentStatusStep,
  setDatasetCellStep,
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  decodeDocumentSeal,
  decodeDocumentSealValue,
  decodePredecessorLink,
  decodePredecessorLinkValue,
  decodeSuccessorReapplyPlan,
  encodeDocumentSeal,
  encodeDocumentSealValue,
  encodePredecessorLink,
  encodePredecessorLinkValue,
  encodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeEffectiveRegistryView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeTextView,
  encodeReadQuery,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  ArcaDocumentSession,
  ArcaTextBridge,
  IMECompositionState,
  bytesToLowerHex,
  hexToFixedBytes,
  ArcaArtifactKind,
  ArcaRelaySyncSession,
  ArcaThinClient,
  ArcaWireFrameType,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createLineageRequestFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  encodeWireFrame,
  extractBinaryFrameData,
  isTransientNackCode,
  isStateProfileIdentifier,
  validateServerHello,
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
  HOST_COMMAND_TRANSACTION_TAG,
  INLINE_KINDS,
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
  dateValue,
  decodeCreatedIdentities,
  decodeHostCommand,
  decodeRegistryKeys,
  encodeHostStep,
  encodeHostTransaction,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  footnoteReferenceValue,
  inlineEquationValue,
  insertInlineStep,
  mentionValue,
  resolveDefinition,
  scopeIdHexOfSnapshot,
  setCommentStatusStep,
  setDatasetCellStep,
  PATCH_LIST_FORMAT_VERSION,
  PROJECTION_PATCH_BATCH_VERSION,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  SUCCESSOR_REAPPLY_PLAN_VERSION,
  decodeDocumentSeal,
  decodeDocumentSealValue,
  decodePredecessorLink,
  decodePredecessorLinkValue,
  decodeSuccessorReapplyPlan,
  encodeDocumentSeal,
  encodeDocumentSealValue,
  encodePredecessorLink,
  encodePredecessorLinkValue,
  encodeSuccessorReapplyPlan,
  parseDocumentSealedDiagnostic,
  decodeCommentIds,
  decodeCommentView,
  decodeComponentChildren,
  decodeComponentView,
  decodeEffectiveRegistryView,
  decodeReferenceResolutionView,
  decodeRootTexts,
  decodeTextView,
  encodeReadQuery,
  ArcaArtifactKind,
  ArcaThinClient,
  ArcaWireFrameType,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  CANONICAL_STATE_EPOCH,
  CHANGE_BODY_VERSION,
  DEFAULT_MAX_FRAME_BYTES,
  MAX_SNAPSHOT_CHUNK_DATA_BYTES,
  SNAPSHOT_BLOB_VERSION,
  TRANSIENT_NACK_CODES,
  WIRE_PROTOCOL_VERSION,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createClientHelloFrame,
  createClientOpenFrame,
  createCloseFrame,
  createCommandCloseUndoGroupFrame,
  createCommandExecuteFrame,
  createCommandExecuteReapplyPlanFrame,
  createCommandRedoFrame,
  createCommandUndoFrame,
  createLineageRequestFrame,
  createPingFrame,
  createPlanReapplyChangesFrame,
  createPlanReapplyCommandsFrame,
  createPlanReapplyResponseFrame,
  createPongFrame,
  createPresenceUpdateFrame,
  createReadQueryFrame,
  createReadRegistryKeysFrame,
  createRelayNackError,
  createScopeLineageFrame,
  createSealRequestFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  createVersionSummaryFrame,
  decodeWireFrame,
  defaultWebSocketFactory,
  encodeWireFrame,
  extractBinaryFrameData,
  isTransientNackCode,
  isStateProfileIdentifier,
  validateServerHello,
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
