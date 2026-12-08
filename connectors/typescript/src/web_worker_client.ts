import {
  runConnectorConformanceSuite,
  type ConformanceVectorBundle,
  type ConnectorVectorDigest,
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
  ArcaWebRuntimeHost,
  assertValidScalarIndex,
  createArcaError,
  encodeChangeBatchCbor,
  normalizeArcaError,
  validateRuntimeCommandSpec,
  type AbiCapabilitiesRecord,
  type AbiVersionRecord,
  type AnchorAssociation,
  type ApplyResult,
  type ArcaRuntime,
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
  type WasmWebModuleBindings,
} from "./runtime_core";

export type WorkerRequest =
  | {
      readonly id: number;
      readonly kind: "init_sync";
      readonly wasmBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "init_async";
      readonly wasmBytes: Uint8Array;
      readonly useStreamingResponse?: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "abi_version";
    }
  | {
      readonly id: number;
      readonly kind: "check_abi_version";
      readonly expectedMajor: number;
      readonly minimumMinor: number;
    }
  | {
      readonly id: number;
      readonly kind: "abi_capabilities";
    }
  | {
      readonly id: number;
      readonly kind: "validate_patch_batch";
      readonly currentInstanceIdHex: string;
      readonly currentRevision: bigint;
      readonly patchBatchCbor: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "decode_successor_id_map";
      readonly cborBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "create";
      readonly runtimeId: string;
      readonly ids: RuntimeIds;
    }
  | {
      readonly id: number;
      readonly kind: "from_snapshot";
      readonly runtimeId: string;
      readonly snapshotBlobBytes: Uint8Array;
      readonly actorIdHex: string;
    }
  | {
      readonly id: number;
      readonly kind: "document_id";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "scope_id";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "actor_id";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "insert_text";
      readonly runtimeId: string;
      readonly textIdHex: string;
      readonly scalarIndex: number;
      readonly text: string;
    }
  | {
      readonly id: number;
      readonly kind: "set_mark";
      readonly runtimeId: string;
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly key: string;
      readonly value: MarkValueInput;
      readonly boundaryMode: MarkBoundaryMode;
    }
  | {
      readonly id: number;
      readonly kind: "execute_single";
      readonly runtimeId: string;
      readonly command: RuntimeCommandSpec;
    }
  | {
      readonly id: number;
      readonly kind: "begin_transaction";
      readonly runtimeId: string;
      readonly undoable: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "execute_command";
      readonly runtimeId: string;
      readonly txHandle: bigint;
      readonly command: RuntimeCommandSpec;
    }
  | {
      readonly id: number;
      readonly kind: "transact_host_command";
      readonly runtimeId: string;
      readonly undoable: boolean;
      readonly command: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "transact_host_command_deferred_hash";
      readonly runtimeId: string;
      readonly undoable: boolean;
      readonly command: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "transact_host_command_chunked";
      readonly runtimeId: string;
      readonly undoable: boolean;
      readonly command: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "transact_host_command_chunked_deferred_hash";
      readonly runtimeId: string;
      readonly undoable: boolean;
      readonly command: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "tombstone_subtree";
      readonly runtimeId: string;
      readonly componentIdHex: string;
      readonly undoable: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "tombstone_subtree_deferred_hash";
      readonly runtimeId: string;
      readonly componentIdHex: string;
      readonly undoable: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "tombstone_subtree_chunked";
      readonly runtimeId: string;
      readonly componentIdHex: string;
      readonly undoable: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "tombstone_subtree_chunked_deferred_hash";
      readonly runtimeId: string;
      readonly componentIdHex: string;
      readonly undoable: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "budget_usage";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "budget_report";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "checked_budget_report";
      readonly runtimeId: string;
      readonly exact?: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "exact_budget_report";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "budget_report_cbor";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "undo_depth";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "redo_depth";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "undo_mark";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "undo_to_mark";
      readonly runtimeId: string;
      readonly markId: bigint;
    }
  | {
      readonly id: number;
      readonly kind: "undo_to_mark_deferred_hash";
      readonly runtimeId: string;
      readonly markId: bigint;
    }
  | {
      readonly id: number;
      readonly kind: "commit_transaction_chunked";
      readonly runtimeId: string;
      readonly txHandle: bigint;
    }
  | {
      readonly id: number;
      readonly kind: "commit_transaction_chunked_deferred_hash";
      readonly runtimeId: string;
      readonly txHandle: bigint;
    }
  | {
      readonly id: number;
      readonly kind: "last_error_message";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "execute_host_command";
      readonly runtimeId: string;
      readonly txHandle: bigint;
      readonly command: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "set_authoring_privileges";
      readonly runtimeId: string;
      readonly structural: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "has_structural_privilege";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "set_principal_id";
      readonly runtimeId: string;
      readonly principalId: string | null;
    }
  | {
      readonly id: number;
      readonly kind: "principal_id";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "state_profiles";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "registry_keys";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "read";
      readonly runtimeId: string;
      readonly query: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "commit_transaction";
      readonly runtimeId: string;
      readonly txHandle: bigint;
    }
  | {
      readonly id: number;
      readonly kind: "commit_transaction_deferred_hash";
      readonly runtimeId: string;
      readonly txHandle: bigint;
    }
  | {
      readonly id: number;
      readonly kind: "abort_transaction";
      readonly runtimeId: string;
      readonly txHandle: bigint;
    }
  | {
      readonly id: number;
      readonly kind: "transact";
      readonly runtimeId: string;
      readonly undoable: boolean;
      readonly commands: readonly RuntimeCommandSpec[];
    }
  | {
      readonly id: number;
      readonly kind: "transact_deferred_hash";
      readonly runtimeId: string;
      readonly undoable: boolean;
      readonly commands: readonly RuntimeCommandSpec[];
    }
  | {
      readonly id: number;
      readonly kind: "undo_change";
      readonly runtimeId: string;
      readonly targetChangeIdHex: string;
    }
  | {
      readonly id: number;
      readonly kind: "undo_change_deferred_hash";
      readonly runtimeId: string;
      readonly targetChangeIdHex: string;
    }
  | {
      readonly id: number;
      readonly kind: "undo_session_deferred_hash";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "redo_session_deferred_hash";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "apply_change";
      readonly runtimeId: string;
      readonly changeBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "apply_change_deferred_hash";
      readonly runtimeId: string;
      readonly changeBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "apply_changes";
      readonly runtimeId: string;
      readonly changesCbor: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "apply_changes_deferred_hash";
      readonly runtimeId: string;
      readonly changesCbor: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "projection_cursor";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "projection_snapshot";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "transact_projected_host_command";
      readonly runtimeId: string;
      readonly expectedInstanceIdHex: string;
      readonly expectedRevision: bigint;
      readonly undoable: boolean;
      readonly command: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "transact_projected_host_command_deferred_hash";
      readonly runtimeId: string;
      readonly expectedInstanceIdHex: string;
      readonly expectedRevision: bigint;
      readonly undoable: boolean;
      readonly command: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "apply_changes_projected";
      readonly runtimeId: string;
      readonly changesCbor: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "apply_changes_projected_deferred_hash";
      readonly runtimeId: string;
      readonly changesCbor: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "snapshot";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "visible_text";
      readonly runtimeId: string;
      readonly textIdHex: string;
    }
  | {
      readonly id: number;
      readonly kind: "state_hash_hex";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "anchor_at";
      readonly runtimeId: string;
      readonly textIdHex: string;
      readonly scalarIndex: number;
      readonly association: AnchorAssociation;
    }
  | {
      readonly id: number;
      readonly kind: "resolve_anchor";
      readonly runtimeId: string;
      readonly anchorBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly kind: "resolve_comment_range";
      readonly runtimeId: string;
      readonly commentIdHex: string;
    }
  | {
      readonly id: number;
      readonly kind: "text_block_order";
      readonly runtimeId: string;
    }
  | {
      readonly id: number;
      readonly kind: "table_projection";
      readonly runtimeId: string;
      readonly viewIdHex: string;
    }
  | {
      readonly id: number;
      readonly kind: "chart_projection";
      readonly runtimeId: string;
      readonly viewIdHex: string;
    }
  | {
      readonly id: number;
      readonly kind: "free_runtime";
      readonly runtimeId: string;
      readonly evictHandle?: boolean;
    }
  | {
      readonly id: number;
      readonly kind: "run_conformance_suite";
      readonly bundle: ConformanceVectorBundle;
    }
  | {
      readonly id: number;
      readonly kind: "shutdown";
    };

