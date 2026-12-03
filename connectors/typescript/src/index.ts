import {
  abiCapabilities as nodeWasmAbiCapabilities,
  abiLayout as nodeWasmAbiLayout,
  abiVersion as nodeWasmAbiVersion,
  ArcaRuntime as NodeWasmRuntime,
  checkAbiVersion as nodeWasmCheckAbiVersion,
  Command as NodeWasmCommand,
  CommandBatch as NodeWasmCommandBatch,
  validatePatchBatch as nodeWasmValidatePatchBatch,
} from "../generated/collab_wasm";
import { registerDefaultWasmBindings } from "./runtime_core";

registerDefaultWasmBindings({
  abiLayout: nodeWasmAbiLayout,
  abiVersion: nodeWasmAbiVersion,
  checkAbiVersion: nodeWasmCheckAbiVersion,
  abiCapabilities: nodeWasmAbiCapabilities,
  validatePatchBatch: nodeWasmValidatePatchBatch,
  ArcaRuntime: NodeWasmRuntime,
  Command: NodeWasmCommand,
  CommandBatch: NodeWasmCommandBatch,
});

export * from "./browser";
export { ArcaWorkerRuntimeClient } from "./worker_harness";
