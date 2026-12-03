import { parentPort, workerData } from "node:worker_threads";

import {
  ArcaWebRuntimeHost,
  type WasmWebModuleBindings,
} from "./runtime_core";
import {
  attachBrowserWorkerHost,
  createWorkerRequestDispatcher,
  type DedicatedWorkerScopeLike,
  type WorkerRequest,
} from "./web_worker_client";

const importEsm = new Function(
  "moduleUrl",
  "return import(moduleUrl);",
) as (moduleUrl: string) => Promise<WasmWebModuleBindings>;

interface WorkerBootstrapData {
  readonly webModuleUrl: string;
}

if (parentPort) {
  const bootstrap = workerData as WorkerBootstrapData;
  let hostPromise: Promise<ArcaWebRuntimeHost> | null = null;
  const loadHost = (): Promise<ArcaWebRuntimeHost> => {
    if (!hostPromise) {
      hostPromise = importEsm(bootstrap.webModuleUrl).then(
        (bindings) => new ArcaWebRuntimeHost(bindings),
      );
    }
    return hostPromise;
  };
  const port = parentPort;
  const dispatcher = createWorkerRequestDispatcher(loadHost);
  port.on("message", (request: WorkerRequest) => {
    dispatcher.enqueue(request, (response, transferList) => {
      if (transferList && transferList.length > 0) {
        port.postMessage(response, transferList);
      } else {
        port.postMessage(response);
      }
    });
  });
} else {
  const globalScope = globalThis as unknown as Partial<DedicatedWorkerScopeLike> & {
    readonly ARCA_WEB_MODULE_URL?: string;
  };
  if (
    typeof globalScope.addEventListener === "function" &&
    typeof globalScope.postMessage === "function"
  ) {
    const defaultUrl = globalScope.ARCA_WEB_MODULE_URL ?? "./collab_wasm.mjs";
    attachBrowserWorkerHost(
      globalScope as DedicatedWorkerScopeLike,
      () => importEsm(defaultUrl),
    );
  } else {
    throw new Error(
      "worker_entry must be executed inside a Node Worker thread or browser DedicatedWorkerGlobalScope",
    );
  }
}