export type WorkerSuccessResponse =
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "ack";
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "structural_privilege";
      readonly structural: boolean;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "principal_id";
      readonly principalId: string | null;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "abi_version";
      readonly version: AbiVersionRecord;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "abi_capabilities";
      readonly capabilities: AbiCapabilitiesRecord;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "patch_batch_validation";
      readonly validation: PatchBatchValidationResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "id_hex";
      readonly idHex: string;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "commit_result";
      readonly result: CommitResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "deferred_commit_result";
      readonly result: DeferredCommitResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "optional_deferred_commit_result";
      readonly result: DeferredCommitResult | undefined;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "apply_result";
      readonly result: ApplyResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "deferred_apply_result";
      readonly result: DeferredApplyResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "command_result";
      readonly result: CommandResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "projection_cursor";
      readonly cursor: ProjectionCursor;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "projection_snapshot";
      readonly snapshot: ProjectedSnapshotResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "projected_commit_result";
      readonly projected: ProjectedCommitResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "projected_deferred_commit_result";
      readonly projected: ProjectedDeferredCommitResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "projected_apply_result";
      readonly projected: ProjectedApplyResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "projected_deferred_apply_result";
      readonly projected: ProjectedDeferredApplyResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "tx_handle";
      readonly txHandle: bigint;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "snapshot_artifact";
      readonly artifact: SnapshotArtifact;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "visible_text";
      readonly text: string;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "state_hash_hex";
      readonly stateHashHex: string;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "state_profiles";
      readonly profiles: readonly string[];
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "registry_keys";
      readonly keysBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "read";
      readonly viewBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "anchor_bytes";
      readonly anchorBytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "scalar_index";
      readonly scalarIndex: number;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "scalar_range";
      readonly range: ScalarRange;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "text_block_order";
      readonly blockIds: readonly string[];
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "table_projection";
      readonly projection: TableProjectionSnapshot;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "chart_projection";
      readonly projection: ChartProjectionSnapshot;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "disposed_state";
      readonly isDisposed: boolean;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "conformance_digests";
      readonly digests: readonly ConnectorVectorDigest[];
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "budget_usage";
      readonly usage: BudgetUsageSnapshot;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "budget_report";
      readonly report: BudgetReportSnapshot;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "bytes";
      readonly bytes: Uint8Array;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "count";
      readonly count: number;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "mark_id";
      readonly markId: bigint;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "undo_to_mark_result";
      readonly result: UndoToMarkResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "deferred_undo_to_mark_result";
      readonly result: DeferredUndoToMarkResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "chunked_commit_result";
      readonly result: ChunkedCommitResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "deferred_chunked_commit_result";
      readonly result: DeferredChunkedCommitResult;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "optional_string";
      readonly value: string | null;
    }
  | {
      readonly id: number;
      readonly ok: true;
      readonly kind: "successor_id_map";
      readonly successorIdMap: ArcaSuccessorIdMap;
    };

