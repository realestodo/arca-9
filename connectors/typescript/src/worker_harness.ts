import { existsSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { Worker } from "node:worker_threads";

import type {
  ConformanceVectorBundle,
  ConnectorVectorDigest,
} from "./conformance";
import {
  decodeBudgetReportView,
  decodeComponentChildren,
  decodeDocumentView,
  decodeEffectiveRegistryView,
  decodePlacementDiagnosticsView,
  decodeReadBatchView,
  decodeReferenceResolutionView,
  decodeScopePolicyView,
  decodeSubtreeView,
  encodeDocumentReadQuery,
  encodePlacementDiagnosticsQuery,
  encodeReadBatchQuery,
  encodeReadQuery,
  encodeSubtreeReadQuery,
  type BudgetReportView,
  type DocumentReadOptions,
  type DocumentView,
  type EffectiveRegistryEntryView,
  type PlacementDiagnosticView,
  type ReadQuerySingle,
  type ReferenceResolutionView,
  type ScopePolicyState,
  type SubtreeReadOptions,
  type SubtreeView,
} from "./read_surface";
import type { ArcaSuccessorIdMap } from "./reapply_plan";
import {
  assertValidScalarIndex,
  createArcaError,
  encodeChangeBatchCbor,
  validateRuntimeCommandSpec,
  type AbiCapabilitiesRecord,
  type AbiVersionRecord,
  type AnchorAssociation,
  type ApplyResult,
  type BudgetReportSnapshot,
  type BudgetUsageSnapshot,
  type ChartProjectionSnapshot,
  type ChunkedCommitResult,
  type CommandResult,
  type CommitResult,
  type DeferredApplyResult,
  type DeferredChunkedCommitResult,
  type DeferredCommitResult,
  type DeferredUndoToMarkResult,
  type MarkBoundaryMode,
  type MarkValueInput,
  type PatchBatchValidationResult,
  type ProjectedApplyResult,
  type ProjectedCommitResult,
  type ProjectedDeferredApplyResult,
  type ProjectedDeferredCommitResult,
  type ProjectedSnapshotResult,
  type ProjectionCursor,
  type RuntimeCommandSpec,
  type RuntimeIds,
  type ScalarRange,
  type SnapshotArtifact,
  type TableProjectionSnapshot,
  type UndoToMarkResult,
} from "./runtime_core";
import type {
  WorkerFailureResponse,
  WorkerRequest,
  WorkerResponse,
  WorkerSuccessResponse,
} from "./web_worker_client";

export type {
  WorkerFailureResponse,
  WorkerRequest,
  WorkerResponse,
  WorkerSuccessResponse,
} from "./web_worker_client";

interface PendingRequest {
  readonly resolve: (response: WorkerSuccessResponse) => void;
  readonly reject: (error: unknown) => void;
}

function prepareTransferableBytes(
  view: Uint8Array,
  transferBuffer: boolean,
  seen: Set<ArrayBuffer> = new Set<ArrayBuffer>(),
): { readonly payload: Uint8Array; readonly transfer: ArrayBuffer[] | undefined } {
  if (!transferBuffer) {
    const copy = new Uint8Array(view.byteLength);
    copy.set(view);
    return { payload: copy, transfer: undefined };
  }
  const isNodeBuffer = typeof Buffer !== "undefined" && Buffer.isBuffer(view);
  const rawBuffer = view.buffer;
  if (
    !isNodeBuffer &&
    rawBuffer instanceof ArrayBuffer &&
    view.byteOffset === 0 &&
    view.byteLength === rawBuffer.byteLength &&
    !seen.has(rawBuffer)
  ) {
    seen.add(rawBuffer);
    return { payload: view, transfer: [rawBuffer] };
  }
  const clone = new Uint8Array(view.byteLength);
  clone.set(view);
  seen.add(clone.buffer);
  return { payload: clone, transfer: [clone.buffer] };
}

export class ArcaWorkerRuntimeClient {
  private readonly worker: Worker;
  private readonly pending = new Map<number, PendingRequest>();
  private nextRequestId = 1;
  private terminated = false;

  constructor(options?: {
    readonly webModulePath?: string;
    readonly webModuleUrl?: string;
  }) {
    const localWebModulePath = join(__dirname, "esm/collab_wasm.mjs");
    const defaultWebModulePath = existsSync(localWebModulePath)
      ? localWebModulePath
      : join(__dirname, "../dist/esm/collab_wasm.mjs");
    const webModulePath = options?.webModulePath ?? defaultWebModulePath;
    const webModuleUrl =
      options?.webModuleUrl ?? pathToFileURL(webModulePath).href;
    const workerEntryPath = join(__dirname, "worker_entry.js");

    this.worker = new Worker(workerEntryPath, {
      workerData: { webModuleUrl },
    });

    this.worker.on("message", (response: WorkerResponse) => {
      const entry = this.pending.get(response.id);
      if (!entry) {
        return;
      }
      this.pending.delete(response.id);
      if (response.ok) {
        entry.resolve(response);
      } else {
        entry.reject(response.error);
      }
    });

    this.worker.on("error", (error) => {
      this.rejectAllPending(error);
    });

    this.worker.on("exit", (code) => {
      this.terminated = true;
      this.rejectAllPending(
        createArcaError(
          "WorkerTerminated",
          `Worker exited before completing pending request (exit code ${String(code)})`,
        ),
      );
    });
  }

  async initSync(wasmBytes: Uint8Array, transferBuffer = false): Promise<void> {
    const { payload, transfer } = prepareTransferableBytes(
      wasmBytes,
      transferBuffer,
    );
    await this.request(
      {
        id: this.allocateId(),
        kind: "init_sync",
        wasmBytes: payload,
      },
      transfer,
    );
  }

  async initAsync(
    wasmBytes: Uint8Array,
    options?: {
      readonly useStreamingResponse?: boolean;
      readonly transferBuffer?: boolean;
    },
  ): Promise<void> {
    const transferBuffer = options?.transferBuffer ?? false;
    const { payload, transfer } = prepareTransferableBytes(
      wasmBytes,
      transferBuffer,
    );
    await this.request(
      {
        id: this.allocateId(),
        kind: "init_async",
        wasmBytes: payload,
        useStreamingResponse: options?.useStreamingResponse,
      },
      transfer,
    );
  }

  async abiVersion(): Promise<AbiVersionRecord> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "abi_version",
    });
    if (response.kind !== "abi_version") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.version;
  }

  async checkAbiVersion(
    expectedMajor: number,
    minimumMinor: number,
  ): Promise<AbiVersionRecord> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "check_abi_version",
      expectedMajor,
      minimumMinor,
    });
    if (response.kind !== "abi_version") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.version;
  }

  async abiCapabilities(): Promise<AbiCapabilitiesRecord> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "abi_capabilities",
    });
    if (response.kind !== "abi_capabilities") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.capabilities;
  }

  async validatePatchBatch(
    currentInstanceIdHex: string,
    currentRevision: number | bigint,
    patchBatchCbor: Uint8Array,
  ): Promise<PatchBatchValidationResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "validate_patch_batch",
      currentInstanceIdHex,
      currentRevision: BigInt(currentRevision),
      patchBatchCbor: new Uint8Array(patchBatchCbor),
    });
    if (response.kind !== "patch_batch_validation") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.validation;
  }

  async create(runtimeId: string, ids: RuntimeIds): Promise<void> {
    await this.request({
      id: this.allocateId(),
      kind: "create",
      runtimeId,
      ids,
    });
  }

  async fromSnapshot(
    runtimeId: string,
    snapshotBlobBytes: Uint8Array,
    actorIdHex: string,
    transferBuffer = false,
  ): Promise<void> {
    const { payload, transfer } = prepareTransferableBytes(
      snapshotBlobBytes,
      transferBuffer,
    );
    await this.request(
      {
        id: this.allocateId(),
        kind: "from_snapshot",
        runtimeId,
        snapshotBlobBytes: payload,
        actorIdHex,
      },
      transfer,
    );
  }

  async documentIdHex(runtimeId: string): Promise<string> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "document_id",
      runtimeId,
    });
    if (response.kind !== "id_hex") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.idHex;
  }

  async scopeIdHex(runtimeId: string): Promise<string> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "scope_id",
      runtimeId,
    });
    if (response.kind !== "id_hex") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.idHex;
  }

  async actorIdHex(runtimeId: string): Promise<string> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "actor_id",
      runtimeId,
    });
    if (response.kind !== "id_hex") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.idHex;
  }

  async insertText(
    runtimeId: string,
    textIdHex: string,
    scalarIndex: number,
    text: string,
  ): Promise<CommitResult> {
    const validScalarIndex = assertValidScalarIndex(scalarIndex, "scalarIndex");
    const response = await this.request({
      id: this.allocateId(),
      kind: "insert_text",
      runtimeId,
      textIdHex,
      scalarIndex: validScalarIndex,
      text,
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async setMark(
    runtimeId: string,
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: MarkValueInput,
    boundaryMode: MarkBoundaryMode,
  ): Promise<CommitResult> {
    const validStart = assertValidScalarIndex(startScalar, "startScalar");
    const validEnd = assertValidScalarIndex(endScalar, "endScalar");
    const response = await this.request({
      id: this.allocateId(),
      kind: "set_mark",
      runtimeId,
      textIdHex,
      startScalar: validStart,
      endScalar: validEnd,
      key,
      value,
      boundaryMode,
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async executeSingle(
    runtimeId: string,
    command: RuntimeCommandSpec,
  ): Promise<CommitResult> {
    validateRuntimeCommandSpec(command);
    const response = await this.request({
      id: this.allocateId(),
      kind: "execute_single",
      runtimeId,
      command,
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async beginTransaction(runtimeId: string, undoable = true): Promise<bigint> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "begin_transaction",
      runtimeId,
      undoable,
    });
    if (response.kind !== "tx_handle") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.txHandle;
  }

  async executeCommand(
    runtimeId: string,
    txHandle: number | bigint,
    command: RuntimeCommandSpec,
  ): Promise<CommandResult> {
    validateRuntimeCommandSpec(command);
    const response = await this.request({
      id: this.allocateId(),
      kind: "execute_command",
      runtimeId,
      txHandle: BigInt(txHandle),
      command,
    });
    if (response.kind !== "command_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  /** Runs one host command as one atomic transaction (`ArcaRuntime.transactHostCommand`). */
  async transactHostCommand(
    runtimeId: string,
    undoable: boolean,
    command: Uint8Array,
  ): Promise<CommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact_host_command",
      runtimeId,
      undoable,
      command,
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  /** Deferred-hash variant of `transactHostCommand` (`ArcaRuntime.transactHostCommandDeferredHash`). */
  async transactHostCommandDeferredHash(
    runtimeId: string,
    undoable: boolean,
    command: Uint8Array,
  ): Promise<DeferredCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact_host_command_deferred_hash",
      runtimeId,
      undoable,
      command: new Uint8Array(command),
    });
    if (response.kind !== "deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  /** Runs one host step command inside an open transaction (`ArcaRuntime.executeHostCommand`). */
  async executeHostCommand(
    runtimeId: string,
    txHandle: number | bigint,
    command: Uint8Array,
  ): Promise<CommandResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "execute_host_command",
      runtimeId,
      txHandle: BigInt(txHandle),
      command,
    });
    if (response.kind !== "command_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  /** Sets local structural authoring privileges (`ArcaRuntime.setAuthoringPrivileges`). */
  async setAuthoringPrivileges(
    runtimeId: string,
    structural: boolean,
  ): Promise<void> {
    await this.request({
      id: this.allocateId(),
      kind: "set_authoring_privileges",
      runtimeId,
      structural,
    });
  }

  /** Returns whether the runtime holds structural authoring privileges (`ArcaRuntime.hasStructuralPrivilege`). */
  async hasStructuralPrivilege(runtimeId: string): Promise<boolean> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "has_structural_privilege",
      runtimeId,
    });
    if (response.kind !== "structural_privilege") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.structural;
  }

  /** Sets the default `ChangeMetadata.principal_id` stamped onto locally authored changes (`ArcaRuntime.setPrincipalId`). */
  async setPrincipalId(
    runtimeId: string,
    principalId: string | null,
  ): Promise<void> {
    await this.request({
      id: this.allocateId(),
      kind: "set_principal_id",
      runtimeId,
      principalId,
    });
  }

  /** Returns the default `ChangeMetadata.principal_id` configured on the runtime (`ArcaRuntime.principalId`). */
  async principalId(runtimeId: string): Promise<string | null> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "principal_id",
      runtimeId,
    });
    if (response.kind !== "principal_id") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.principalId;
  }

  /** The executed state-profile set (`ArcaRuntime.stateProfiles`). */
  async stateProfiles(runtimeId: string): Promise<readonly string[]> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "state_profiles",
      runtimeId,
    });
    if (response.kind !== "state_profiles") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.profiles;
  }

  /** The canonical `registry-keys` list of the effective registry (`ArcaRuntime.registryKeysBytes`). */
  async registryKeysBytes(runtimeId: string): Promise<Uint8Array> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "registry_keys",
      runtimeId,
    });
    if (response.kind !== "registry_keys") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.keysBytes;
  }

  /** Answers one read query with the canonical CBOR of its view (`ArcaRuntime.readBytes`). */
  async readBytes(runtimeId: string, query: Uint8Array): Promise<Uint8Array> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "read",
      runtimeId,
      query,
    });
    if (response.kind !== "read") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.viewBytes;
  }

  /** Convenience helper returning the attached children of the scope root in order. */
  async rootChildren(runtimeId: string): Promise<readonly string[]> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeReadQuery({ kind: "children", target: { kind: "scopeRoot" } }),
    );
    return decodeComponentChildren(viewBytes);
  }

  /** Resolves one declared reference field on `componentIdHex` (read query 7). */
  async resolveReference(
    runtimeId: string,
    componentIdHex: string,
    field: string,
  ): Promise<ReferenceResolutionView> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeReadQuery({ kind: "resolveReference", componentIdHex, field }),
    );
    return decodeReferenceResolutionView(viewBytes);
  }

  /** Reads every definition in the effective registry sorted by definition hash (read query 8). */
  async effectiveRegistry(
    runtimeId: string,
  ): Promise<readonly EffectiveRegistryEntryView[]> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeReadQuery({ kind: "effectiveRegistry" }),
    );
    return decodeEffectiveRegistryView(viewBytes);
  }

  /** Reads the canonical scope-policy state (read query 9, ADR-0027), or `null` when unset. */
  async readScopePolicy(runtimeId: string): Promise<ScopePolicyState | null> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeReadQuery({ kind: "scopePolicy" }),
    );
    return decodeScopePolicyView(viewBytes);
  }

  async readSubtree(
    runtimeId: string,
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<SubtreeView> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeSubtreeReadQuery(componentIdHex, options),
    );
    return decodeSubtreeView(viewBytes);
  }

  async readDocument(
    runtimeId: string,
    options?: DocumentReadOptions,
  ): Promise<DocumentView> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeDocumentReadQuery(options),
    );
    return decodeDocumentView(viewBytes);
  }

  async readBatch(
    runtimeId: string,
    queries: readonly ReadQuerySingle[],
  ): Promise<readonly Uint8Array[]> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeReadBatchQuery(queries),
    );
    return decodeReadBatchView(viewBytes);
  }

  async readPlacementDiagnostics(
    runtimeId: string,
  ): Promise<readonly PlacementDiagnosticView[]> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodePlacementDiagnosticsQuery(),
    );
    return decodePlacementDiagnosticsView(viewBytes);
  }

  async budgetUsage(runtimeId: string): Promise<BudgetUsageSnapshot> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "budget_usage",
      runtimeId,
    });
    if (response.kind !== "budget_usage") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.usage;
  }

  async budgetReport(runtimeId: string): Promise<BudgetReportSnapshot> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "budget_report",
      runtimeId,
    });
    if (response.kind !== "budget_report") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.report;
  }

  async checkedBudgetReport(
    runtimeId: string,
    options?: { readonly exact?: boolean },
  ): Promise<BudgetReportSnapshot> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "checked_budget_report",
      runtimeId,
      ...(options?.exact !== undefined ? { exact: options.exact } : {}),
    });
    if (response.kind !== "budget_report") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.report;
  }

  async exactBudgetReport(runtimeId: string): Promise<BudgetReportSnapshot> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "exact_budget_report",
      runtimeId,
    });
    if (response.kind !== "budget_report") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.report;
  }

  async budgetReportCbor(runtimeId: string): Promise<Uint8Array> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "budget_report_cbor",
      runtimeId,
    });
    if (response.kind !== "bytes") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.bytes;
  }

  async readBudgetReport(runtimeId: string): Promise<BudgetReportView> {
    return decodeBudgetReportView(await this.budgetReportCbor(runtimeId));
  }

  async undoDepth(runtimeId: string): Promise<number> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "undo_depth",
      runtimeId,
    });
    if (response.kind !== "count") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.count;
  }

  async redoDepth(runtimeId: string): Promise<number> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "redo_depth",
      runtimeId,
    });
    if (response.kind !== "count") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.count;
  }

  async undoMark(runtimeId: string): Promise<bigint> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "undo_mark",
      runtimeId,
    });
    if (response.kind !== "mark_id") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.markId;
  }

  async undoToMark(
    runtimeId: string,
    markId: number | bigint,
  ): Promise<UndoToMarkResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "undo_to_mark",
      runtimeId,
      markId: BigInt(markId),
    });
    if (response.kind !== "undo_to_mark_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async undoToMarkDeferredHash(
    runtimeId: string,
    markId: number | bigint,
  ): Promise<DeferredUndoToMarkResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "undo_to_mark_deferred_hash",
      runtimeId,
      markId: BigInt(markId),
    });
    if (response.kind !== "deferred_undo_to_mark_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async commitTransactionChunked(
    runtimeId: string,
    txHandle: number | bigint,
  ): Promise<ChunkedCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "commit_transaction_chunked",
      runtimeId,
      txHandle: BigInt(txHandle),
    });
    if (response.kind !== "chunked_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async commitTransactionChunkedDeferredHash(
    runtimeId: string,
    txHandle: number | bigint,
  ): Promise<DeferredChunkedCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "commit_transaction_chunked_deferred_hash",
      runtimeId,
      txHandle: BigInt(txHandle),
    });
    if (response.kind !== "deferred_chunked_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async transactHostCommandChunked(
    runtimeId: string,
    undoable: boolean,
    command: Uint8Array,
  ): Promise<ChunkedCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact_host_command_chunked",
      runtimeId,
      undoable,
      command: new Uint8Array(command),
    });
    if (response.kind !== "chunked_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async transactHostCommandChunkedDeferredHash(
    runtimeId: string,
    undoable: boolean,
    command: Uint8Array,
  ): Promise<DeferredChunkedCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact_host_command_chunked_deferred_hash",
      runtimeId,
      undoable,
      command: new Uint8Array(command),
    });
    if (response.kind !== "deferred_chunked_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async tombstoneSubtree(
    runtimeId: string,
    componentIdHex: string,
    undoable = true,
  ): Promise<CommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "tombstone_subtree",
      runtimeId,
      componentIdHex,
      undoable,
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async tombstoneSubtreeDeferredHash(
    runtimeId: string,
    componentIdHex: string,
    undoable = true,
  ): Promise<DeferredCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "tombstone_subtree_deferred_hash",
      runtimeId,
      componentIdHex,
      undoable,
    });
    if (response.kind !== "deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async tombstoneSubtreeChunked(
    runtimeId: string,
    componentIdHex: string,
    undoable = true,
  ): Promise<ChunkedCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "tombstone_subtree_chunked",
      runtimeId,
      componentIdHex,
      undoable,
    });
    if (response.kind !== "chunked_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async tombstoneSubtreeChunkedDeferredHash(
    runtimeId: string,
    componentIdHex: string,
    undoable = true,
  ): Promise<DeferredChunkedCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "tombstone_subtree_chunked_deferred_hash",
      runtimeId,
      componentIdHex,
      undoable,
    });
    if (response.kind !== "deferred_chunked_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async lastErrorMessage(runtimeId: string): Promise<string | null> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "last_error_message",
      runtimeId,
    });
    if (response.kind !== "optional_string") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.value;
  }

  async decodeSuccessorIdMap(cborBytes: Uint8Array): Promise<ArcaSuccessorIdMap> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "decode_successor_id_map",
      cborBytes: new Uint8Array(cborBytes),
    });
    if (response.kind !== "successor_id_map") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.successorIdMap;
  }

  async commitTransaction(
    runtimeId: string,
    txHandle: number | bigint,
  ): Promise<CommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "commit_transaction",
      runtimeId,
      txHandle: BigInt(txHandle),
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async commitTransactionDeferredHash(
    runtimeId: string,
    txHandle: number | bigint,
  ): Promise<DeferredCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "commit_transaction_deferred_hash",
      runtimeId,
      txHandle: BigInt(txHandle),
    });
    if (response.kind !== "deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async abortTransaction(
    runtimeId: string,
    txHandle: number | bigint,
  ): Promise<void> {
    await this.request({
      id: this.allocateId(),
      kind: "abort_transaction",
      runtimeId,
      txHandle: BigInt(txHandle),
    });
  }

  async transact(
    runtimeId: string,
    undoable: boolean,
    commands: readonly RuntimeCommandSpec[],
  ): Promise<CommitResult> {
    for (const command of commands) {
      validateRuntimeCommandSpec(command);
    }
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact",
      runtimeId,
      undoable,
      commands,
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async transactDeferredHash(
    runtimeId: string,
    undoable: boolean,
    commands: readonly RuntimeCommandSpec[],
  ): Promise<DeferredCommitResult> {
    for (const command of commands) {
      validateRuntimeCommandSpec(command);
    }
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact_deferred_hash",
      runtimeId,
      undoable,
      commands,
    });
    if (response.kind !== "deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async undoChange(
    runtimeId: string,
    targetChangeIdHex: string,
  ): Promise<CommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "undo_change",
      runtimeId,
      targetChangeIdHex,
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async undoChangeDeferredHash(
    runtimeId: string,
    targetChangeIdHex: string,
  ): Promise<DeferredCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "undo_change_deferred_hash",
      runtimeId,
      targetChangeIdHex,
    });
    if (response.kind !== "deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async undoSessionDeferredHash(
    runtimeId: string,
  ): Promise<DeferredCommitResult | undefined> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "undo_session_deferred_hash",
      runtimeId,
    });
    if (response.kind !== "optional_deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async redoSessionDeferredHash(
    runtimeId: string,
  ): Promise<DeferredCommitResult | undefined> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "redo_session_deferred_hash",
      runtimeId,
    });
    if (response.kind !== "optional_deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async applyChange(
    runtimeId: string,
    changeBytes: Uint8Array,
    transferBuffer = false,
  ): Promise<ApplyResult> {
    const { payload, transfer } = prepareTransferableBytes(
      changeBytes,
      transferBuffer,
    );
    const response = await this.request(
      {
        id: this.allocateId(),
        kind: "apply_change",
        runtimeId,
        changeBytes: payload,
      },
      transfer,
    );
    if (response.kind !== "apply_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async applyChangeDeferredHash(
    runtimeId: string,
    changeBytes: Uint8Array,
    transferBuffer = false,
  ): Promise<DeferredApplyResult> {
    const { payload, transfer } = prepareTransferableBytes(
      changeBytes,
      transferBuffer,
    );
    const response = await this.request(
      {
        id: this.allocateId(),
        kind: "apply_change_deferred_hash",
        runtimeId,
        changeBytes: payload,
      },
      transfer,
    );
    if (response.kind !== "deferred_apply_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async applyChanges(
    runtimeId: string,
    changesOrCbor: readonly Uint8Array[] | Uint8Array,
    transferBuffer = false,
  ): Promise<ApplyResult> {
    const { payload: encoded, transfer } =
      changesOrCbor instanceof Uint8Array
        ? prepareTransferableBytes(changesOrCbor, transferBuffer)
        : prepareTransferableBytes(
            encodeChangeBatchCbor(changesOrCbor),
            transferBuffer,
          );
    const response = await this.request(
      {
        id: this.allocateId(),
        kind: "apply_changes",
        runtimeId,
        changesCbor: encoded,
      },
      transfer,
    );
    if (response.kind !== "apply_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async applyChangesDeferredHash(
    runtimeId: string,
    changesOrCbor: readonly Uint8Array[] | Uint8Array,
    transferBuffer = false,
  ): Promise<DeferredApplyResult> {
    const { payload: encoded, transfer } =
      changesOrCbor instanceof Uint8Array
        ? prepareTransferableBytes(changesOrCbor, transferBuffer)
        : prepareTransferableBytes(
            encodeChangeBatchCbor(changesOrCbor),
            transferBuffer,
          );
    const response = await this.request(
      {
        id: this.allocateId(),
        kind: "apply_changes_deferred_hash",
        runtimeId,
        changesCbor: encoded,
      },
      transfer,
    );
    if (response.kind !== "deferred_apply_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

  async projectionCursor(runtimeId: string): Promise<ProjectionCursor> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "projection_cursor",
      runtimeId,
    });
    if (response.kind !== "projection_cursor") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.cursor;
  }

  async projectionSnapshot(
    runtimeId: string,
  ): Promise<ProjectedSnapshotResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "projection_snapshot",
      runtimeId,
    });
    if (response.kind !== "projection_snapshot") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.snapshot;
  }

  async transactProjectedHostCommand(
    runtimeId: string,
    expectedInstanceIdHex: string,
    expectedRevision: number | bigint,
    undoable: boolean,
    command: Uint8Array,
  ): Promise<ProjectedCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact_projected_host_command",
      runtimeId,
      expectedInstanceIdHex,
      expectedRevision: BigInt(expectedRevision),
      undoable,
      command: new Uint8Array(command),
    });
    if (response.kind !== "projected_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.projected;
  }

  async applyChangesProjected(
    runtimeId: string,
    changesOrCbor: readonly Uint8Array[] | Uint8Array,
  ): Promise<ProjectedApplyResult> {
    const changesCbor =
      changesOrCbor instanceof Uint8Array
        ? new Uint8Array(changesOrCbor)
        : encodeChangeBatchCbor(changesOrCbor);
    const response = await this.request({
      id: this.allocateId(),
      kind: "apply_changes_projected",
      runtimeId,
      changesCbor,
    });
    if (response.kind !== "projected_apply_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.projected;
  }

  async transactProjectedHostCommandDeferredHash(
    runtimeId: string,
    expectedInstanceIdHex: string,
    expectedRevision: number | bigint,
    undoable: boolean,
    command: Uint8Array,
  ): Promise<ProjectedDeferredCommitResult> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "transact_projected_host_command_deferred_hash",
      runtimeId,
      expectedInstanceIdHex,
      expectedRevision: BigInt(expectedRevision),
      undoable,
      command: new Uint8Array(command),
    });
    if (response.kind !== "projected_deferred_commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.projected;
  }

  async applyChangesProjectedDeferredHash(
    runtimeId: string,
    changesOrCbor: readonly Uint8Array[] | Uint8Array,
  ): Promise<ProjectedDeferredApplyResult> {
    const changesCbor =
      changesOrCbor instanceof Uint8Array
        ? new Uint8Array(changesOrCbor)
        : encodeChangeBatchCbor(changesOrCbor);
    const response = await this.request({
      id: this.allocateId(),
      kind: "apply_changes_projected_deferred_hash",
      runtimeId,
      changesCbor,
    });
    if (response.kind !== "projected_deferred_apply_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.projected;
  }

  async snapshot(runtimeId: string): Promise<SnapshotArtifact> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "snapshot",
      runtimeId,
    });
    if (response.kind !== "snapshot_artifact") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.artifact;
  }

  async visibleText(runtimeId: string, textIdHex: string): Promise<string> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "visible_text",
      runtimeId,
      textIdHex,
    });
    if (response.kind !== "visible_text") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.text;
  }

  async stateHashHex(runtimeId: string): Promise<string> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "state_hash_hex",
      runtimeId,
    });
    if (response.kind !== "state_hash_hex") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.stateHashHex;
  }

  async anchorAt(
    runtimeId: string,
    textIdHex: string,
    scalarIndex: number,
    association: AnchorAssociation,
  ): Promise<Uint8Array> {
    const validScalarIndex = assertValidScalarIndex(scalarIndex, "scalarIndex");
    const response = await this.request({
      id: this.allocateId(),
      kind: "anchor_at",
      runtimeId,
      textIdHex,
      scalarIndex: validScalarIndex,
      association,
    });
    if (response.kind !== "anchor_bytes") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.anchorBytes;
  }

  async resolveAnchor(
    runtimeId: string,
    anchorBytes: Uint8Array,
  ): Promise<number> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "resolve_anchor",
      runtimeId,
      anchorBytes: new Uint8Array(anchorBytes),
    });
    if (response.kind !== "scalar_index") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.scalarIndex;
  }

  async resolveCommentRange(
    runtimeId: string,
    commentIdHex: string,
  ): Promise<ScalarRange> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "resolve_comment_range",
      runtimeId,
      commentIdHex,
    });
    if (response.kind !== "scalar_range") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.range;
  }

  async textBlockOrder(runtimeId: string): Promise<readonly string[]> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "text_block_order",
      runtimeId,
    });
    if (response.kind !== "text_block_order") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.blockIds;
  }

  async tableProjection(
    runtimeId: string,
    viewIdHex: string,
  ): Promise<TableProjectionSnapshot> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "table_projection",
      runtimeId,
      viewIdHex,
    });
    if (response.kind !== "table_projection") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.projection;
  }

  async chartProjection(
    runtimeId: string,
    viewIdHex: string,
  ): Promise<ChartProjectionSnapshot> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "chart_projection",
      runtimeId,
      viewIdHex,
    });
    if (response.kind !== "chart_projection") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.projection;
  }

  async freeRuntime(
    runtimeId: string,
    options?: { readonly evictHandle?: boolean },
  ): Promise<boolean> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "free_runtime",
      runtimeId,
      evictHandle: options?.evictHandle,
    });
    if (response.kind !== "disposed_state") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.isDisposed;
  }

  async runConformanceSuite(
    bundle: ConformanceVectorBundle,
  ): Promise<readonly ConnectorVectorDigest[]> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "run_conformance_suite",
      bundle,
    });
    if (response.kind !== "conformance_digests") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.digests;
  }

  async close(): Promise<void> {
    if (this.terminated) {
      return;
    }
    try {
      await this.request({
        id: this.allocateId(),
        kind: "shutdown",
      });
    } finally {
      this.terminated = true;
      await this.worker.terminate();
    }
  }

  /**
   * Immediately terminates the underlying Node `Worker` thread and rejects any
   * in-flight requests fail-closed with `ArcaError("WorkerTerminated", ...)`.
   */
  async terminate(): Promise<number> {
    this.terminated = true;
    this.rejectAllPending(
      createArcaError(
        "WorkerTerminated",
        "Worker terminated before completing pending request",
      ),
    );
    return this.worker.terminate();
  }

  private rejectAllPending(error: unknown): void {
    if (this.pending.size === 0) {
      return;
    }
    const entries = [...this.pending.values()];
    this.pending.clear();
    for (const entry of entries) {
      entry.reject(error);
    }
  }

  private allocateId(): number {
    const id = this.nextRequestId;
    this.nextRequestId += 1;
    return id;
  }

  private request(
    message: WorkerRequest,
    transferList?: ArrayBuffer[],
  ): Promise<WorkerSuccessResponse> {
    if (this.terminated) {
      return Promise.reject(
        createArcaError(
          "WorkerTerminated",
          "Worker client has already been terminated",
        ),
      );
    }
    return new Promise<WorkerSuccessResponse>((resolve, reject) => {
      this.pending.set(message.id, { resolve, reject });
      if (transferList && transferList.length > 0) {
        const deduped = Array.from(new Set<ArrayBuffer>(transferList));
        this.worker.postMessage(message, deduped);
      } else {
        this.worker.postMessage(message);
      }
    });
  }
}
