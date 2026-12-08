import { existsSync } from "node:fs";
import { join } from "node:path";
import {
  registerDefaultWasmBindings,
  type WasmRuntimeBindings,
} from "./runtime_core";

const localNodeWasmPath = join(__dirname, "collab_wasm_node.js");
const nodeWasmModulePath = existsSync(localNodeWasmPath)
  ? "./collab_wasm_node"
  : "../dist/collab_wasm_node";
const nodeWasmBindings = require(nodeWasmModulePath) as WasmRuntimeBindings;

registerDefaultWasmBindings({
  abiLayout: nodeWasmBindings.abiLayout,
  abiVersion: nodeWasmBindings.abiVersion,
  checkAbiVersion: nodeWasmBindings.checkAbiVersion,
  abiCapabilities: nodeWasmBindings.abiCapabilities,
  validatePatchBatch: nodeWasmBindings.validatePatchBatch,
  decodeSuccessorIdMap: nodeWasmBindings.decodeSuccessorIdMap,
  seedAgentEntropy: nodeWasmBindings.seedAgentEntropy,
  ArcaRuntime: nodeWasmBindings.ArcaRuntime,
  Command: nodeWasmBindings.Command,
  CommandBatch: nodeWasmBindings.CommandBatch,
});

export * from "./browser";
export { ArcaWorkerRuntimeClient } from "./worker_harness";