export interface WorkerFailureResponse {
  readonly id: number;
  readonly ok: false;
  readonly error: unknown;
}

export type WorkerResponse = WorkerSuccessResponse | WorkerFailureResponse;

export interface WorkerLike {
  postMessage(message: unknown, transfer?: ArrayBuffer[]): void;
  addEventListener(
    type: "message" | "error" | "messageerror",
    listener: (event: {
      readonly data?: unknown;
      readonly error?: unknown;
      readonly message?: string;
    }) => void,
  ): void;
  removeEventListener(
    type: "message" | "error" | "messageerror",
    listener: (event: {
      readonly data?: unknown;
      readonly error?: unknown;
      readonly message?: string;
    }) => void,
  ): void;
  terminate?(): void;
  start?(): void;
}

export interface DedicatedWorkerScopeLike {
  postMessage(message: unknown, transfer?: ArrayBuffer[]): void;
  addEventListener(
    type: "message",
    listener: (event: { readonly data: unknown }) => void,
  ): void;
  removeEventListener?(
    type: "message",
    listener: (event: { readonly data: unknown }) => void,
  ): void;
  start?(): void;
}

function webWorker_dedupeBuffers(
  buffers: readonly ArrayBuffer[],
): ArrayBuffer[] {
  const unique = new Set<ArrayBuffer>();
  for (const buf of buffers) {
    unique.add(buf);
  }
  return [...unique];
}

function webWorker_executeSingleCommand(
  runtime: ArcaRuntime,
  command: RuntimeCommandSpec,
): CommitResult {
  switch (command.kind) {
    case "insertText":
      return runtime.insertText(
        command.textIdHex,
        command.scalarIndex,
        command.text,
      );
    case "deleteText":
      return runtime.deleteText(
        command.textIdHex,
        command.startScalar,
        command.endScalar,
      );
    case "setMark":
      return runtime.setMark(
        command.textIdHex,
        command.startScalar,
        command.endScalar,
        command.key,
        command.value,
        command.boundaryMode,
      );
    case "clearMark":
      return runtime.clearMark(
        command.textIdHex,
        command.startScalar,
        command.endScalar,
        command.key,
        command.boundaryMode,
      );
    case "createTextComment":
      return runtime.createTextComment(
        command.textIdHex,
        command.startScalar,
        command.endScalar,
        command.body,
        command.createdBy,
        command.quotedContext,
      );
    case "createRootText":
      return runtime.createRootText();
    case "insertInline":
      return runtime.insertInline(
        command.textIdHex,
        command.scalarIndex,
        command.inlineKind,
        command.value,
      );
    case "createParagraph":
      return runtime.createParagraph(command.blockIndex);
    case "createHeading":
      return runtime.createHeading(command.level, command.blockIndex);
    case "createDataset":
      return runtime.createDataset(command.fields);
    case "setDatasetCell":
      return runtime.setDatasetCell(
        command.datasetIdHex,
        command.rowId,
        command.fieldId,
        command.value,
      );
    case "createTableView":
      return runtime.createTableView(command.datasetIdHex);
    case "createChartView":
      return runtime.createChartView(
        command.datasetIdHex,
        command.labelFieldId,
        command.valueFieldId,
      );
  }
}

export interface WorkerRequestDispatcher {
  enqueue(
    request: WorkerRequest,
    reply: (response: WorkerResponse, transferList?: ArrayBuffer[]) => void,
  ): void;
}

/**
 * Creates a FIFO-serialized request dispatcher shared between Node `worker_threads`
 * (`worker_entry.ts`) and browser `DedicatedWorkerGlobalScope` (`attachBrowserWorkerHost`).
 */
export function createWorkerRequestDispatcher(
  loadHost: () => Promise<ArcaWebRuntimeHost> | ArcaWebRuntimeHost,
): WorkerRequestDispatcher {
  const runtimes = new Map<string, ArcaRuntime>();
  let queue: Promise<void> = Promise.resolve();

  function requireRuntime(runtimeId: string): ArcaRuntime {
    const runtime = runtimes.get(runtimeId);
    if (!runtime) {
      throw createArcaError(
        "UnknownRuntimeHandle",
        `unknown worker runtime handle: ${runtimeId}`,
      );
    }
    return runtime;
  }

  async function handleRequest(
    request: WorkerRequest,
  ): Promise<{ response: WorkerResponse; transferList?: ArrayBuffer[] }> {
    const host = await loadHost();

    switch (request.kind) {
      case "init_sync": {
        host.initSync(request.wasmBytes);
        return {
          response: { id: request.id, ok: true, kind: "ack" },
        };
      }
      case "init_async": {
        if (request.useStreamingResponse) {
          const wasmCopy = new Uint8Array(request.wasmBytes);
          const response = new Response(wasmCopy, {
            status: 200,
            headers: { "Content-Type": "application/wasm" },
          });
          await host.init(response);
        } else {
          await host.init(request.wasmBytes);
        }
        return {
          response: { id: request.id, ok: true, kind: "ack" },
        };
      }
      case "abi_version": {
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "abi_version",
            version: host.abiVersion(),
          },
        };
      }
      case "check_abi_version": {
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "abi_version",
            version: host.checkAbiVersion(
              request.expectedMajor,
              request.minimumMinor,
            ),
          },
        };
      }
      case "abi_capabilities": {
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "abi_capabilities",
            capabilities: host.abiCapabilities(),
          },
        };
      }
      case "validate_patch_batch": {
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "patch_batch_validation",
            validation: host.validatePatchBatch(
              request.currentInstanceIdHex,
              request.currentRevision,
              request.patchBatchCbor,
            ),
          },
        };
      }
      case "decode_successor_id_map": {
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "successor_id_map",
            successorIdMap: host.decodeSuccessorIdMap(request.cborBytes),
          },
        };
      }
      case "create": {
        const existing = runtimes.get(request.runtimeId);
        if (existing) {
          existing.free();
        }
        const runtime = host.create(request.ids);
        runtimes.set(request.runtimeId, runtime);
        return {
          response: { id: request.id, ok: true, kind: "ack" },
        };
      }
      case "from_snapshot": {
        const existing = runtimes.get(request.runtimeId);
        if (existing) {
          existing.free();
        }
        const runtime = host.fromSnapshot(
          request.snapshotBlobBytes,
          request.actorIdHex,
        );
        runtimes.set(request.runtimeId, runtime);
        return {
          response: { id: request.id, ok: true, kind: "ack" },
        };
      }
      case "document_id": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "id_hex",
            idHex: runtime.documentId(),
          },
        };
      }
      case "scope_id": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "id_hex",
            idHex: runtime.scopeId(),
          },
        };
      }
      case "actor_id": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "id_hex",
            idHex: runtime.actorId(),
          },
        };
      }
      case "insert_text": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.insertText(
          request.textIdHex,
          request.scalarIndex,
          request.text,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "set_mark": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.setMark(
          request.textIdHex,
          request.startScalar,
          request.endScalar,
          request.key,
          request.value,
          request.boundaryMode,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "execute_single": {
        const runtime = requireRuntime(request.runtimeId);
        const result = webWorker_executeSingleCommand(runtime, request.command);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "begin_transaction": {
        const runtime = requireRuntime(request.runtimeId);
        const txHandle = runtime.beginTransaction(request.undoable);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "tx_handle",
            txHandle,
          },
        };
      }
      case "execute_command": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.executeCommand(
          request.txHandle,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "command_result",
            result,
          },
          transferList: [result.patchesBytes.buffer as ArrayBuffer],
        };
      }
      case "commit_transaction": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.commitTransaction(request.txHandle);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "commit_transaction_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.commitTransactionDeferredHash(request.txHandle);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "commit_transaction_chunked": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.commitTransactionChunked(request.txHandle);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "chunked_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "commit_transaction_chunked_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.commitTransactionChunkedDeferredHash(
          request.txHandle,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_chunked_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "abort_transaction": {
        const runtime = requireRuntime(request.runtimeId);
        runtime.abortTransaction(request.txHandle);
        return {
          response: { id: request.id, ok: true, kind: "ack" },
        };
      }
      case "transact": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.transact(request.undoable, request.commands);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "transact_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.transactDeferredHash(
          request.undoable,
          request.commands,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "transact_host_command": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.transactHostCommand(
          request.undoable,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "transact_host_command_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.transactHostCommandDeferredHash(
          request.undoable,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "transact_host_command_chunked": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.transactHostCommandChunked(
          request.undoable,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "chunked_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "transact_host_command_chunked_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.transactHostCommandChunkedDeferredHash(
          request.undoable,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_chunked_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "tombstone_subtree": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.tombstoneSubtree(
          request.componentIdHex,
          request.undoable,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "tombstone_subtree_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.tombstoneSubtreeDeferredHash(
          request.componentIdHex,
          request.undoable,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "tombstone_subtree_chunked": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.tombstoneSubtreeChunked(
          request.componentIdHex,
          request.undoable,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "chunked_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "tombstone_subtree_chunked_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.tombstoneSubtreeChunkedDeferredHash(
          request.componentIdHex,
          request.undoable,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_chunked_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "budget_usage": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "budget_usage",
            usage: runtime.budgetUsage(),
          },
        };
      }
      case "budget_report": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "budget_report",
            report: runtime.budgetReport(),
          },
        };
      }
      case "checked_budget_report": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "budget_report",
            report: runtime.checkedBudgetReport(
              request.exact !== undefined ? { exact: request.exact } : undefined,
            ),
          },
        };
      }
      case "exact_budget_report": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "budget_report",
            report: runtime.exactBudgetReport(),
          },
        };
      }
      case "budget_report_cbor": {
        const runtime = requireRuntime(request.runtimeId);
        const bytes = runtime.budgetReportCbor();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "bytes",
            bytes,
          },
          transferList: [bytes.buffer as ArrayBuffer],
        };
      }
      case "undo_depth": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "count",
            count: runtime.undoDepth(),
          },
        };
      }
      case "redo_depth": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "count",
            count: runtime.redoDepth(),
          },
        };
      }
      case "undo_mark": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "mark_id",
            markId: runtime.undoMark(),
          },
        };
      }
      case "undo_to_mark": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.undoToMark(request.markId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "undo_to_mark_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "undo_to_mark_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.undoToMarkDeferredHash(request.markId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_undo_to_mark_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            ...result.outboundChanges.map((c) => c.buffer as ArrayBuffer),
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "last_error_message": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "optional_string",
            value: runtime.lastErrorMessage(),
          },
        };
      }
      case "execute_host_command": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.executeHostCommand(
          request.txHandle,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "command_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "set_authoring_privileges": {
        const runtime = requireRuntime(request.runtimeId);
        runtime.setAuthoringPrivileges(request.structural);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "ack",
          },
        };
      }
      case "has_structural_privilege": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "structural_privilege",
            structural: runtime.hasStructuralPrivilege(),
          },
        };
      }
      case "set_principal_id": {
        const runtime = requireRuntime(request.runtimeId);
        runtime.setPrincipalId(request.principalId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "ack",
          },
        };
      }
      case "principal_id": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "principal_id",
            principalId: runtime.principalId(),
          },
        };
      }
      case "state_profiles": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "state_profiles",
            profiles: runtime.stateProfiles(),
          },
        };
      }
      case "registry_keys": {
        const runtime = requireRuntime(request.runtimeId);
        const keysBytes = runtime.registryKeysBytes();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "registry_keys",
            keysBytes,
          },
          transferList: [keysBytes.buffer as ArrayBuffer],
        };
      }
      case "read": {
        const runtime = requireRuntime(request.runtimeId);
        const viewBytes = runtime.readBytes(request.query);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "read",
            viewBytes,
          },
          transferList: [viewBytes.buffer as ArrayBuffer],
        };
      }
      case "undo_change": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.undoChange(request.targetChangeIdHex);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "undo_change_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.undoChangeDeferredHash(request.targetChangeIdHex);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_commit_result",
            result,
          },
          transferList: webWorker_dedupeBuffers([
            result.outboundChange.buffer as ArrayBuffer,
            result.patchesBytes.buffer as ArrayBuffer,
            result.createdBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "undo_session_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.undoSessionDeferredHash();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "optional_deferred_commit_result",
            result,
          },
          transferList: result
            ? webWorker_dedupeBuffers([
                result.outboundChange.buffer as ArrayBuffer,
                result.patchesBytes.buffer as ArrayBuffer,
                result.createdBytes.buffer as ArrayBuffer,
              ])
            : undefined,
        };
      }
      case "redo_session_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.redoSessionDeferredHash();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "optional_deferred_commit_result",
            result,
          },
          transferList: result
            ? webWorker_dedupeBuffers([
                result.outboundChange.buffer as ArrayBuffer,
                result.patchesBytes.buffer as ArrayBuffer,
                result.createdBytes.buffer as ArrayBuffer,
              ])
            : undefined,
        };
      }
      case "apply_change": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.applyChange(request.changeBytes);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "apply_result",
            result,
          },
          transferList: [result.patchesBytes.buffer as ArrayBuffer],
        };
      }
      case "apply_change_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.applyChangeDeferredHash(request.changeBytes);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_apply_result",
            result,
          },
          transferList: [result.patchesBytes.buffer as ArrayBuffer],
        };
      }
      case "apply_changes": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.applyChanges(request.changesCbor);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "apply_result",
            result,
          },
          transferList: [result.patchesBytes.buffer as ArrayBuffer],
        };
      }
      case "apply_changes_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const result = runtime.applyChangesDeferredHash(request.changesCbor);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "deferred_apply_result",
            result,
          },
          transferList: [result.patchesBytes.buffer as ArrayBuffer],
        };
      }
      case "projection_cursor": {
        const runtime = requireRuntime(request.runtimeId);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "projection_cursor",
            cursor: runtime.projectionCursor(),
          },
        };
      }
      case "projection_snapshot": {
        const runtime = requireRuntime(request.runtimeId);
        const projected = runtime.projectionSnapshot();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "projection_snapshot",
            snapshot: projected,
          },
          transferList: webWorker_dedupeBuffers([
            projected.artifact.snapshotBlobBytes.buffer as ArrayBuffer,
            projected.artifact.canonicalStateBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "transact_projected_host_command": {
        const runtime = requireRuntime(request.runtimeId);
        const projected = runtime.transactProjectedHostCommand(
          request.expectedInstanceIdHex,
          request.expectedRevision,
          request.undoable,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "projected_commit_result",
            projected,
          },
          transferList: webWorker_dedupeBuffers([
            projected.commit.outboundChange.buffer as ArrayBuffer,
            projected.commit.patchesBytes.buffer as ArrayBuffer,
            projected.commit.createdBytes.buffer as ArrayBuffer,
            projected.patchBatchBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "transact_projected_host_command_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const projected = runtime.transactProjectedHostCommandDeferredHash(
          request.expectedInstanceIdHex,
          request.expectedRevision,
          request.undoable,
          request.command,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "projected_deferred_commit_result",
            projected,
          },
          transferList: webWorker_dedupeBuffers([
            projected.commit.outboundChange.buffer as ArrayBuffer,
            projected.commit.patchesBytes.buffer as ArrayBuffer,
            projected.commit.createdBytes.buffer as ArrayBuffer,
            projected.patchBatchBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "apply_changes_projected": {
        const runtime = requireRuntime(request.runtimeId);
        const projected = runtime.applyChangesProjected(request.changesCbor);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "projected_apply_result",
            projected,
          },
          transferList: webWorker_dedupeBuffers([
            projected.apply.patchesBytes.buffer as ArrayBuffer,
            projected.patchBatchBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "apply_changes_projected_deferred_hash": {
        const runtime = requireRuntime(request.runtimeId);
        const projected = runtime.applyChangesProjectedDeferredHash(
          request.changesCbor,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "projected_deferred_apply_result",
            projected,
          },
          transferList: webWorker_dedupeBuffers([
            projected.apply.patchesBytes.buffer as ArrayBuffer,
            projected.patchBatchBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "snapshot": {
        const runtime = requireRuntime(request.runtimeId);
        const artifact = runtime.snapshot();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "snapshot_artifact",
            artifact,
          },
          transferList: webWorker_dedupeBuffers([
            artifact.snapshotBlobBytes.buffer as ArrayBuffer,
            artifact.canonicalStateBytes.buffer as ArrayBuffer,
          ]),
        };
      }
      case "visible_text": {
        const runtime = requireRuntime(request.runtimeId);
        const text = runtime.visibleText(request.textIdHex);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "visible_text",
            text,
          },
        };
      }
      case "state_hash_hex": {
        const runtime = requireRuntime(request.runtimeId);
        const stateHashHex = runtime.stateHashHex();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "state_hash_hex",
            stateHashHex,
          },
        };
      }
      case "anchor_at": {
        const runtime = requireRuntime(request.runtimeId);
        const anchorBytes = runtime.anchorAt(
          request.textIdHex,
          request.scalarIndex,
          request.association,
        );
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "anchor_bytes",
            anchorBytes,
          },
          transferList: [anchorBytes.buffer as ArrayBuffer],
        };
      }
      case "resolve_anchor": {
        const runtime = requireRuntime(request.runtimeId);
        const scalarIndex = runtime.resolveAnchor(request.anchorBytes);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "scalar_index",
            scalarIndex,
          },
        };
      }
      case "resolve_comment_range": {
        const runtime = requireRuntime(request.runtimeId);
        const range = runtime.resolveCommentRange(request.commentIdHex);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "scalar_range",
            range,
          },
        };
      }
      case "text_block_order": {
        const runtime = requireRuntime(request.runtimeId);
        const blockIds = runtime.textBlockOrder();
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "text_block_order",
            blockIds,
          },
        };
      }
      case "table_projection": {
        const runtime = requireRuntime(request.runtimeId);
        const projection = runtime.tableProjection(request.viewIdHex);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "table_projection",
            projection,
          },
          transferList: [projection.projectionBytes.buffer as ArrayBuffer],
        };
      }
      case "chart_projection": {
        const runtime = requireRuntime(request.runtimeId);
        const projection = runtime.chartProjection(request.viewIdHex);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "chart_projection",
            projection,
          },
          transferList: [projection.projectionBytes.buffer as ArrayBuffer],
        };
      }
      case "free_runtime": {
        const runtime = requireRuntime(request.runtimeId);
        runtime.free();
        if (request.evictHandle) {
          runtimes.delete(request.runtimeId);
        }
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "disposed_state",
            isDisposed: runtime.isDisposed(),
          },
        };
      }
      case "run_conformance_suite": {
        const digests = runConnectorConformanceSuite(request.bundle, host);
        return {
          response: {
            id: request.id,
            ok: true,
            kind: "conformance_digests",
            digests,
          },
        };
      }
      case "shutdown": {
        for (const runtime of runtimes.values()) {
          runtime.free();
        }
        runtimes.clear();
        return {
          response: { id: request.id, ok: true, kind: "ack" },
        };
      }
    }
  }

  return {
    enqueue(request, reply) {
      queue = queue.then(async () => {
        try {
          const { response, transferList } = await handleRequest(request);
          reply(response, transferList);
        } catch (rawError) {
          const error = normalizeArcaError(rawError);
          reply({
            id: request.id,
            ok: false,
            error,
          });
        }
      });
    },
  };
}

/**
 * Attaches the ArcaNine WebAssembly worker protocol dispatcher to a browser
 * `DedicatedWorkerGlobalScope` (or `MessagePort`) with zero Node.js dependencies.
 * Returns a detach callback.
 */
export function attachBrowserWorkerHost(
  scope: DedicatedWorkerScopeLike,
  bindingsOrLoader:
    | WasmWebModuleBindings
    | (() => Promise<WasmWebModuleBindings> | WasmWebModuleBindings),
): () => void {
  let hostPromise: Promise<ArcaWebRuntimeHost> | null = null;
  const loadHost = (): Promise<ArcaWebRuntimeHost> => {
    if (!hostPromise) {
      hostPromise = Promise.resolve(
        typeof bindingsOrLoader === "function"
          ? bindingsOrLoader()
          : bindingsOrLoader,
      ).then((bindings) => new ArcaWebRuntimeHost(bindings));
    }
    return hostPromise;
  };
  const dispatcher = createWorkerRequestDispatcher(loadHost);
  const onMessage = (event: { readonly data: unknown }) => {
    const request = event.data as WorkerRequest;
    dispatcher.enqueue(request, (response, transferList) => {
      if (transferList && transferList.length > 0) {
        scope.postMessage(response, transferList);
      } else {
        scope.postMessage(response);
      }
    });
  };
  scope.addEventListener("message", onMessage);
  scope.start?.();
  return () => {
    scope.removeEventListener?.("message", onMessage);
  };
}

interface WebWorkerPendingRequest {
  readonly resolve: (response: WorkerSuccessResponse) => void;
  readonly reject: (error: unknown) => void;
}

function webWorker_prepareTransferableBytes(
  view: Uint8Array,
  transferBuffer: boolean,
  seen: Set<ArrayBuffer> = new Set<ArrayBuffer>(),
): { readonly payload: Uint8Array; readonly transfer: ArrayBuffer[] | undefined } {
  if (!transferBuffer) {
    const copy = new Uint8Array(view.byteLength);
    copy.set(view);
    return { payload: copy, transfer: undefined };
  }
  const globalBuf = (
    globalThis as { readonly Buffer?: { isBuffer?: (val: unknown) => boolean } }
  ).Buffer;
  const isNodeBuffer =
    typeof globalBuf?.isBuffer === "function" && globalBuf.isBuffer(view);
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

/**
 * Browser-compatible Web Worker client over any standard `WorkerLike` (`Worker` or
 * `MessagePort`) with zero Node.js built-in imports.
 */
export class ArcaBrowserWorkerClient {
  private readonly pending = new Map<number, WebWorkerPendingRequest>();
  private nextRequestId = 1;
  private terminated = false;
  private readonly detachListeners: () => void;

  constructor(private readonly worker: WorkerLike) {
    const onMessage = (event: { readonly data?: unknown }) => {
      const response = event.data as WorkerResponse | undefined;
      if (!response || typeof response.id !== "number") {
        return;
      }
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
    };

    const onError = (event: {
      readonly error?: unknown;
      readonly message?: string;
    }) => {
      const err =
        event.error ??
        createArcaError(
          "WorkerTerminated",
          event.message ?? "Browser worker emitted an unhandled error event",
        );
      this.rejectAllPending(err);
    };

    const onMessageError = () => {
      this.rejectAllPending(
        createArcaError(
          "InvalidCbor",
          "Browser worker received an unserializable messageerror event",
        ),
      );
    };

    this.worker.addEventListener("message", onMessage);
    this.worker.addEventListener("error", onError);
    this.worker.addEventListener("messageerror", onMessageError);
    this.worker.start?.();

    this.detachListeners = () => {
      this.worker.removeEventListener("message", onMessage);
      this.worker.removeEventListener("error", onError);
      this.worker.removeEventListener("messageerror", onMessageError);
    };
  }

  async initSync(wasmBytes: Uint8Array, transferBuffer = false): Promise<void> {
    const { payload, transfer } = webWorker_prepareTransferableBytes(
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
    const { payload, transfer } = webWorker_prepareTransferableBytes(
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
    const { payload, transfer } = webWorker_prepareTransferableBytes(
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
      command: new Uint8Array(command),
    });
    if (response.kind !== "commit_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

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
      command: new Uint8Array(command),
    });
    if (response.kind !== "command_result") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.result;
  }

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

  async readBytes(runtimeId: string, query: Uint8Array): Promise<Uint8Array> {
    const response = await this.request({
      id: this.allocateId(),
      kind: "read",
      runtimeId,
      query: new Uint8Array(query),
    });
    if (response.kind !== "read") {
      throw new Error(`unexpected worker response kind: ${response.kind}`);
    }
    return response.viewBytes;
  }

  async rootChildren(runtimeId: string): Promise<readonly string[]> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeReadQuery({ kind: "children", target: { kind: "scopeRoot" } }),
    );
    return decodeComponentChildren(viewBytes);
  }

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

  async effectiveRegistry(
    runtimeId: string,
  ): Promise<readonly EffectiveRegistryEntryView[]> {
    const viewBytes = await this.readBytes(
      runtimeId,
      encodeReadQuery({ kind: "effectiveRegistry" }),
    );
    return decodeEffectiveRegistryView(viewBytes);
  }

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
    const { payload, transfer } = webWorker_prepareTransferableBytes(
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
    const { payload, transfer } = webWorker_prepareTransferableBytes(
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
        ? webWorker_prepareTransferableBytes(changesOrCbor, transferBuffer)
        : webWorker_prepareTransferableBytes(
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
        ? webWorker_prepareTransferableBytes(changesOrCbor, transferBuffer)
        : webWorker_prepareTransferableBytes(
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
      this.detachListeners();
      this.worker.terminate?.();
    }
  }

  /**
   * Immediately terminates the underlying browser `Worker` and rejects any in-flight
   * requests fail-closed with `ArcaError("WorkerTerminated", ...)`.
   */
  terminate(): void {
    this.terminated = true;
    this.detachListeners();
    this.rejectAllPending(
      createArcaError(
        "WorkerTerminated",
        "Browser worker terminated before completing pending request",
      ),
    );
    this.worker.terminate?.();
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
          "Browser worker client has already been terminated",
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
