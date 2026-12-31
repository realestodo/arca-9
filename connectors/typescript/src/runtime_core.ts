import { Cbor, decodeCborRoot, encodeCborValue, type CborValue } from "./cbor_codec";
import {
  MAX_SCALAR_INDEX,
  assertValidScalarIndex,
  createArcaError,
  isArcaError,
  normalizeArcaError,
  type AnchorAssociation,
  type ArcaError,
  type ArcaErrorDetails,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type DatasetFieldTypeName,
  type MarkBoundaryMode,
  type MarkValueSpec,
  type Patch,
  type PatchFieldPath,
  type PatchKind,
  type PatchPlacement,
  type RuntimeIds,
  type ScalarRange,
  type Utf16Range,
} from "./core_types";

export {
  MAX_SCALAR_INDEX,
  assertValidScalarIndex,
  createArcaError,
  isArcaError,
  normalizeArcaError,
  type AnchorAssociation,
  type ArcaError,
  type ArcaErrorDetails,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type DatasetFieldTypeName,
  type MarkBoundaryMode,
  type MarkValueSpec,
  type Patch,
  type PatchFieldPath,
  type PatchKind,
  type PatchPlacement,
  type RuntimeIds,
  type ScalarRange,
  type Utf16Range,
} from "./core_types";
import {
  PATCH_LIST_FORMAT_VERSION,
  PROJECTION_PATCH_BATCH_VERSION,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  type PatchBatchDisposition,
  type PatchBatchValidationResult,
  type ProjectionCursor,
  type ProjectionDiagnostic,
  type ProjectionPatchBatch,
} from "./patch_codec";
export {
  PATCH_LIST_FORMAT_VERSION,
  PROJECTION_PATCH_BATCH_VERSION,
  decodePatchListV1,
  decodeProjectionPatchBatch,
  encodePatchListV1,
  encodeProjectionPatchBatch,
  type PatchBatchDisposition,
  type PatchBatchValidationResult,
  type ProjectionCursor,
  type ProjectionDiagnostic,
  type ProjectionPatchBatch,
} from "./patch_codec";
import {
  appendCommentStep,
  attachToScopeRootStep,
  blockNeighbors,
  computeSubtreeViewHashHex,
  createChartViewStep,
  createDatasetStep,
  createHeadingStep,
  createParagraphStep,
  createTableViewStep,
  dateValue,
  decodeCreatedIdentities,
  decodeRegistryKeys,
  encodeHostConditionalTransaction,
  encodeHostStep,
  extractSnapshotMetadata,
  footnoteReferenceValue,
  inlineEquationValue,
  insertInlineStep,
  mentionValue,
  resolveDefinition,
  setCommentStatusStep,
  setDatasetCellStep,
  setScopePolicyStep,
  type CommentStatus,
  type CreatedIdentity,
  type HostPrecondition,
  type HostStepCommand,
  type InlineKind,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type RegistryKey,
  type ScopePolicyV1Input,
} from "./host_command";
import {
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
  type BudgetReportView,
  type CommentView,
  type ComponentView,
  type DocumentReadOptions,
  type DocumentView,
  type EffectiveRegistryEntryView,
  type PlacementDiagnosticView,
  type ReadQuerySingle,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type ScopePolicyState,
  type SubtreeReadOptions,
  type SubtreeView,
  type TextView,
} from "./read_surface";
import {
  decodeDocumentSeal,
  decodePredecessorLink,
  decodeSuccessorIdMap,
  decodeSuccessorReapplyPlan,
  encodeSuccessorReapplyPlan,
  type ArcaDocumentSeal,
  type ArcaPredecessorLink,
  type ArcaSuccessorIdMap,
  type ArcaSuccessorReapplyPlan,
} from "./reapply_plan";

export interface SeededSuccessorRuntimeResult {
  readonly predecessor: ArcaPredecessorLink;
  readonly seedActorIdHex: string;
  readonly seedChanges: readonly Uint8Array[];
  readonly successorIdMapCbor: Uint8Array;
  readonly successorIdMap: ArcaSuccessorIdMap;
  readonly runtime: ArcaRuntime;
}

export interface BudgetUsageSnapshot {
  readonly liveComponents: number;
  readonly tombstonedComponents: number;
  readonly definitions: number;
  readonly valuesUpper: bigint;
  readonly bytesUpper: bigint;
}

export interface BudgetMetricSnapshot {
  readonly kind: string;
  readonly used: bigint;
  readonly limit: bigint;
  readonly exact: boolean;
  readonly basisPoints: number;
  readonly warning: string | null;
  readonly tier: number;
}

export interface BudgetReportSnapshot {
  readonly metrics: readonly BudgetMetricSnapshot[];
  readonly warnings: readonly BudgetMetricSnapshot[];
  readonly hasWarnings: boolean;
  readonly hasCritical: boolean;
  /** True iff every reported metric reflects an exact full walk (`exactBudgetReport()` / `checkedBudgetReport({ exact: true })`). */
  readonly exact: boolean;
}

export interface UndoToMarkResult {
  readonly markId: bigint;
  readonly undoDepth: number;
  readonly redoDepth: number;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly changeIdsHex: readonly string[];
  readonly outboundChanges: readonly Uint8Array[];
  readonly stateHashHex: string;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
}

export interface DeferredUndoToMarkResult {
  readonly markId: bigint;
  readonly undoDepth: number;
  readonly redoDepth: number;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly changeIdsHex: readonly string[];
  readonly outboundChanges: readonly Uint8Array[];
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
}

export interface ChunkedCommitResult {
  readonly groupIdHex: string;
  readonly changeIdsHex: readonly string[];
  readonly outboundChanges: readonly Uint8Array[];
  readonly stateHashHex: string;
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  readonly createdBytes: Uint8Array;
  readonly created: readonly CreatedIdentity[];
}

export interface DeferredChunkedCommitResult {
  readonly groupIdHex: string;
  readonly changeIdsHex: readonly string[];
  readonly outboundChanges: readonly Uint8Array[];
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  readonly createdBytes: Uint8Array;
  readonly created: readonly CreatedIdentity[];
}

export interface CommitResult {
  readonly changeIdHex: string;
  readonly stateHashHex: string;
  readonly outboundChange: Uint8Array;
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  /** The canonical `created-identities` list of the change (wire-protocol.cddl). */
  readonly createdBytes: Uint8Array;
  /** The identities that the change created, in creation order. */
  readonly created: readonly CreatedIdentity[];
}

export interface ApplyResult {
  readonly acceptedChanges: number;
  readonly pendingChanges: number;
  readonly stateHashHex: string;
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
}

export interface DeferredCommitResult {
  readonly changeIdHex: string;
  readonly outboundChange: Uint8Array;
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  /** The canonical `created-identities` list of the change (wire-protocol.cddl). */
  readonly createdBytes: Uint8Array;
  /** The identities that the change created, in creation order. */
  readonly created: readonly CreatedIdentity[];
}

export interface DeferredApplyResult {
  readonly acceptedChanges: number;
  readonly pendingChanges: number;
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
}

export interface CommandResult {
  readonly patchFormatVersion: number;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  /** The canonical `created-identities` list of the step (wire-protocol.cddl). */
  readonly createdBytes: Uint8Array;
  /** The identities that the step created, in creation order. */
  readonly created: readonly CreatedIdentity[];
}

export interface SnapshotArtifact {
  readonly snapshotFormatVersion: number;
  readonly canonicalStateEpoch: number;
  readonly snapshotBlobBytes: Uint8Array;
  readonly snapshotBlobHashHex: string;
  readonly canonicalStateBytes: Uint8Array;
  readonly kernelStateHashHex: string;
}

export interface AbiVersionRecord {
  readonly major: number;
  readonly minor: number;
}

export interface AbiCapabilitiesRecord {
  readonly major: number;
  readonly minor: number;
  readonly defaultChangeBodyVersion: number;
  readonly defaultCanonicalStateEpoch: number;
  readonly defaultSnapshotFormatVersion: number;
  readonly defaultProtocolVersion: number;
  readonly patchFormatVersion: number;
  readonly textAnchorVersion: number;
  readonly supportedChangeBodyMask: number;
  readonly supportedStateEpochMask: number;
  readonly supportedSnapshotVersionMask: number;
  readonly supportedProtocolVersionMask: number;
  readonly capabilityFlags: number;
}

export interface ProjectedSnapshotResult {
  readonly cursor: ProjectionCursor;
  readonly artifact: SnapshotArtifact;
}

export interface ProjectedCommitResult {
  readonly commit: CommitResult;
  readonly patchBatchBytes: Uint8Array;
  readonly patchBatch: ProjectionPatchBatch;
}

export interface ProjectedApplyResult {
  readonly apply: ApplyResult;
  readonly patchBatchBytes: Uint8Array;
  readonly patchBatch: ProjectionPatchBatch;
}

export interface ProjectedDeferredCommitResult {
  readonly commit: DeferredCommitResult;
  readonly patchBatchBytes: Uint8Array;
  readonly patchBatch: ProjectionPatchBatch;
}

export interface ProjectedDeferredApplyResult {
  readonly apply: DeferredApplyResult;
  readonly patchBatchBytes: Uint8Array;
  readonly patchBatch: ProjectionPatchBatch;
}

export type MarkValueInput =
  | MarkValueSpec
  | CborValue
  | Uint8Array
  | boolean
  | number
  | bigint
  | string
  | null;

/**
 * Encodes a sequence of canonical `Change` byte strings as canonical CBOR `[* bstr]`
 * for `ArcaRuntime.applyChanges` and `ArcaRuntime.applyChangesProjected`.
 */
export function encodeChangeBatchCbor(changes: readonly Uint8Array[]): Uint8Array {
  return encodeCborValue(Cbor.array(changes.map((c) => Cbor.bytes(c))));
}

/**
 * A text-level command. It builds a WASM `Command` object, so it can be one member of a batch that
 * `transact` sends in one call, and it can run as one step of an open transaction.
 */
export type TextCommandSpec =
  | {
      readonly kind: "insertText";
      readonly textIdHex: string;
      readonly scalarIndex: number;
      readonly text: string;
    }
  | {
      readonly kind: "deleteText";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
    }
  | {
      readonly kind: "setMark";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly key: string;
      readonly value: MarkValueInput;
      readonly boundaryMode: MarkBoundaryMode;
    }
  | {
      readonly kind: "clearMark";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly key: string;
      readonly boundaryMode: MarkBoundaryMode;
    }
  | {
      readonly kind: "createTextComment";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly body: string;
      readonly createdBy: string;
      readonly quotedContext?: string | null;
    };

/**
 * A component command: sugar that the runtime expands into generic host commands (RM4.5 R5). Each
 * one builds `CreateComponent`, `SetField`, and `AttachComponent` host commands from the registry
 * keys of the runtime and, for a block, from its text-block order; the identities of what it
 * creates are derived by the runtime and read from the result (ADR-0022 decision 2.1), so a spec
 * carries none. `createRootText` is the one step that creates a root text (ADR-0022 decision 2.3,
 * RT1): a text exists only after it, and its identity is the root text that the result reports. A
 * component command is stepped inside one transaction (rule I4).
 */
export type ComponentCommandSpec =
  | { readonly kind: "createRootText" }
  | {
      /** Operation 35 (ADR-0024 decision 1): one inline atom at a visible gap, host command 16. */
      readonly kind: "insertInline";
      readonly textIdHex: string;
      readonly scalarIndex: number;
      readonly inlineKind: InlineKind;
      readonly value: CborValue;
    }
  | { readonly kind: "createParagraph"; readonly blockIndex: number }
  | {
      readonly kind: "createHeading";
      readonly level: number;
      readonly blockIndex: number;
    }
  | { readonly kind: "createDataset"; readonly fields: readonly DatasetFieldSpec[] }
  | {
      readonly kind: "setDatasetCell";
      readonly datasetIdHex: string;
      readonly rowId: string;
      readonly fieldId: string;
      readonly value: DatasetCellValueSpec | string | number | bigint;
    }
  | { readonly kind: "createTableView"; readonly datasetIdHex: string }
  | {
      readonly kind: "createChartView";
      readonly datasetIdHex: string;
      readonly labelFieldId: string;
      readonly valueFieldId: string;
    };

export type RuntimeCommandSpec = TextCommandSpec | ComponentCommandSpec;

/**
 * Validates all Unicode scalar index fields on a `RuntimeCommandSpec` before crossing
 * into wasm32 `usize` or worker IPC.
 */
export function validateRuntimeCommandSpec(spec: RuntimeCommandSpec): void {
  switch (spec.kind) {
    case "insertText":
      assertValidScalarIndex(spec.scalarIndex, "scalarIndex");
      return;
    case "deleteText":
    case "setMark":
    case "clearMark":
    case "createTextComment":
      assertValidScalarIndex(spec.startScalar, "startScalar");
      assertValidScalarIndex(spec.endScalar, "endScalar");
      return;
    case "insertInline":
      assertValidScalarIndex(spec.scalarIndex, "scalarIndex");
      return;
    case "createRootText":
    case "createParagraph":
    case "createHeading":
    case "createDataset":
    case "setDatasetCell":
    case "createTableView":
    case "createChartView":
      return;
  }
}

export interface TableCellProjection {
  readonly fieldId: string;
  readonly kind: "Null" | "Text" | "Int";
  readonly value: string | number | null;
}

export interface TableRowProjection {
  readonly rowId: string;
  readonly cells: readonly TableCellProjection[];
}

export interface TableProjectionSnapshot {
  readonly componentIdHex: string;
  readonly datasetIdHex: string;
  readonly fields: readonly DatasetFieldSpec[];
  readonly rows: readonly TableRowProjection[];
  readonly projectionBytes: Uint8Array;
}

export interface ChartPointProjection {
  readonly rowId: string;
  readonly label: string;
  readonly value: number;
}

export interface ChartProjectionSnapshot {
  readonly componentIdHex: string;
  readonly datasetIdHex: string;
  readonly labelFieldId: string;
  readonly valueFieldId: string;
  readonly points: readonly ChartPointProjection[];
  readonly projectionBytes: Uint8Array;
}

export interface WasmUtf16RangeHandle {
  readonly start: number;
  readonly len: number;
  free(): void;
}

export interface WasmScalarRangeHandle {
  readonly startScalar: number;
  readonly endScalar: number;
  free(): void;
}

export interface WasmPatchPlacementHandle {
  readonly targetKind: string;
  readonly parentIdHex: string | undefined;
  readonly slot: string | undefined;
  readonly index: number;
  free(): void;
}

export interface WasmPatchHandle {
  readonly kind: string;
  readonly kindTag: number;
  readonly textIdHex: string | undefined;
  readonly range: WasmUtf16RangeHandle | undefined;
  readonly text: string | undefined;
  readonly commentIdHex: string | undefined;
  readonly componentIdHex: string | undefined;
  readonly placement: WasmPatchPlacementHandle | undefined;
  readonly oldPlacement: WasmPatchPlacementHandle | undefined;
  readonly newState: string | undefined;
  readonly definitionHashesHex: string[];
  readonly rawHex: string | undefined;
  readonly targetIdHex: string | undefined;
  fieldPathCount(): number;
  fieldPathField(index: number): string | undefined;
  fieldPathKey(index: number): string | undefined;
  free(): void;
}

export interface WasmCommitResultHandle {
  readonly changeIdHex: string;
  readonly stateHashHex: string;
  readonly patchFormatVersion: number;
  readonly patchCount: number;
  readonly createdCount?: number;
  outboundChange(): Uint8Array;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  /** The canonical `created-identities` list, which `decodeCreatedIdentities` reads. */
  createdBytes(): Uint8Array;
  createdKindAt?(index: number): number | undefined;
  createdIdHexAt?(index: number): string | undefined;
  free(): void;
}

export interface WasmApplyResultHandle {
  readonly acceptedChanges: number;
  readonly pendingChanges: number;
  readonly stateHashHex: string;
  readonly patchFormatVersion: number;
  readonly patchCount: number;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  free(): void;
}

export interface WasmDeferredCommitResultHandle {
  readonly changeIdHex: string;
  readonly patchFormatVersion: number;
  readonly patchCount: number;
  readonly createdCount?: number;
  outboundChange(): Uint8Array;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  createdBytes(): Uint8Array;
  createdKindAt?(index: number): number | undefined;
  createdIdHexAt?(index: number): string | undefined;
  free(): void;
}

export interface WasmDeferredApplyResultHandle {
  readonly acceptedChanges: number;
  readonly pendingChanges: number;
  readonly patchFormatVersion: number;
  readonly patchCount: number;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  free(): void;
}

export interface WasmCommandResultHandle {
  readonly patchFormatVersion: number;
  readonly patchCount: number;
  readonly createdCount?: number;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  /** The canonical `created-identities` list, which `decodeCreatedIdentities` reads. */
  createdBytes(): Uint8Array;
  createdKindAt?(index: number): number | undefined;
  createdIdHexAt?(index: number): string | undefined;
  free(): void;
}

export interface WasmSnapshotArtifactHandle {
  readonly snapshotFormatVersion: number;
  readonly canonicalStateEpoch: number;
  readonly snapshotBlobHashHex: string;
  readonly kernelStateHashHex: string;
  snapshotBlobBytes(): Uint8Array;
  canonicalStateBytes(): Uint8Array;
  free(): void;
}

export interface WasmCommandHandle {
  free(): void;
}

export interface WasmCommandConstructor {
  insertText(textIdHex: string, scalarIndex: number, text: string): WasmCommandHandle;
  deleteText(textIdHex: string, startScalar: number, endScalar: number): WasmCommandHandle;
  setMark?(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    valueCbor: Uint8Array,
    boundaryMode: string,
  ): WasmCommandHandle;
  setMarkBool(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: boolean,
    boundaryMode: string,
  ): WasmCommandHandle;
  setMarkInt(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: bigint,
    boundaryMode: string,
  ): WasmCommandHandle;
  setMarkText(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: string,
    boundaryMode: string,
  ): WasmCommandHandle;
  clearMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode: string,
  ): WasmCommandHandle;
  createTextComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): WasmCommandHandle;
}

export interface WasmCommandBatchHandle {
  push(command: WasmCommandHandle): void;
  len(): number;
  isEmpty(): boolean;
  free(): void;
}

export interface WasmCommandBatchConstructor {
  new (): WasmCommandBatchHandle;
}

export interface WasmTableProjectionHandle {
  readonly componentIdHex: string;
  readonly datasetIdHex: string;
  readonly fieldCount: number;
  readonly rowCount: number;
  fieldIdAt(index: number): string | undefined;
  fieldTypeAt(index: number): string | undefined;
  rowIdAt(rowIndex: number): string | undefined;
  cellCountAt(rowIndex: number): number;
  cellFieldIdAt(rowIndex: number, cellIndex: number): string | undefined;
  cellKindAt(rowIndex: number, cellIndex: number): string | undefined;
  cellTextAt(rowIndex: number, cellIndex: number): string | undefined;
  cellIntAt(rowIndex: number, cellIndex: number): bigint | undefined;
  projectionBytes(): Uint8Array;
  free(): void;
}

export interface WasmChartProjectionHandle {
  readonly componentIdHex: string;
  readonly datasetIdHex: string;
  readonly labelFieldId: string;
  readonly valueFieldId: string;
  readonly pointCount: number;
  pointRowIdAt(index: number): string | undefined;
  pointLabelAt(index: number): string | undefined;
  pointValueAt(index: number): bigint | undefined;
  projectionBytes(): Uint8Array;
  free(): void;
}

export interface WasmBudgetUsageHandle {
  readonly liveComponents: number;
  readonly tombstonedComponents: number;
  readonly definitions: number;
  readonly valuesUpper: bigint;
  readonly bytesUpper: bigint;
  free(): void;
}

export interface WasmBudgetMetricHandle {
  readonly kind: string;
  readonly used: bigint;
  readonly limit: bigint;
  readonly exact: boolean;
  readonly basisPoints: number;
  readonly warning: string | undefined;
  readonly tier: number;
  free(): void;
}

export interface WasmBudgetReportHandle {
  readonly metricCount: number;
  readonly warningCount: number;
  readonly hasWarnings: boolean;
  readonly hasCritical: boolean;
  metricAt(index: number): WasmBudgetMetricHandle | undefined;
  warningAt(index: number): WasmBudgetMetricHandle | undefined;
  free(): void;
}

export interface WasmUndoToMarkResultHandle {
  readonly markId: bigint;
  readonly undoDepth: number;
  readonly redoDepth: number;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly changeCount: number;
  readonly patchCount: number;
  readonly stateHashHex: string;
  changeIdHexAt(index: number): string | undefined;
  outboundChangeAt(index: number): Uint8Array | undefined;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  free(): void;
}

export interface WasmDeferredUndoToMarkResultHandle {
  readonly markId: bigint;
  readonly undoDepth: number;
  readonly redoDepth: number;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly changeCount: number;
  readonly patchCount: number;
  changeIdHexAt(index: number): string | undefined;
  outboundChangeAt(index: number): Uint8Array | undefined;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  free(): void;
}

export interface WasmChunkedCommitResultHandle {
  readonly groupIdHex: string;
  readonly changeCount: number;
  readonly stateHashHex: string;
  readonly patchFormatVersion: number;
  readonly patchCount: number;
  readonly createdCount: number;
  changeIdHexAt(index: number): string | undefined;
  outboundChangeAt(index: number): Uint8Array | undefined;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  createdBytes(): Uint8Array;
  createdKindAt?(index: number): number | undefined;
  createdIdHexAt?(index: number): string | undefined;
  free(): void;
}

export interface WasmDeferredChunkedCommitResultHandle {
  readonly groupIdHex: string;
  readonly changeCount: number;
  readonly patchFormatVersion: number;
  readonly patchCount: number;
  readonly createdCount: number;
  changeIdHexAt(index: number): string | undefined;
  outboundChangeAt(index: number): Uint8Array | undefined;
  patchesBytes(): Uint8Array;
  patchAt(index: number): WasmPatchHandle | undefined;
  createdBytes(): Uint8Array;
  createdKindAt?(index: number): number | undefined;
  createdIdHexAt?(index: number): string | undefined;
  free(): void;
}

export interface WasmPlacementDiagnosticHandle {
  readonly componentIdHex: string;
  readonly reason: string;
  readonly reasonCode: number;
  readonly targetKind: string | undefined;
  readonly targetParentHex: string | undefined;
  readonly targetSlot: string | undefined;
  readonly actorIdHex: string;
  readonly actorSequence: bigint;
  readonly opIndex: number;
  free(): void;
}

export interface WasmPlacementDiagnosticsHandle {
  readonly count: number;
  at(index: number): WasmPlacementDiagnosticHandle | undefined;
  cborBytes(): Uint8Array;
  free(): void;
}

export interface WasmSuccessorIdMapHandle {
  readonly componentCount: number;
  readonly textCount: number;
  readonly commentCount: number;
  readonly seedTextRunTextCount: number;
  cborBytes(): Uint8Array;
  mapComponentId(oldIdHex: string): string | undefined;
  mapTextId(oldIdHex: string): string | undefined;
  mapCommentId(oldIdHex: string): string | undefined;
  free(): void;
}

export interface WasmSeededSuccessorHandle {
  runtime(): WasmRuntimeHandle;
  readonly seedActorIdHex: string;
  readonly seedChangeCount: number;
  seedChangeAt(index: number): Uint8Array | undefined;
  predecessorBytes(): Uint8Array;
  successorIdMapCbor?(): Uint8Array;
  successorIdMap?(): WasmSuccessorIdMapHandle;
  free(): void;
}

export interface WasmReapplyPlanResultHandle {
  readonly commitCount: number;
  readonly stateHashHex: string;
  commitAt(index: number): WasmCommitResultHandle | undefined;
  free(): void;
}

export interface WasmProjectionCursorHandle {
  readonly instanceIdHex: string;
  readonly revision: bigint;
  free(): void;
}

export interface WasmProjectionSnapshotHandle {
  cursor(): WasmProjectionCursorHandle;
  artifact(): WasmSnapshotArtifactHandle;
  free(): void;
}

export interface WasmProjectedCommitResultHandle {
  commit(): WasmCommitResultHandle;
  patchBatchBytes(): Uint8Array;
  free(): void;
}

export interface WasmProjectedApplyResultHandle {
  apply(): WasmApplyResultHandle;
  patchBatchBytes(): Uint8Array;
  free(): void;
}

export interface WasmProjectedDeferredCommitResultHandle {
  commit(): WasmDeferredCommitResultHandle;
  patchBatchBytes(): Uint8Array;
  free(): void;
}

export interface WasmProjectedDeferredApplyResultHandle {
  apply(): WasmDeferredApplyResultHandle;
  patchBatchBytes(): Uint8Array;
  free(): void;
}

export interface WasmPatchBatchValidationHandle {
  readonly disposition: string;
  readonly nextInstanceIdHex: string;
  readonly nextRevision: bigint;
  nextCursor(): WasmProjectionCursorHandle;
  free(): void;
}

export interface WasmAbiVersionHandle {
  readonly major: number;
  readonly minor: number;
  free(): void;
}

export interface WasmAbiCapabilitiesHandle {
  readonly major: number;
  readonly minor: number;
  readonly defaultChangeBodyVersion: number;
  readonly defaultCanonicalStateEpoch: number;
  readonly defaultSnapshotFormatVersion: number;
  readonly defaultProtocolVersion: number;
  readonly patchFormatVersion: number;
  readonly textAnchorVersion: number;
  readonly supportedChangeBodyMask: number;
  readonly supportedStateEpochMask: number;
  readonly supportedSnapshotVersionMask: number;
  readonly supportedProtocolVersionMask: number;
  readonly capabilityFlags: number;
  free(): void;
}

export interface WasmRuntimeHandle {
  documentIdHex?(): string;
  scopeIdHex?(): string;
  actorIdHex?(): string;
  insertText(textIdHex: string, scalarIndex: number, text: string): WasmCommitResultHandle;
  deleteText(textIdHex: string, startScalar: number, endScalar: number): WasmCommitResultHandle;
  setMark?(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    valueCbor: Uint8Array,
    boundaryMode: string,
  ): WasmCommitResultHandle;
  setMarkBool(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: boolean,
    boundaryMode: string,
  ): WasmCommitResultHandle;
  setMarkInt(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: bigint,
    boundaryMode: string,
  ): WasmCommitResultHandle;
  setMarkText(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: string,
    boundaryMode: string,
  ): WasmCommitResultHandle;
  clearMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode: string,
  ): WasmCommitResultHandle;
  createTextComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): WasmCommitResultHandle;
  beginTransaction(undoable: boolean): bigint;
  executeCommand(txHandle: bigint, command: WasmCommandHandle): WasmCommandResultHandle;
  commitTransaction(txHandle: bigint): WasmCommitResultHandle;
  commitTransactionDeferredHash?(txHandle: bigint): WasmDeferredCommitResultHandle;
  commitTransactionChunked?(txHandle: bigint): WasmChunkedCommitResultHandle;
  commitTransactionChunkedDeferredHash?(txHandle: bigint): WasmDeferredChunkedCommitResultHandle;
  abortTransaction(txHandle: bigint): void;
  transact(undoable: boolean, batch: WasmCommandBatchHandle): WasmCommitResultHandle;
  transactDeferredHash?(undoable: boolean, batch: WasmCommandBatchHandle): WasmDeferredCommitResultHandle;
  transactHostCommand(undoable: boolean, command: Uint8Array): WasmCommitResultHandle;
  transactHostCommandDeferredHash?(undoable: boolean, command: Uint8Array): WasmDeferredCommitResultHandle;
  transactHostCommandChunked?(undoable: boolean, command: Uint8Array): WasmChunkedCommitResultHandle;
  transactHostCommandChunkedDeferredHash?(undoable: boolean, command: Uint8Array): WasmDeferredChunkedCommitResultHandle;
  executeHostCommand(txHandle: bigint, command: Uint8Array): WasmCommandResultHandle;
  tombstoneSubtree?(componentIdHex: string, undoable: boolean): WasmCommitResultHandle;
  tombstoneSubtreeDeferredHash?(componentIdHex: string, undoable: boolean): WasmDeferredCommitResultHandle;
  tombstoneSubtreeChunked?(componentIdHex: string, undoable: boolean): WasmChunkedCommitResultHandle;
  tombstoneSubtreeChunkedDeferredHash?(componentIdHex: string, undoable: boolean): WasmDeferredChunkedCommitResultHandle;
  budgetUsage?(): WasmBudgetUsageHandle;
  budgetReport?(): WasmBudgetReportHandle;
  checkedBudgetReport?(): WasmBudgetReportHandle;
  exactBudgetReport?(): WasmBudgetReportHandle;
  budgetReportCbor?(): Uint8Array;
  placementDiagnostics?(): WasmPlacementDiagnosticsHandle;
  lastErrorMessage?(): string | undefined;
  setAuthoringPrivileges(structural: boolean): void;
  hasStructuralPrivilege(): boolean;
  setPrincipalId?(principalId: string | null): void;
  principalId?(): string | undefined;
  setOrigin?(origin: string | null): void;
  origin?(): string | undefined;
  setActingFor?(actingFor: string | null): void;
  actingFor?(): string | undefined;
  stateProfiles(): string[];
  registryKeys(): Uint8Array;
  read(query: Uint8Array): Uint8Array;
  undoChange(targetChangeIdHex: string): WasmCommitResultHandle;
  undoChangeDeferredHash?(targetChangeIdHex: string): WasmDeferredCommitResultHandle;
  canUndo(): boolean;
  canRedo(): boolean;
  undoDepth?(): number;
  redoDepth?(): number;
  undoMark?(): bigint;
  adoptUndoHistory?(previous: WasmRuntimeHandle): boolean;
  undoToMark?(markId: bigint): WasmUndoToMarkResultHandle;
  undoToMarkDeferredHash?(markId: bigint): WasmDeferredUndoToMarkResultHandle;
  closeUndoGroup(): void;
  undo(): WasmCommitResultHandle | undefined;
  undoDeferredHash?(): WasmDeferredCommitResultHandle | undefined;
  redo(): WasmCommitResultHandle | undefined;
  redoDeferredHash?(): WasmDeferredCommitResultHandle | undefined;
  applyChange(changeBytes: Uint8Array): WasmApplyResultHandle;
  applyChangeDeferredHash?(changeBytes: Uint8Array): WasmDeferredApplyResultHandle;
  applyChanges?(changesCbor: Uint8Array): WasmApplyResultHandle;
  applyChangesDeferredHash?(changesCbor: Uint8Array): WasmDeferredApplyResultHandle;
  projectionCursor?(): WasmProjectionCursorHandle;
  projectionSnapshot?(): WasmProjectionSnapshotHandle;
  transactProjectedHostCommand?(
    expectedInstanceIdHex: string,
    expectedRevision: bigint,
    undoable: boolean,
    commandCbor: Uint8Array,
  ): WasmProjectedCommitResultHandle;
  transactProjectedHostCommandDeferredHash?(
    expectedInstanceIdHex: string,
    expectedRevision: bigint,
    undoable: boolean,
    commandCbor: Uint8Array,
  ): WasmProjectedDeferredCommitResultHandle;
  applyChangesProjected?(changesCbor: Uint8Array): WasmProjectedApplyResultHandle;
  applyChangesProjectedDeferredHash?(changesCbor: Uint8Array): WasmProjectedDeferredApplyResultHandle;
  snapshot(): WasmSnapshotArtifactHandle;
  stateHashHex(): string;
  officialRegistrySha256Hex(): string;
  visibleText(textIdHex: string): string;
  anchorAt(textIdHex: string, scalarIndex: number, association: string): Uint8Array;
  resolveAnchor(anchorBytes: Uint8Array): number;
  resolveCommentRange(commentIdHex: string): WasmScalarRangeHandle;
  readonly textBlockCount: number;
  textBlockIdAt(index: number): string | undefined;
  textBlockOrder(): string[];
  tableProjection(viewIdHex: string): WasmTableProjectionHandle;
  chartProjection(viewIdHex: string): WasmChartProjectionHandle;
  seal(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
  ): Uint8Array;
  isSealed(): boolean;
  sealInfo(): Uint8Array | undefined;
  genesisPredecessorLink(): Uint8Array | undefined;
  seedSuccessor(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    localActorIdHex: string,
  ): WasmSeededSuccessorHandle;
  planRefusedChangesReapply(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    changesCbor: Uint8Array,
  ): Uint8Array;
  planRefusedCommandsReapply(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    commandsCbor: Uint8Array,
  ): Uint8Array;
  applyReapplyPlan(
    planBytes: Uint8Array,
    undoable: boolean,
    undoGroup?: string | null,
  ): WasmReapplyPlanResultHandle;
  free(): void;
}

export interface WasmRuntimeConstructor {
  new (documentIdHex: string, scopeIdHex: string, actorIdHex: string): WasmRuntimeHandle;
  fromSnapshot(snapshotBytes: Uint8Array, actorIdHex: string): WasmRuntimeHandle;
  seedAgentEntropy?(high: bigint, low: bigint): void;
}

/** The layout record of the native ABI generation that a WebAssembly package belongs to. */
export interface WasmAbiLayoutHandle {
  readonly major: number;
  readonly minor: number;
  readonly commandSize: number;
  readonly commitResultSize: number;
  free(): void;
}

export interface WasmRuntimeBindings {
  readonly ArcaRuntime: WasmRuntimeConstructor;
  readonly Command?: WasmCommandConstructor;
  readonly CommandBatch?: WasmCommandBatchConstructor;
  /**
   * The layout record of the package (`abiLayout()`). It is optional in the type so that a stale
   * generated package, which does not export it, is reported by `verifyBindingLayout` as a stale
   * package and not as a missing method.
   */
  readonly abiLayout?: () => WasmAbiLayoutHandle;
  readonly abiVersion?: () => WasmAbiVersionHandle;
  readonly checkAbiVersion?: (
    expectedMajor: number,
    minimumMinor: number,
  ) => WasmAbiVersionHandle;
  readonly abiCapabilities?: () => WasmAbiCapabilitiesHandle;
  readonly validatePatchBatch?: (
    currentInstanceIdHex: string,
    currentRevision: bigint,
    patchBatchCbor: Uint8Array,
  ) => WasmPatchBatchValidationHandle;
  readonly decodeSuccessorIdMap?: (
    cborBytes: Uint8Array,
  ) => WasmSuccessorIdMapHandle;
  readonly seedAgentEntropy?: (high: bigint, low: bigint) => void;
}

export type WebInitInput =
  | RequestInfo
  | URL
  | Response
  | BufferSource
  | WebAssembly.Module;

export type WebSyncInitInput = BufferSource | WebAssembly.Module;

export interface WasmWebModuleBindings extends WasmRuntimeBindings {
  default(
    input?:
      | { module_or_path?: WebInitInput | Promise<WebInitInput> }
      | WebInitInput
      | Promise<WebInitInput>,
  ): Promise<unknown>;
  initSync(module: { module: WebSyncInitInput } | WebSyncInitInput): unknown;
}

function invokeWasm<T>(operation: () => T): T {
  try {
    return operation();
  } catch (error) {
    throw normalizeArcaError(error);
  }
}

/**
 * The layout record of the native ABI generation that this connector was written against
 * (`schemas/native-abi-v1.json`, ADR-0019 section 6): the sizes of `ArcaCommand` and
 * `ArcaCommitResult`, the two structs whose layout changed in RM4.5. The WebAssembly surface passes
 * bytes and has no struct layout of its own, so the record identifies the contract generation of a
 * generated package.
 */
export interface AbiLayoutRecord {
  readonly major: number;
  readonly minor: number;
  readonly commandSize: number;
  readonly commitResultSize: number;
}

export const EXPECTED_ABI_LAYOUT: AbiLayoutRecord = Object.freeze({
  major: 1,
  minor: 2,
  commandSize: 112,
  commitResultSize: 144,
});

/**
 * Verifies the layout record that a generated package reports against the record that this
 * connector expects, and throws an `UnsupportedArtifactVersion` error that names both layouts and
 * says how to rebuild the package when they differ. A package that reports no record at all is a
 * stale package of an earlier generation.
 */
export function verifyBindingLayout(
  actual: AbiLayoutRecord | undefined,
  expected: AbiLayoutRecord = EXPECTED_ABI_LAYOUT,
): void {
  const describe = (layout: AbiLayoutRecord): string =>
    `native ABI ${layout.major}.${layout.minor} (ArcaCommand ${layout.commandSize} bytes, ` +
    `ArcaCommitResult ${layout.commitResultSize} bytes)`;
  if (actual === undefined) {
    throw createArcaError(
      "UnsupportedArtifactVersion",
      `the WebAssembly package does not report its layout (abiLayout is missing): it is a stale ` +
        `generated package, but this connector expects ${describe(expected)}; rebuild it with ` +
        `npm run build:wasm`,
    );
  }
  if (
    actual.major !== expected.major ||
    actual.minor !== expected.minor ||
    actual.commandSize !== expected.commandSize ||
    actual.commitResultSize !== expected.commitResultSize
  ) {
    throw createArcaError(
      "UnsupportedArtifactVersion",
      `the WebAssembly package belongs to ${describe(actual)}, but this connector expects ` +
        `${describe(expected)}; rebuild the package with npm run build:wasm`,
    );
  }
}

/** The layout record that `bindings` report, copied out of the WebAssembly handle. */
function bindingLayoutOf(bindings: WasmRuntimeBindings): AbiLayoutRecord | undefined {
  if (typeof bindings.abiLayout !== "function") {
    return undefined;
  }
  const handle = bindings.abiLayout();
  try {
    return Object.freeze({
      major: handle.major,
      minor: handle.minor,
      commandSize: handle.commandSize,
      commitResultSize: handle.commitResultSize,
    });
  } finally {
    handle.free();
  }
}

const verifiedBindings = new WeakSet<object>();
const liveRuntimeInstances = new WeakSet<ArcaRuntime>();
let defaultBindings: WasmRuntimeBindings | null = null;

export function registerDefaultWasmBindings(bindings: WasmRuntimeBindings): void {
  defaultBindings = bindings;
}

function runtime_seedBindingsEntropy(bindings: WasmRuntimeBindings): void {
  const seeder =
    typeof bindings.seedAgentEntropy === "function"
      ? (high: bigint, low: bigint) => bindings.seedAgentEntropy!(high, low)
      : typeof bindings.ArcaRuntime?.seedAgentEntropy === "function"
        ? (high: bigint, low: bigint) =>
            bindings.ArcaRuntime.seedAgentEntropy!(high, low)
        : null;
  if (!seeder) {
    return;
  }
  const cryptoObj = (
    globalThis as {
      readonly crypto?: {
        getRandomValues?: (typedArray: Uint32Array) => Uint32Array;
      };
    }
  ).crypto;
  if (!cryptoObj || typeof cryptoObj.getRandomValues !== "function") {
    return;
  }
  const words = new Uint32Array(4);
  cryptoObj.getRandomValues(words);
  const high = (BigInt(words[0]!) << 32n) | BigInt(words[1]!);
  const low = (BigInt(words[2]!) << 32n) | BigInt(words[3]!);
  seeder(high, low);
}

function resolveBindings(bindings?: WasmRuntimeBindings): WasmRuntimeBindings {
  const resolved = bindings ?? defaultBindings;
  if (!resolved) {
    throw createArcaError(
      "WasmNotInitialized",
      "WebAssembly bindings are not initialized; call ArcaWebRuntimeHost.init() or initSync() first",
    );
  }
  // The first use of a set of bindings verifies its layout record once (ADR-0019 section 6).
  if (!verifiedBindings.has(resolved)) {
    verifyBindingLayout(bindingLayoutOf(resolved));
    verifiedBindings.add(resolved);
    runtime_seedBindingsEntropy(resolved);
  }
  return resolved;
}

export class ArcaRuntime {
  private disposed = false;
  // Function property ensures HTML structuredClone / Worker.postMessage rejects
  // live runtime handles with DataCloneError rather than cloning raw pointers.
  private readonly nonTransferableHandle: () => void = () => {};
  // The text-block order of every open transaction that placed a block through the sugar, seeded
  // once from the committed order and updated with each block that the transaction placed, as the
  // Rust `BlockPlacer` does. It is dropped at commit and abort.
  private readonly blockOrderMirrors = new Map<string, string[]>();

  private constructor(
    private readonly runtime: WasmRuntimeHandle,
    private readonly bindings: WasmRuntimeBindings,
    public readonly documentIdHex: string,
    public readonly scopeIdHex: string,
    public readonly actorIdHex: string,
  ) {
    void this.nonTransferableHandle;
    liveRuntimeInstances.add(this);
  }

  /** The layout record that the active bindings report (see `verifyBindingLayout`). */
  static bindingLayout(bindings?: WasmRuntimeBindings): AbiLayoutRecord {
    const resolved = resolveBindings(bindings);
    return bindingLayoutOf(resolved)!;
  }

  /** Reports the semantic ABI version `{ major, minor }` of the active WASM package. */
  static abiVersion(bindings?: WasmRuntimeBindings): AbiVersionRecord {
    const resolved = resolveBindings(bindings);
    if (typeof resolved.abiVersion !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export abiVersion(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const handle = resolved.abiVersion!();
      try {
        return Object.freeze({
          major: handle.major,
          minor: handle.minor,
        });
      } finally {
        handle.free();
      }
    });
  }

  /**
   * Checks that the active WASM package supports `(expectedMajor, minimumMinor)` and throws a
   * structured `UnsupportedArtifactVersion` error (`status = 17, subcode = 7`) on mismatch.
   */
  static checkAbiVersion(
    expectedMajor: number,
    minimumMinor: number,
    bindings?: WasmRuntimeBindings,
  ): AbiVersionRecord {
    const resolved = resolveBindings(bindings);
    if (typeof resolved.checkAbiVersion !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export checkAbiVersion(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const handle = resolved.checkAbiVersion!(expectedMajor, minimumMinor);
      try {
        return Object.freeze({
          major: handle.major,
          minor: handle.minor,
        });
      } finally {
        handle.free();
      }
    });
  }

  /** Reports the capability flags and artifact version bitmasks of the active WASM package. */
  static abiCapabilities(bindings?: WasmRuntimeBindings): AbiCapabilitiesRecord {
    const resolved = resolveBindings(bindings);
    if (typeof resolved.abiCapabilities !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export abiCapabilities(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const handle = resolved.abiCapabilities!();
      try {
        return Object.freeze({
          major: handle.major,
          minor: handle.minor,
          defaultChangeBodyVersion: handle.defaultChangeBodyVersion,
          defaultCanonicalStateEpoch: handle.defaultCanonicalStateEpoch,
          defaultSnapshotFormatVersion: handle.defaultSnapshotFormatVersion,
          defaultProtocolVersion: handle.defaultProtocolVersion,
          patchFormatVersion: handle.patchFormatVersion,
          textAnchorVersion: handle.textAnchorVersion,
          supportedChangeBodyMask: handle.supportedChangeBodyMask,
          supportedStateEpochMask: handle.supportedStateEpochMask,
          supportedSnapshotVersionMask: handle.supportedSnapshotVersionMask,
          supportedProtocolVersionMask: handle.supportedProtocolVersionMask,
          capabilityFlags: handle.capabilityFlags,
        });
      } finally {
        handle.free();
      }
    });
  }

  /**
   * Validates a canonical `projection-patch-batch` v1 payload against `(currentInstanceIdHex,
   * currentRevision)` and returns `{ disposition, nextCursor }`, or throws a structured
   * `ResyncRequired` error (`status = 21, subcode = 3..=6`).
   */
  static validatePatchBatch(
    currentInstanceIdHex: string,
    currentRevision: number | bigint,
    patchBatchCbor: Uint8Array,
    bindings?: WasmRuntimeBindings,
  ): PatchBatchValidationResult {
    const resolved = resolveBindings(bindings);
    if (typeof resolved.validatePatchBatch !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export validatePatchBatch(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const handle = resolved.validatePatchBatch!(
        currentInstanceIdHex,
        BigInt(currentRevision),
        patchBatchCbor,
      );
      try {
        const disposition: PatchBatchDisposition =
          handle.disposition === "ignored_old" ? "ignored_old" : "apply";
        const nextCursor: ProjectionCursor = Object.freeze({
          instanceIdHex: handle.nextInstanceIdHex,
          revision: handle.nextRevision,
        });
        return Object.freeze({
          disposition,
          nextCursor,
        });
      } finally {
        handle.free();
      }
    });
  }

  /**
   * Decodes and validates canonical `successor-id-map-v1` CBOR bytes (`ADR-0029` Addition A),
   * running through the active WASM `decodeSuccessorIdMap` validator when exported.
   */
  static decodeSuccessorIdMap(
    cborBytes: Uint8Array,
    bindings?: WasmRuntimeBindings,
  ): ArcaSuccessorIdMap {
    const resolved = bindings ?? defaultBindings;
    if (resolved && typeof resolved.decodeSuccessorIdMap === "function") {
      if (!verifiedBindings.has(resolved)) {
        resolveBindings(resolved);
      }
      invokeWasm(() => {
        const handle = resolved.decodeSuccessorIdMap!(cborBytes);
        handle.free();
      });
    }
    return decodeSuccessorIdMap(cborBytes);
  }

  static create(ids: RuntimeIds, bindings?: WasmRuntimeBindings): ArcaRuntime {
    const resolved = resolveBindings(bindings);
    const { ArcaRuntime: RuntimeClass } = resolved;
    return invokeWasm(() => {
      runtime_seedBindingsEntropy(resolved);
      const handle = new RuntimeClass(
        ids.documentIdHex,
        ids.scopeIdHex,
        ids.actorIdHex,
      );
      try {
        const docHex =
          typeof handle.documentIdHex === "function"
            ? handle.documentIdHex()
            : ids.documentIdHex.toLowerCase();
        const scopeHex =
          typeof handle.scopeIdHex === "function"
            ? handle.scopeIdHex()
            : ids.scopeIdHex.toLowerCase();
        const actorHex =
          typeof handle.actorIdHex === "function"
            ? handle.actorIdHex()
            : ids.actorIdHex.toLowerCase();
        return new ArcaRuntime(handle, resolved, docHex, scopeHex, actorHex);
      } catch (err) {
        handle.free();
        throw err;
      }
    });
  }

  static fromSnapshot(
    snapshot: Uint8Array,
    actorIdHex: string,
    bindings?: WasmRuntimeBindings,
  ): ArcaRuntime {
    const resolved = resolveBindings(bindings);
    const { ArcaRuntime: RuntimeClass } = resolved;
    return invokeWasm(() => {
      runtime_seedBindingsEntropy(resolved);
      const handle = RuntimeClass.fromSnapshot(snapshot, actorIdHex);
      try {
        const docHex =
          typeof handle.documentIdHex === "function"
            ? handle.documentIdHex()
            : extractSnapshotMetadata(snapshot).documentIdHex;
        const scopeHex =
          typeof handle.scopeIdHex === "function"
            ? handle.scopeIdHex()
            : extractSnapshotMetadata(snapshot).scopeIdHex;
        const resolvedActorHex =
          typeof handle.actorIdHex === "function"
            ? handle.actorIdHex()
            : actorIdHex.toLowerCase();
        return new ArcaRuntime(
          handle,
          resolved,
          docHex,
          scopeHex,
          resolvedActorHex,
        );
      } catch (err) {
        handle.free();
        throw err;
      }
    });
  }

  restoreFromSnapshot(snapshot: Uint8Array): ArcaRuntime {
    this.ensureActive();
    const structural = this.hasStructuralPrivilege();
    const principal = this.principalId();
    const orig = this.origin();
    const actingFor = this.actingFor();
    const next = ArcaRuntime.fromSnapshot(snapshot, this.actorIdHex, this.bindings);
    try {
      if (structural) {
        next.setAuthoringPrivileges(true);
      }
      if (principal !== null) {
        next.setPrincipalId(principal);
      }
      if (orig !== null) {
        next.setOrigin(orig);
      }
      if (actingFor !== null) {
        next.setActingFor(actingFor);
      }
      return next;
    } catch (err) {
      next.free();
      throw err;
    }
  }

  /**
   * Creates a new runtime from this runtime's current canonical snapshot with `actorIdHex` as the
   * local actor, preserving structural authoring privileges and default attribution (`ADR-0029` Addition C + `0.1.0-alpha.5` Item 9).
   */
  withActor(actorIdHex: string): ArcaRuntime {
    this.ensureActive();
    const structural = this.hasStructuralPrivilege();
    const principal = this.principalId();
    const orig = this.origin();
    const actingFor = this.actingFor();
    const snap = this.snapshot();
    const next = ArcaRuntime.fromSnapshot(
      snap.snapshotBlobBytes,
      actorIdHex,
      this.bindings,
    );
    try {
      if (structural) {
        next.setAuthoringPrivileges(true);
      }
      if (principal !== null) {
        next.setPrincipalId(principal);
      }
      if (orig !== null) {
        next.setOrigin(orig);
      }
      if (actingFor !== null) {
        next.setActingFor(actingFor);
      }
      return next;
    } catch (err) {
      next.free();
      throw err;
    }
  }

  insertText(textIdHex: string, scalarIndex: number, text: string): CommitResult {
    const handle = this.ensureActive();
    const validScalarIndex = assertValidScalarIndex(scalarIndex, "scalarIndex");
    return invokeWasm(() =>
      commitResult(handle.insertText(textIdHex, validScalarIndex, text)),
    );
  }

  deleteText(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
  ): CommitResult {
    const handle = this.ensureActive();
    const validStart = assertValidScalarIndex(startScalar, "startScalar");
    const validEnd = assertValidScalarIndex(endScalar, "endScalar");
    return invokeWasm(() =>
      commitResult(handle.deleteText(textIdHex, validStart, validEnd)),
    );
  }

  setMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: MarkValueInput,
    boundaryMode: MarkBoundaryMode,
  ): CommitResult {
    const handle = this.ensureActive();
    const validStart = assertValidScalarIndex(startScalar, "startScalar");
    const validEnd = assertValidScalarIndex(endScalar, "endScalar");
    const normalized = normalizeMarkValue(value);
    return invokeWasm(() => {
      switch (normalized.kind) {
        case "bool":
          return commitResult(
            handle.setMarkBool(
              textIdHex,
              validStart,
              validEnd,
              key,
              normalized.value,
              boundaryMode,
            ),
          );
        case "int":
          return commitResult(
            handle.setMarkInt(
              textIdHex,
              validStart,
              validEnd,
              key,
              BigInt(normalized.value),
              boundaryMode,
            ),
          );
        case "text":
          return commitResult(
            handle.setMarkText(
              textIdHex,
              validStart,
              validEnd,
              key,
              normalized.value,
              boundaryMode,
            ),
          );
        case "cbor": {
          if (typeof handle.setMark !== "function") {
            throw createArcaError(
              "UnsupportedArtifactVersion",
              "the WebAssembly package does not export setMark(); rebuild it with npm run build:wasm",
            );
          }
          return commitResult(
            handle.setMark(
              textIdHex,
              validStart,
              validEnd,
              key,
              normalized.bytes,
              boundaryMode,
            ),
          );
        }
      }
    });
  }

  clearMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode: MarkBoundaryMode,
  ): CommitResult {
    const handle = this.ensureActive();
    const validStart = assertValidScalarIndex(startScalar, "startScalar");
    const validEnd = assertValidScalarIndex(endScalar, "endScalar");
    return invokeWasm(() =>
      commitResult(
        handle.clearMark(textIdHex, validStart, validEnd, key, boundaryMode),
      ),
    );
  }

  /**
   * Creates a comment thread on a text range as one change. The runtime derives the identity of
   * the thread and the result lists it in `created` (ADR-0022 decision 2.1); the host passes none.
   */
  createTextComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): CommitResult {
    const handle = this.ensureActive();
    const validStart = assertValidScalarIndex(startScalar, "startScalar");
    const validEnd = assertValidScalarIndex(endScalar, "endScalar");
    return invokeWasm(() =>
      commitResult(
        handle.createTextComment(
          textIdHex,
          validStart,
          validEnd,
          body,
          createdBy,
          quotedContext ?? null,
        ),
      ),
    );
  }

  /**
   * The keys of the effective registry of this runtime (the official definitions and every
   * appended one) as the canonical `registry-keys` list (wire-protocol.cddl), sorted by
   * definition hash. The full registry read belongs to RM6.
   */
  registryKeysBytes(): Uint8Array {
    const handle = this.ensureActive();
    return invokeWasm(() => copyBytes(handle.registryKeys()));
  }

  /** The decoded `registryKeysBytes`. */
  registryKeys(): readonly RegistryKey[] {
    return decodeRegistryKeys(this.registryKeysBytes());
  }

  /**
   * Answers one read query (`read-query`, wire-protocol.cddl) with the canonical CBOR of the view
   * that it names. A view is a function of the canonical state, and a read changes nothing.
   */
  readBytes(query: Uint8Array): Uint8Array {
    const handle = this.ensureActive();
    return invokeWasm(() => copyBytes(handle.read(query)));
  }

  /** The view of one component: its definition, lifecycle, fields, and slots. */
  readComponent(componentIdHex: string): ComponentView {
    return decodeComponentView(this.readBytes(encodeReadQuery({ kind: "component", componentIdHex })));
  }

  /** The attached children of the scope root or of one slot, in order. */
  readChildren(target: PlacementTarget): readonly string[] {
    return decodeComponentChildren(this.readBytes(encodeReadQuery({ kind: "children", target })));
  }

  /** Convenience helper returning the attached children of the scope root in order. */
  rootChildren(): readonly string[] {
    return this.readChildren({ kind: "scopeRoot" });
  }

  /** The view of one text: visible text, mark ranges, and inline atoms, in Unicode scalar values. */
  readText(textIdHex: string): TextView {
    return decodeTextView(this.readBytes(encodeReadQuery({ kind: "text", textIdHex })));
  }

  /** The identities of every comment thread. */
  readCommentIds(): readonly string[] {
    return decodeCommentIds(this.readBytes(encodeReadQuery({ kind: "commentIds" })));
  }

  /** The view of one comment thread: range, status, and messages in display order. */
  readComment(commentIdHex: string): CommentView {
    return decodeCommentView(this.readBytes(encodeReadQuery({ kind: "comment", commentIdHex })));
  }

  /** The identities of the root texts. */
  readRootTexts(): readonly string[] {
    return decodeRootTexts(this.readBytes(encodeReadQuery({ kind: "rootTexts" })));
  }

  /** Resolves one declared reference field on `componentIdHex` (read query 7). */
  resolveReference(componentIdHex: string, field: string): ReferenceResolutionView {
    return decodeReferenceResolutionView(
      this.readBytes(encodeReadQuery({ kind: "resolveReference", componentIdHex, field })),
    );
  }

  /** Reads every definition in the effective registry sorted by definition hash (read query 8). */
  effectiveRegistry(): readonly EffectiveRegistryEntryView[] {
    return decodeEffectiveRegistryView(
      this.readBytes(encodeReadQuery({ kind: "effectiveRegistry" })),
    );
  }

  /** Reads the canonical scope-policy state (read query 9, ADR-0027), or `null` when unset. */
  readScopePolicy(): ScopePolicyState | null {
    return decodeScopePolicyView(
      this.readBytes(encodeReadQuery({ kind: "scopePolicy" })),
    );
  }

  /** Reads a component subtree in one query (read query 10, ADR-0029 Item 6). */
  readSubtree(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): SubtreeView {
    return decodeSubtreeView(
      this.readBytes(encodeSubtreeReadQuery(componentIdHex, options)),
    );
  }

  /**
   * Reads a component subtree along with its raw canonical `subtree-view` CBOR bytes and
   * plain SHA-256 hash over those canonical bytes (`preconditionSubtreeHashEquals`, ADR-0029).
   */
  readSubtreeWithHash(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): {
    readonly view: SubtreeView;
    readonly viewBytes: Uint8Array;
    readonly subtreeHashHex: string;
  } {
    const viewBytes = this.readBytes(encodeSubtreeReadQuery(componentIdHex, options));
    return Object.freeze({
      view: decodeSubtreeView(viewBytes),
      viewBytes,
      subtreeHashHex: computeSubtreeViewHashHex(viewBytes),
    });
  }

  /** Reads the whole document tree in one query (read query 11, ADR-0029 Item 6). */
  readDocument(options?: DocumentReadOptions): DocumentView {
    return decodeDocumentView(this.readBytes(encodeDocumentReadQuery(options)));
  }

  /** Executes a batch of up to 256 non-nested read queries (read query 12, ADR-0029 Item 6). */
  readBatch(queries: readonly ReadQuerySingle[]): readonly Uint8Array[] {
    return decodeReadBatchView(this.readBytes(encodeReadBatchQuery(queries)));
  }

  /** Reads every retained placement-conflict diagnostic (read query 13, ADR-0029 Item 10). */
  readPlacementDiagnostics(): readonly PlacementDiagnosticView[] {
    const handle = this.ensureActive();
    if (typeof handle.placementDiagnostics === "function") {
      return invokeWasm(() => {
        const diagHandle = handle.placementDiagnostics!();
        try {
          return decodePlacementDiagnosticsView(copyBytes(diagHandle.cborBytes()));
        } finally {
          diagHandle.free();
        }
      });
    }
    return decodePlacementDiagnosticsView(
      this.readBytes(encodePlacementDiagnosticsQuery()),
    );
  }

  /** Returns the current O(1) runtime budget usage counters (`ADR-0029` Item 8). */
  budgetUsage(): BudgetUsageSnapshot {
    const handle = this.ensureActive();
    if (typeof handle.budgetUsage !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export budgetUsage(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const usage = handle.budgetUsage!();
      try {
        return Object.freeze({
          liveComponents: usage.liveComponents,
          tombstonedComponents: usage.tombstonedComponents,
          definitions: usage.definitions,
          valuesUpper: usage.valuesUpper,
          bytesUpper: usage.bytesUpper,
        });
      } finally {
        usage.free();
      }
    });
  }

  /** Returns the O(1) upper-bound budget report across all 5 dimensions (`ADR-0029` Item 8). */
  budgetReport(): BudgetReportSnapshot {
    const handle = this.ensureActive();
    if (typeof handle.budgetReport !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export budgetReport(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => extractBudgetReport(handle.budgetReport!()));
  }

  /**
   * Returns the checked budget report across all 5 dimensions (`ADR-0029` Item 8). Runs in O(1)
   * below the 80% warning threshold and upgrades to an exact walk above it; pass `{ exact: true }`
   * (or call `exactBudgetReport()`) to force an unconditional exact walk (`exact: true`).
   */
  checkedBudgetReport(options?: {
    readonly exact?: boolean;
  }): BudgetReportSnapshot {
    if (options?.exact === true) {
      return this.exactBudgetReport();
    }
    const handle = this.ensureActive();
    if (typeof handle.checkedBudgetReport !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export checkedBudgetReport(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => extractBudgetReport(handle.checkedBudgetReport!()));
  }

  /**
   * Always runs an exact full walk across all 5 budget dimensions and returns a report with
   * `exact: true` (`ADR-0029` Item 8).
   */
  exactBudgetReport(): BudgetReportSnapshot {
    const handle = this.ensureActive();
    if (typeof handle.exactBudgetReport !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export exactBudgetReport(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => extractBudgetReport(handle.exactBudgetReport!()));
  }

  /** Returns the canonical CBOR `budget-report-view-v1` payload (`ADR-0029` Item 8). */
  budgetReportCbor(): Uint8Array {
    const handle = this.ensureActive();
    if (typeof handle.budgetReportCbor !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export budgetReportCbor(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => copyBytes(handle.budgetReportCbor!()));
  }

  /** Decodes `budgetReportCbor()` into the wire-canonical `BudgetReportView` (`ADR-0029` Item 8). */
  readBudgetReport(): BudgetReportView {
    return decodeBudgetReportView(this.budgetReportCbor());
  }

  /** Returns the structured diagnostic message recorded by the last refusal, if any (`ADR-0029` Item 10). */
  lastErrorMessage(): string | null {
    const handle = this.ensureActive();
    if (typeof handle.lastErrorMessage !== "function") {
      return null;
    }
    return invokeWasm(() => handle.lastErrorMessage!() ?? null);
  }

  /**
   * Sets the document scope policy at genesis through host command `19` (`SetScopePolicy`, ADR-0027).
   * Requires `setAuthoringPrivileges(true)` on this local runtime session.
   */
  setScopePolicy(policy: ScopePolicyV1Input, undoable = false): CommitResult {
    return this.transactHostCommand(
      undoable,
      encodeHostStep(setScopePolicyStep(policy)),
    );
  }

  /**
   * Sets whether this local runtime session holds structural authoring privilege (`ADR-0027`),
   * gating host command `19` (`SetScopePolicy`) and `scope_policy.protected_definitions`.
   */
  setAuthoringPrivileges(structural: boolean): void {
    const handle = this.ensureActive();
    invokeWasm(() => handle.setAuthoringPrivileges(structural));
  }

  /** Returns whether this local runtime session currently holds structural authoring privilege. */
  hasStructuralPrivilege(): boolean {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.hasStructuralPrivilege());
  }

  /**
   * Sets the default `ChangeMetadata.principal_id` stamped onto locally authored changes
   * (including transactions, chunked commits, undo, redo, and undo-to-mark) whenever the
   * transaction metadata does not specify one explicitly (`SPEC-013`, `ADR-0029` §5.2).
   * Passing `null` or an empty string clears the default principal.
   */
  setPrincipalId(principalId: string | null): void {
    const handle = this.ensureActive();
    if (typeof handle.setPrincipalId !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export setPrincipalId(); rebuild it with npm run build:wasm",
      );
    }
    const normalized =
      principalId !== null && principalId.length > 0 ? principalId : null;
    invokeWasm(() => handle.setPrincipalId!(normalized));
  }

  /**
   * Returns the default `ChangeMetadata.principal_id` configured on this runtime session, if any
   * (`SPEC-013`, `ADR-0029` §5.2).
   */
  principalId(): string | null {
    const handle = this.ensureActive();
    if (typeof handle.principalId !== "function") {
      return null;
    }
    return invokeWasm(() => handle.principalId!() ?? null);
  }

  /**
   * Sets the default `ChangeMetadata.origin` (e.g. `"service-writer"`) stamped onto locally
   * authored changes (`0.1.0-alpha.5` Item 9). Passing `null` or empty string restores default `"local"`.
   */
  setOrigin(origin: string | null): void {
    const handle = this.ensureActive();
    if (typeof handle.setOrigin !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export setOrigin(); rebuild it with npm run build:wasm",
      );
    }
    const normalized = origin !== null && origin.length > 0 ? origin : null;
    invokeWasm(() => handle.setOrigin!(normalized));
  }

  /** Returns the configured default `ChangeMetadata.origin`, or `null` when using `"local"`. */
  origin(): string | null {
    const handle = this.ensureActive();
    if (typeof handle.origin !== "function") {
      return null;
    }
    return invokeWasm(() => handle.origin!() ?? null);
  }

  /**
   * Sets the default `acting_for` principal stamped in `ChangeMetadata.extensions["arcanine.acting_for"]`
   * on locally authored changes (`0.1.0-alpha.5` Item 9). Passing `null` or empty string clears it.
   */
  setActingFor(actingFor: string | null): void {
    const handle = this.ensureActive();
    if (typeof handle.setActingFor !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export setActingFor(); rebuild it with npm run build:wasm",
      );
    }
    const normalized = actingFor !== null && actingFor.length > 0 ? actingFor : null;
    invokeWasm(() => handle.setActingFor!(normalized));
  }

  /** Returns the configured default `acting_for` principal, or `null` if unset. */
  actingFor(): string | null {
    const handle = this.ensureActive();
    if (typeof handle.actingFor !== "function") {
      return null;
    }
    return invokeWasm(() => handle.actingFor!() ?? null);
  }

  /**
   * Resolves `typeId@schemaVersion` to the definition that a `CreateComponent` pins, through the
   * registry keys of this runtime. A key that two definitions share throws `DefinitionKeyConflict`
   * and the runtime never pins a hash from a key alone (ADR-0022 rules R-c and R-e).
   */
  resolveDefinition(typeId: string, schemaVersion = 1): PinnedDefinitionKey {
    return resolveDefinition(this.registryKeys(), typeId, schemaVersion);
  }

  /** The document identifier of this runtime, lowercase hex. */
  documentId(): string {
    this.ensureActive();
    return this.documentIdHex;
  }

  /** The scope identifier of this runtime, lowercase hex. */
  scopeId(): string {
    this.ensureActive();
    return this.scopeIdHex;
  }

  /** The local actor identifier of this runtime, lowercase hex. */
  actorId(): string {
    this.ensureActive();
    return this.actorIdHex;
  }

  /** Appends a paragraph at `blockIndex` among the attached text blocks, as one change. */
  createParagraph(blockIndex: number): CommitResult {
    return this.transactComponentCommands([{ kind: "createParagraph", blockIndex }]);
  }

  /**
   * Creates one root text as one change, through the host command `CreateRootText` (tag 15,
   * ADR-0022 decision 2.3). The runtime derives the identity of the text from the creating
   * operation, and the result lists it in `created` as kind `rootText`: a host never chooses a
   * text identity, and a text command on any identity that no change created is refused.
   */
  createRootText(): CommitResult {
    return this.transactHostCommand(true, encodeHostStep({ kind: "createRootText" }));
  }

  /**
   * Inserts one inline atom of `kind` at the visible gap `scalarIndex` as one change, through the
   * host command `InsertInline` (tag 16, ADR-0024 decision 1). The atom is one scalar, U+FFFC, with
   * the immutable payload `value`; the patches are `TextInserted` then `InlineChanged`. The kind is
   * a member of the closed set and the value is checked against the schema of the kind by the
   * runtime, which refuses a failure with `InvalidRange`.
   */
  insertInline(
    textIdHex: string,
    scalarIndex: number,
    kind: InlineKind,
    value: CborValue,
  ): CommitResult {
    const validScalarIndex = assertValidScalarIndex(scalarIndex, "scalarIndex");
    return this.transactHostCommand(
      true,
      encodeHostStep(insertInlineStep(textIdHex, validScalarIndex, kind, value)),
    );
  }

  /** Inserts a mention (`ref`, and an optional `label`) at a visible gap, as one change. */
  insertMention(
    textIdHex: string,
    scalarIndex: number,
    ref: string,
    label?: string,
  ): CommitResult {
    return this.insertInline(textIdHex, scalarIndex, "core.mention", mentionValue(ref, label));
  }

  /** Inserts a date at a visible gap, as one change. */
  insertDate(textIdHex: string, scalarIndex: number, value: string): CommitResult {
    return this.insertInline(textIdHex, scalarIndex, "core.date", dateValue(value));
  }

  /** Inserts an inline equation (TeX source) at a visible gap, as one change. */
  insertInlineEquation(textIdHex: string, scalarIndex: number, tex: string): CommitResult {
    return this.insertInline(
      textIdHex,
      scalarIndex,
      "core.inline-equation",
      inlineEquationValue(tex),
    );
  }

  /** Inserts a footnote reference (the identifier of its footnote) at a visible gap, as one change. */
  insertFootnoteReference(
    textIdHex: string,
    scalarIndex: number,
    identifier: string,
  ): CommitResult {
    return this.insertInline(
      textIdHex,
      scalarIndex,
      "core.footnote-reference",
      footnoteReferenceValue(identifier),
    );
  }

  /** Appends a heading of `level` (1 to 6) at `blockIndex`, as one change. */
  createHeading(level: number, blockIndex: number): CommitResult {
    return this.transactComponentCommands([{ kind: "createHeading", level, blockIndex }]);
  }

  /** Creates a dataset with `fields` as its columns, as one change. */
  createDataset(fields: readonly DatasetFieldSpec[]): CommitResult {
    return this.transactComponentCommands([{ kind: "createDataset", fields }]);
  }

  /** Writes one cell of a dataset, as one change. */
  setDatasetCell(
    datasetIdHex: string,
    rowId: string,
    fieldId: string,
    value: DatasetCellValueSpec | string | number | bigint,
  ): CommitResult {
    return this.transactComponentCommands([
      { kind: "setDatasetCell", datasetIdHex, rowId, fieldId, value },
    ]);
  }

  /** Creates a table view over a dataset, as one change. */
  createTableView(datasetIdHex: string): CommitResult {
    return this.transactComponentCommands([{ kind: "createTableView", datasetIdHex }]);
  }

  /** Creates a chart view over a dataset, as one change. */
  createChartView(
    datasetIdHex: string,
    labelFieldId: string,
    valueFieldId: string,
  ): CommitResult {
    return this.transactComponentCommands([
      { kind: "createChartView", datasetIdHex, labelFieldId, valueFieldId },
    ]);
  }

  /**
   * Creates a comment thread on a text range as one change, through the host command
   * `CreateComment` (tag 5). The identity of the thread is derived by the runtime and read from
   * `created` (ADR-0022 decision 2.1).
   */
  createComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): CommitResult {
    const validStart = assertValidScalarIndex(startScalar, "startScalar");
    const validEnd = assertValidScalarIndex(endScalar, "endScalar");
    return this.transactHostCommand(
      true,
      encodeHostStep({
        kind: "createComment",
        textIdHex,
        startScalar: validStart,
        endScalar: validEnd,
        body,
        createdBy,
        quotedContext: quotedContext ?? null,
      }),
    );
  }

  /**
   * Appends one reply to a comment thread as one change, through the host command `AppendComment`
   * (tag 17, ADR-0024 decision 5). The reply is valid on an open and on a resolved thread. The
   * runtime refuses an unknown thread and an empty body with `InvalidRange`. The patch is one
   * `CommentChanged` for the thread.
   */
  appendComment(commentIdHex: string, body: string, author: string): CommitResult {
    return this.transactHostCommand(
      true,
      encodeHostStep(appendCommentStep(commentIdHex, body, author)),
    );
  }

  /**
   * Writes the status of a comment thread as one change, through the host command
   * `SetCommentStatus` (tag 18, ADR-0024 decision 5). Concurrent writes converge on every replica.
   * The runtime refuses an unknown thread with `InvalidRange`. The patch is one `CommentChanged`.
   */
  setCommentStatus(commentIdHex: string, status: CommentStatus): CommitResult {
    return this.transactHostCommand(
      true,
      encodeHostStep(setCommentStatusStep(commentIdHex, status)),
    );
  }

  /** Resolves a comment thread: `setCommentStatus(commentIdHex, "resolved")`. */
  resolveComment(commentIdHex: string): CommitResult {
    return this.setCommentStatus(commentIdHex, "resolved");
  }

  /** Reopens a comment thread: `setCommentStatus(commentIdHex, "open")`. */
  reopenComment(commentIdHex: string): CommitResult {
    return this.setCommentStatus(commentIdHex, "open");
  }

  /**
   * Runs component commands as one change: it opens a transaction, steps every command (a
   * component command is one or two host steps), and commits, or aborts when a step fails.
   */
  private transactComponentCommands(
    commands: readonly RuntimeCommandSpec[],
    undoable = true,
  ): CommitResult {
    const txHandle = this.beginTransaction(undoable);
    try {
      for (const command of commands) {
        this.executeCommand(txHandle, command);
      }
      return this.commitTransaction(txHandle);
    } catch (error) {
      try {
        this.abortTransaction(txHandle);
      } catch {
        // The transaction may already be closed by the failure; the first error is the report.
      }
      throw error;
    }
  }

  private transactComponentCommandsDeferredHash(
    commands: readonly RuntimeCommandSpec[],
    undoable = true,
  ): DeferredCommitResult {
    const txHandle = this.beginTransaction(undoable);
    try {
      for (const command of commands) {
        this.executeCommand(txHandle, command);
      }
      return this.commitTransactionDeferredHash(txHandle);
    } catch (error) {
      try {
        this.abortTransaction(txHandle);
      } catch {
        // The transaction may already be closed by the failure; the first error is the report.
      }
      throw error;
    }
  }

  /** The scope-root order mirror of the transaction, seeded from `rootChildren()` on first use. */
  private blockOrderMirror(txHandle: number | bigint): string[] {
    const key = String(txHandle);
    let mirror = this.blockOrderMirrors.get(key);
    if (mirror === undefined) {
      mirror = [...this.rootChildren()];
      this.blockOrderMirrors.set(key, mirror);
    }
    return mirror;
  }

  /**
   * Expands one component command into host steps inside the open transaction `txHandle` and
   * reports the merged patches and created identities of the steps. A block is created and then
   * attached from the identity that the creating step reported, at the neighbors that the
   * block-order mirror of the transaction gives for its index (rule I4): the committed order plus
   * the blocks that earlier commands of the same transaction placed.
   */
  private executeComponentCommand(
    txHandle: number | bigint,
    spec: ComponentCommandSpec,
  ): CommandResult {
    const run = (step: ReturnType<typeof createParagraphStep>): CommandResult =>
      this.executeHostCommand(txHandle, encodeHostStep(step));
    switch (spec.kind) {
      case "createRootText":
        return run({ kind: "createRootText" });
      case "insertInline":
        return run(insertInlineStep(spec.textIdHex, spec.scalarIndex, spec.inlineKind, spec.value));
      case "createParagraph":
      case "createHeading": {
        const mirror = this.blockOrderMirror(txHandle);
        const { before, after } = blockNeighbors(mirror, spec.blockIndex);
        const created = run(
          spec.kind === "createParagraph"
            ? createParagraphStep(this.registryKeys())
            : createHeadingStep(this.registryKeys(), spec.level),
        );
        const component = created.created.find((identity) => identity.kind === "component");
        if (component === undefined) {
          throw createArcaError("Structural", "a creating step reports its component");
        }
        const placed = run(attachToScopeRootStep(component.idHex, before, after));
        // The block is in the transaction now: the next block of it is placed among the blocks
        // that this one placed. A refused step above leaves the mirror as it was.
        mirror.splice(spec.blockIndex, 0, component.idHex);
        return mergeCommandResults(created, placed);
      }
      case "createDataset":
        return run(createDatasetStep(this.registryKeys(), spec.fields));
      case "setDatasetCell":
        return run(
          setDatasetCellStep(
            spec.datasetIdHex,
            spec.rowId,
            spec.fieldId,
            normalizeDatasetCellValue(spec.value),
          ),
        );
      case "createTableView":
        return run(createTableViewStep(this.registryKeys(), this.scopeIdHex, spec.datasetIdHex));
      case "createChartView":
        return run(
          createChartViewStep(
            this.registryKeys(),
            this.scopeIdHex,
            spec.datasetIdHex,
            spec.labelFieldId,
            spec.valueFieldId,
          ),
        );
    }
  }

  beginTransaction(undoable = true): bigint {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.beginTransaction(undoable));
  }

  executeCommand(
    txHandle: number | bigint,
    command: RuntimeCommandSpec,
  ): CommandResult {
    const handle = this.ensureActive();
    validateRuntimeCommandSpec(command);
    if (isComponentCommand(command)) {
      return this.executeComponentCommand(txHandle, command);
    }
    return invokeWasm(() => {
      const wasmCmd = this.buildWasmCommand(command);
      try {
        return commandResult(handle.executeCommand(BigInt(txHandle), wasmCmd));
      } finally {
        wasmCmd.free();
      }
    });
  }

  commitTransaction(txHandle: number | bigint): CommitResult {
    const handle = this.ensureActive();
    try {
      return invokeWasm(() =>
        commitResult(handle.commitTransaction(BigInt(txHandle))),
      );
    } finally {
      this.blockOrderMirrors.delete(String(txHandle));
    }
  }

  commitTransactionDeferredHash(txHandle: number | bigint): DeferredCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.commitTransactionDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export commitTransactionDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    try {
      return invokeWasm(() =>
        deferredCommitResult(handle.commitTransactionDeferredHash!(BigInt(txHandle))),
      );
    } finally {
      this.blockOrderMirrors.delete(String(txHandle));
    }
  }

  /** Commits an open transaction, automatically splitting into `arcanine.atomic-group.v1` chunks when needed (`ADR-0029` Item 7). */
  commitTransactionChunked(txHandle: number | bigint): ChunkedCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.commitTransactionChunked !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export commitTransactionChunked(); rebuild it with npm run build:wasm",
      );
    }
    try {
      return invokeWasm(() =>
        chunkedCommitResult(handle.commitTransactionChunked!(BigInt(txHandle))),
      );
    } finally {
      this.blockOrderMirrors.delete(String(txHandle));
    }
  }

  /** Deferred-hash variant of `commitTransactionChunked` (`ADR-0029` Item 7). */
  commitTransactionChunkedDeferredHash(
    txHandle: number | bigint,
  ): DeferredChunkedCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.commitTransactionChunkedDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export commitTransactionChunkedDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    try {
      return invokeWasm(() =>
        deferredChunkedCommitResult(
          handle.commitTransactionChunkedDeferredHash!(BigInt(txHandle)),
        ),
      );
    } finally {
      this.blockOrderMirrors.delete(String(txHandle));
    }
  }

  abortTransaction(txHandle: number | bigint): void {
    const handle = this.ensureActive();
    try {
      invokeWasm(() => {
        handle.abortTransaction(BigInt(txHandle));
      });
    } finally {
      this.blockOrderMirrors.delete(String(txHandle));
    }
  }

  transact(
    undoable: boolean,
    commands: readonly RuntimeCommandSpec[],
  ): CommitResult {
    const handle = this.ensureActive();
    for (const spec of commands) {
      validateRuntimeCommandSpec(spec);
    }
    if (commands.some(isComponentCommand)) {
      // A component command names the identity that an earlier step created, so the commands run
      // as steps of one transaction (rule I4) and commit as one change.
      return this.transactComponentCommands(commands, undoable);
    }
    const textCommands = commands.filter(
      (spec): spec is TextCommandSpec => !isComponentCommand(spec),
    );
    const BatchClass = this.requireCommandBatchConstructor();
    return invokeWasm(() => {
      const batch = new BatchClass();
      try {
        for (const spec of textCommands) {
          const wasmCmd = this.buildWasmCommand(spec);
          try {
            batch.push(wasmCmd);
          } finally {
            wasmCmd.free();
          }
        }
        return commitResult(handle.transact(undoable, batch));
      } finally {
        batch.free();
      }
    });
  }

  transactDeferredHash(
    undoable: boolean,
    commands: readonly RuntimeCommandSpec[],
  ): DeferredCommitResult {
    const handle = this.ensureActive();
    for (const spec of commands) {
      validateRuntimeCommandSpec(spec);
    }
    if (commands.some(isComponentCommand)) {
      return this.transactComponentCommandsDeferredHash(commands, undoable);
    }
    if (typeof handle.transactDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export transactDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    const textCommands = commands.filter(
      (spec): spec is TextCommandSpec => !isComponentCommand(spec),
    );
    const BatchClass = this.requireCommandBatchConstructor();
    return invokeWasm(() => {
      const batch = new BatchClass();
      try {
        for (const spec of textCommands) {
          const wasmCmd = this.buildWasmCommand(spec);
          try {
            batch.push(wasmCmd);
          } finally {
            wasmCmd.free();
          }
        }
        return deferredCommitResult(handle.transactDeferredHash!(undoable, batch));
      } finally {
        batch.free();
      }
    });
  }

  /**
   * Runs one host command as one atomic transaction (RM4.5 R4). `command` is canonical CBOR in the
   * closed `host-command` grammar of schemas/wire-protocol.cddl: a step command (tags 1 to 13 and
   * 15 to 18) or an atomic batch (tag 14). The result lists the identities that the change created.
   */
  transactHostCommand(undoable: boolean, command: Uint8Array): CommitResult {
    const handle = this.ensureActive();
    return invokeWasm(() => commitResult(handle.transactHostCommand(undoable, command)));
  }

  /**
   * Deferred-hash variant of `transactHostCommand` (ADR-0020 Amendment 1): commits the host
   * command without computing canonical `KernelStateHash`.
   */
  transactHostCommandDeferredHash(
    undoable: boolean,
    command: Uint8Array,
  ): DeferredCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.transactHostCommandDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export transactHostCommandDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      deferredCommitResult(handle.transactHostCommandDeferredHash!(undoable, command)),
    );
  }

  /** Runs a host command and commits it in chunked `arcanine.atomic-group.v1` changes when needed (`ADR-0029` Item 7). */
  transactHostCommandChunked(
    undoable: boolean,
    command: Uint8Array,
  ): ChunkedCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.transactHostCommandChunked !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export transactHostCommandChunked(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      chunkedCommitResult(handle.transactHostCommandChunked!(undoable, command)),
    );
  }

  /** Deferred-hash variant of `transactHostCommandChunked` (`ADR-0029` Item 7). */
  transactHostCommandChunkedDeferredHash(
    undoable: boolean,
    command: Uint8Array,
  ): DeferredChunkedCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.transactHostCommandChunkedDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export transactHostCommandChunkedDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      deferredChunkedCommitResult(
        handle.transactHostCommandChunkedDeferredHash!(undoable, command),
      ),
    );
  }

  /**
   * Atomically verifies `preconditions` (AND-ed) and executes `steps` through host command tag `20`
   * (`ConditionalTransaction`, `ADR-0029` Item 4). Fails with `PreconditionFailed` `(12, 1)` on mismatch.
   */
  transactConditionalHostCommand(
    undoable: boolean,
    preconditions: readonly HostPrecondition[],
    steps: readonly HostStepCommand[],
  ): CommitResult {
    return this.transactHostCommand(
      undoable,
      encodeHostConditionalTransaction(preconditions, steps),
    );
  }

  /** Deferred-hash variant of `transactConditionalHostCommand` (`ADR-0029` Item 4). */
  transactConditionalHostCommandDeferredHash(
    undoable: boolean,
    preconditions: readonly HostPrecondition[],
    steps: readonly HostStepCommand[],
  ): DeferredCommitResult {
    return this.transactHostCommandDeferredHash(
      undoable,
      encodeHostConditionalTransaction(preconditions, steps),
    );
  }

  /**
   * Atomically tombstones `componentIdHex` and every live descendant in its slot hierarchy
   * bottom-up in a single change (`ADR-0029` Item 8).
   */
  tombstoneSubtree(componentIdHex: string, undoable = true): CommitResult {
    const handle = this.ensureActive();
    if (typeof handle.tombstoneSubtree !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export tombstoneSubtree(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      commitResult(handle.tombstoneSubtree!(componentIdHex, undoable)),
    );
  }

  /** Deferred-hash variant of `tombstoneSubtree` (`ADR-0029` Item 8). */
  tombstoneSubtreeDeferredHash(
    componentIdHex: string,
    undoable = true,
  ): DeferredCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.tombstoneSubtreeDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export tombstoneSubtreeDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      deferredCommitResult(
        handle.tombstoneSubtreeDeferredHash!(componentIdHex, undoable),
      ),
    );
  }

  /**
   * Tombstones `componentIdHex` and every live descendant in its slot hierarchy bottom-up,
   * automatically splitting into `arcanine.atomic-group.v1` chunks when the subtree exceeds the
   * 4,096-operation single-change ceiling (`ADR-0029` Item 8).
   */
  tombstoneSubtreeChunked(
    componentIdHex: string,
    undoable = true,
  ): ChunkedCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.tombstoneSubtreeChunked !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export tombstoneSubtreeChunked(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      chunkedCommitResult(
        handle.tombstoneSubtreeChunked!(componentIdHex, undoable),
      ),
    );
  }

  /** Deferred-hash variant of `tombstoneSubtreeChunked` (`ADR-0029` Item 8). */
  tombstoneSubtreeChunkedDeferredHash(
    componentIdHex: string,
    undoable = true,
  ): DeferredChunkedCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.tombstoneSubtreeChunkedDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export tombstoneSubtreeChunkedDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      deferredChunkedCommitResult(
        handle.tombstoneSubtreeChunkedDeferredHash!(componentIdHex, undoable),
      ),
    );
  }

  /**
   * Runs one host step command inside the open transaction `txHandle`. The result lists the
   * identities that the step created, which a later step of the same transaction names (ADR-0022
   * rule I4). A batch (tag 14) is refused.
   */
  executeHostCommand(txHandle: number | bigint, command: Uint8Array): CommandResult {
    const handle = this.ensureActive();
    return invokeWasm(() =>
      commandResult(handle.executeHostCommand(BigInt(txHandle), command)),
    );
  }

  /**
   * The state profiles that this build executes: the sorted `state-profile-id-set` that the sync
   * Hello frames advertise (ADR-0022 decision 7, rule H1).
   */
  stateProfiles(): readonly string[] {
    const handle = this.ensureActive();
    return invokeWasm(() => Object.freeze([...handle.stateProfiles()]));
  }

  undoChange(targetChangeIdHex: string): CommitResult {
    const handle = this.ensureActive();
    return invokeWasm(() => commitResult(handle.undoChange(targetChangeIdHex)));
  }

  undoChangeDeferredHash(targetChangeIdHex: string): DeferredCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.undoChangeDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export undoChangeDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      deferredCommitResult(handle.undoChangeDeferredHash!(targetChangeIdHex)),
    );
  }

  /** Whether the session undo stack holds an entry (native-abi 1.2 `canUndo`, RM7a). */
  canUndo(): boolean {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.canUndo());
  }

  /** Whether the session redo stack holds an entry (native-abi 1.2 `canRedo`, RM7a). */
  canRedo(): boolean {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.canRedo());
  }

  /** Number of entries currently on the session undo stack (`ADR-0029` Item 10). */
  undoDepth(): number {
    const handle = this.ensureActive();
    if (typeof handle.undoDepth !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export undoDepth(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => handle.undoDepth!());
  }

  /** Number of entries currently on the session redo stack (`ADR-0029` Item 10). */
  redoDepth(): number {
    const handle = this.ensureActive();
    if (typeof handle.redoDepth !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export redoDepth(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => handle.redoDepth!());
  }

  /**
   * Closes any open coalescing undo group and returns a monotonic `markId` representing the
   * current undo-stack position (`ADR-0029` Item 10). Works at any undo depth (mid-session).
   */
  undoMark(): bigint {
    const handle = this.ensureActive();
    if (typeof handle.undoMark !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export undoMark(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => handle.undoMark!());
  }

  /**
   * Moves the undo and redo stacks of `previous` into this runtime, which replaces it in the same
   * session. Returns `false`, and moves nothing, when this runtime lacks a change that the
   * session authored in `previous`.
   */
  adoptUndoHistory(previous: ArcaRuntime): boolean {
    const handle = this.ensureActive();
    const previousHandle = previous.ensureActive();
    if (typeof handle.adoptUndoHistory !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export adoptUndoHistory(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => handle.adoptUndoHistory!(previousHandle));
  }

  /**
   * Unwinds the session undo stack back to `markId` (`ADR-0029` Item 10), returning every
   * emitted undo change and its combined patches. Refuses with `UndoMarkEvicted` `(23, 1)` or
   * `UndoMarkStale` `(23, 2)` when the mark is no longer valid.
   */
  undoToMark(markId: number | bigint): UndoToMarkResult {
    const handle = this.ensureActive();
    if (typeof handle.undoToMark !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export undoToMark(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => undoToMarkResult(handle.undoToMark!(BigInt(markId))));
  }

  /** Deferred-hash variant of `undoToMark` (`ADR-0029` Item 10). */
  undoToMarkDeferredHash(markId: number | bigint): DeferredUndoToMarkResult {
    const handle = this.ensureActive();
    if (typeof handle.undoToMarkDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export undoToMarkDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      deferredUndoToMarkResult(handle.undoToMarkDeferredHash!(BigInt(markId))),
    );
  }

  /**
   * Ends the current session undo entry (native-abi 1.2 `closeUndoGroup`, RM7a): the next local
   * undoable transaction starts a new entry. A host calls it after a typing pause.
   */
  closeUndoGroup(): void {
    const handle = this.ensureActive();
    invokeWasm(() => handle.closeUndoGroup());
  }

  /**
   * Undoes the newest session undo entry as one local change (native-abi 1.2 `undo`, RM7a), or
   * returns `undefined` when there is nothing to undo.
   */
  undoSession(): CommitResult | undefined {
    const handle = this.ensureActive();
    return invokeWasm(() => {
      const result = handle.undo();
      return result === undefined || result === null ? undefined : commitResult(result);
    });
  }

  /**
   * Deferred-hash variant of `undoSession` (ADR-0020 Amendment 1).
   */
  undoSessionDeferredHash(): DeferredCommitResult | undefined {
    const handle = this.ensureActive();
    if (typeof handle.undoDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export undoDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const result = handle.undoDeferredHash!();
      return result === undefined || result === null
        ? undefined
        : deferredCommitResult(result);
    });
  }

  /**
   * Redoes the newest session redo entry as one local change (native-abi 1.2 `redo`, RM7a), or
   * returns `undefined` when there is nothing to redo.
   */
  redoSession(): CommitResult | undefined {
    const handle = this.ensureActive();
    return invokeWasm(() => {
      const result = handle.redo();
      return result === undefined || result === null ? undefined : commitResult(result);
    });
  }

  /**
   * Deferred-hash variant of `redoSession` (ADR-0020 Amendment 1).
   */
  redoSessionDeferredHash(): DeferredCommitResult | undefined {
    const handle = this.ensureActive();
    if (typeof handle.redoDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export redoDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const result = handle.redoDeferredHash!();
      return result === undefined || result === null
        ? undefined
        : deferredCommitResult(result);
    });
  }

  applyChange(canonicalChange: Uint8Array): ApplyResult {
    const handle = this.ensureActive();
    return invokeWasm(() => applyResult(handle.applyChange(canonicalChange)));
  }

  applyChangeDeferredHash(canonicalChange: Uint8Array): DeferredApplyResult {
    const handle = this.ensureActive();
    if (typeof handle.applyChangeDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export applyChangeDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() =>
      deferredApplyResult(handle.applyChangeDeferredHash!(canonicalChange)),
    );
  }

  /**
   * Applies a batch of canonical changes atomically in a single WASM crossing (`AB7`).
   * Accepts either an array of raw canonical `Change` byte buffers or a pre-encoded
   * canonical CBOR `[* bstr]` payload (`encodeChangeBatchCbor`). Rolls back completely if any
   * change in the batch fails validation.
   */
  applyChanges(changesOrCbor: readonly Uint8Array[] | Uint8Array): ApplyResult {
    const handle = this.ensureActive();
    if (typeof handle.applyChanges !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export applyChanges(); rebuild it with npm run build:wasm",
      );
    }
    const changesCbor =
      changesOrCbor instanceof Uint8Array
        ? changesOrCbor
        : encodeChangeBatchCbor(changesOrCbor);
    return invokeWasm(() => applyResult(handle.applyChanges!(changesCbor)));
  }

  /**
   * Deferred-hash variant of `applyChanges` (ADR-0020 Amendment 1).
   */
  applyChangesDeferredHash(
    changesOrCbor: readonly Uint8Array[] | Uint8Array,
  ): DeferredApplyResult {
    const handle = this.ensureActive();
    if (typeof handle.applyChangesDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export applyChangesDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    const changesCbor =
      changesOrCbor instanceof Uint8Array
        ? changesOrCbor
        : encodeChangeBatchCbor(changesOrCbor);
    return invokeWasm(() =>
      deferredApplyResult(handle.applyChangesDeferredHash!(changesCbor)),
    );
  }

  /** Current ephemeral projection cursor `{ instanceIdHex, revision }` (`AB6`). */
  projectionCursor(): ProjectionCursor {
    const handle = this.ensureActive();
    if (typeof handle.projectionCursor !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export projectionCursor(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => projectionCursorFromHandle(handle.projectionCursor!()));
  }

  /** Captures `{ cursor, artifact }` atomically for full renderer resynchronization (`AB6`). */
  projectionSnapshot(): ProjectedSnapshotResult {
    const handle = this.ensureActive();
    if (typeof handle.projectionSnapshot !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export projectionSnapshot(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const snapHandle = handle.projectionSnapshot!();
      try {
        const cursor = projectionCursorFromHandle(snapHandle.cursor());
        const artifact = snapshotArtifact(snapHandle.artifact());
        return Object.freeze({ cursor, artifact });
      } finally {
        snapHandle.free();
      }
    });
  }

  /**
   * Executes a host command gated on `(expectedInstanceIdHex, expectedRevision)` and returns
   * both `CommitResult` and the revisioned `ProjectionPatchBatch` (`AB6`).
   */
  transactProjectedHostCommand(
    expectedInstanceIdHex: string,
    expectedRevision: number | bigint,
    undoable: boolean,
    commandCbor: Uint8Array,
  ): ProjectedCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.transactProjectedHostCommand !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export transactProjectedHostCommand(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const resHandle = handle.transactProjectedHostCommand!(
        expectedInstanceIdHex,
        BigInt(expectedRevision),
        undoable,
        commandCbor,
      );
      try {
        const commit = commitResult(resHandle.commit());
        const patchBatchBytes = copyBytes(resHandle.patchBatchBytes());
        const patchBatch = decodeProjectionPatchBatch(patchBatchBytes);
        return Object.freeze({
          commit,
          patchBatchBytes,
          patchBatch,
        });
      } finally {
        resHandle.free();
      }
    });
  }

  /**
   * Applies a batch of canonical changes atomically and emits a revisioned
   * `ProjectionPatchBatch` (`AB6`).
   */
  applyChangesProjected(
    changesOrCbor: readonly Uint8Array[] | Uint8Array,
  ): ProjectedApplyResult {
    const handle = this.ensureActive();
    if (typeof handle.applyChangesProjected !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export applyChangesProjected(); rebuild it with npm run build:wasm",
      );
    }
    const changesCbor =
      changesOrCbor instanceof Uint8Array
        ? changesOrCbor
        : encodeChangeBatchCbor(changesOrCbor);
    return invokeWasm(() => {
      const resHandle = handle.applyChangesProjected!(changesCbor);
      try {
        const apply = applyResult(resHandle.apply());
        const patchBatchBytes = copyBytes(resHandle.patchBatchBytes());
        const patchBatch = decodeProjectionPatchBatch(patchBatchBytes);
        return Object.freeze({
          apply,
          patchBatchBytes,
          patchBatch,
        });
      } finally {
        resHandle.free();
      }
    });
  }

  /**
   * Deferred-hash variant of `transactProjectedHostCommand` (ADR-0020 Amendment 1).
   */
  transactProjectedHostCommandDeferredHash(
    expectedInstanceIdHex: string,
    expectedRevision: number | bigint,
    undoable: boolean,
    commandCbor: Uint8Array,
  ): ProjectedDeferredCommitResult {
    const handle = this.ensureActive();
    if (typeof handle.transactProjectedHostCommandDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export transactProjectedHostCommandDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    return invokeWasm(() => {
      const resHandle = handle.transactProjectedHostCommandDeferredHash!(
        expectedInstanceIdHex,
        BigInt(expectedRevision),
        undoable,
        commandCbor,
      );
      try {
        const commit = deferredCommitResult(resHandle.commit());
        const patchBatchBytes = copyBytes(resHandle.patchBatchBytes());
        const patchBatch = decodeProjectionPatchBatch(patchBatchBytes);
        return Object.freeze({
          commit,
          patchBatchBytes,
          patchBatch,
        });
      } finally {
        resHandle.free();
      }
    });
  }

  /**
   * Deferred-hash variant of `applyChangesProjected` (ADR-0020 Amendment 1).
   */
  applyChangesProjectedDeferredHash(
    changesOrCbor: readonly Uint8Array[] | Uint8Array,
  ): ProjectedDeferredApplyResult {
    const handle = this.ensureActive();
    if (typeof handle.applyChangesProjectedDeferredHash !== "function") {
      throw createArcaError(
        "UnsupportedArtifactVersion",
        "the WebAssembly package does not export applyChangesProjectedDeferredHash(); rebuild it with npm run build:wasm",
      );
    }
    const changesCbor =
      changesOrCbor instanceof Uint8Array
        ? changesOrCbor
        : encodeChangeBatchCbor(changesOrCbor);
    return invokeWasm(() => {
      const resHandle = handle.applyChangesProjectedDeferredHash!(changesCbor);
      try {
        const apply = deferredApplyResult(resHandle.apply());
        const patchBatchBytes = copyBytes(resHandle.patchBatchBytes());
        const patchBatch = decodeProjectionPatchBatch(patchBatchBytes);
        return Object.freeze({
          apply,
          patchBatchBytes,
          patchBatch,
        });
      } finally {
        resHandle.free();
      }
    });
  }

  snapshot(): SnapshotArtifact {
    const handle = this.ensureActive();
    return invokeWasm(() => snapshotArtifact(handle.snapshot()));
  }

  stateHashHex(): string {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.stateHashHex());
  }

  /**
   * SHA-256 of the official definition file (ADR-0022 rule R-a), lowercase hex.
   * Sync peers attest it in the ClientHello, and the relay requires an exact match.
   */
  officialRegistrySha256Hex(): string {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.officialRegistrySha256Hex());
  }

  visibleText(textIdHex: string): string {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.visibleText(textIdHex));
  }

  anchorAt(
    textIdHex: string,
    scalarIndex: number,
    association: AnchorAssociation,
  ): Uint8Array {
    const handle = this.ensureActive();
    const validScalarIndex = assertValidScalarIndex(scalarIndex, "scalarIndex");
    return invokeWasm(() =>
      copyBytes(handle.anchorAt(textIdHex, validScalarIndex, association)),
    );
  }

  resolveAnchor(anchorBytes: Uint8Array): number {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.resolveAnchor(anchorBytes));
  }

  resolveCommentRange(commentIdHex: string): ScalarRange {
    const handle = this.ensureActive();
    return invokeWasm(() => scalarRange(handle.resolveCommentRange(commentIdHex)));
  }

  textBlockOrder(): readonly string[] {
    const handle = this.ensureActive();
    return invokeWasm(() => Object.freeze([...handle.textBlockOrder()]));
  }

  tableProjection(viewIdHex: string): TableProjectionSnapshot {
    const handle = this.ensureActive();
    return invokeWasm(() => tableProjection(handle.tableProjection(viewIdHex)));
  }

  chartProjection(viewIdHex: string): ChartProjectionSnapshot {
    const handle = this.ensureActive();
    return invokeWasm(() => chartProjection(handle.chartProjection(viewIdHex)));
  }

  sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
  ): ArcaDocumentSeal {
    const handle = this.ensureActive();
    const sealBytes = invokeWasm(() =>
      copyBytes(handle.seal(successorDocumentIdHex, successorScopeIdHex)),
    );
    return decodeDocumentSeal(sealBytes);
  }

  isSealed(): boolean {
    const handle = this.ensureActive();
    return invokeWasm(() => handle.isSealed());
  }

  sealInfo(): ArcaDocumentSeal | null {
    const handle = this.ensureActive();
    const raw = invokeWasm(() => {
      const bytes = handle.sealInfo();
      return bytes !== undefined ? copyBytes(bytes) : null;
    });
    return raw !== null ? decodeDocumentSeal(raw) : null;
  }

  genesisPredecessorLink(): ArcaPredecessorLink | null {
    const handle = this.ensureActive();
    const raw = invokeWasm(() => {
      const bytes = handle.genesisPredecessorLink();
      return bytes !== undefined ? copyBytes(bytes) : null;
    });
    return raw !== null ? decodePredecessorLink(raw) : null;
  }

  seedSuccessor(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    localActorIdHex: string,
  ): SeededSuccessorRuntimeResult {
    const handle = this.ensureActive();
    return invokeWasm(() => {
      const seeded = handle.seedSuccessor(
        successorDocumentIdHex,
        successorScopeIdHex,
        localActorIdHex,
      );
      try {
        const predecessor = decodePredecessorLink(
          copyBytes(seeded.predecessorBytes()),
        );
        const seedActorIdHex = seeded.seedActorIdHex.toLowerCase();
        const seedChanges: Uint8Array[] = [];
        const count = seeded.seedChangeCount;
        for (let i = 0; i < count; i += 1) {
          const raw = seeded.seedChangeAt(i);
          if (raw !== undefined) {
            seedChanges.push(copyBytes(raw));
          }
        }
        const successorIdMapCbor =
          typeof seeded.successorIdMapCbor === "function"
            ? copyBytes(seeded.successorIdMapCbor())
            : new Uint8Array(0);
        const successorIdMap: ArcaSuccessorIdMap =
          successorIdMapCbor.length > 0
            ? decodeSuccessorIdMap(successorIdMapCbor)
            : Object.freeze({
                version: 1,
                components: new Map<string, string>(),
                texts: new Map<string, string>(),
                comments: new Map<string, string>(),
                seedTextRuns: new Map(),
              });
        const childHandle = seeded.runtime();
        try {
          const runtime = new ArcaRuntime(
            childHandle,
            this.bindings,
            successorDocumentIdHex.toLowerCase(),
            successorScopeIdHex.toLowerCase(),
            localActorIdHex.toLowerCase(),
          );
          return Object.freeze({
            predecessor,
            seedActorIdHex,
            seedChanges: Object.freeze(seedChanges),
            successorIdMapCbor,
            successorIdMap,
            runtime,
          });
        } catch (err) {
          childHandle.free();
          throw err;
        }
      } finally {
        seeded.free();
      }
    });
  }

  planRefusedChangesReapplication(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    refusedChanges: readonly Uint8Array[],
  ): {
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  } {
    const handle = this.ensureActive();
    const changesCbor = encodeCborValue(
      Cbor.array(refusedChanges.map((change) => Cbor.bytes(change))),
    );
    const planBytes = invokeWasm(() =>
      copyBytes(
        handle.planRefusedChangesReapply(
          successorDocumentIdHex,
          successorScopeIdHex,
          changesCbor,
        ),
      ),
    );
    return Object.freeze({
      plan: decodeSuccessorReapplyPlan(planBytes),
      planBytes,
    });
  }

  planRefusedCommandsReapplication(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    refusedCommands: readonly Uint8Array[],
  ): {
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  } {
    const handle = this.ensureActive();
    const commandsCbor = encodeCborValue(
      Cbor.array(refusedCommands.map((cmd) => Cbor.bytes(cmd))),
    );
    const planBytes = invokeWasm(() =>
      copyBytes(
        handle.planRefusedCommandsReapply(
          successorDocumentIdHex,
          successorScopeIdHex,
          commandsCbor,
        ),
      ),
    );
    return Object.freeze({
      plan: decodeSuccessorReapplyPlan(planBytes),
      planBytes,
    });
  }

  applyReapplyPlan(
    planOrBytes: ArcaSuccessorReapplyPlan | Uint8Array,
    options?: {
      readonly undoable?: boolean;
      readonly undoGroup?: string | null;
    },
  ): readonly CommitResult[] {
    const handle = this.ensureActive();
    const planBytes =
      planOrBytes instanceof Uint8Array
        ? planOrBytes
        : encodeSuccessorReapplyPlan(planOrBytes);
    const undoable = options?.undoable ?? true;
    const undoGroup = options?.undoGroup ?? null;
    return invokeWasm(() => {
      const resultHandle = handle.applyReapplyPlan(
        planBytes,
        undoable,
        undoGroup,
      );
      try {
        const commits: CommitResult[] = [];
        const count = resultHandle.commitCount;
        for (let i = 0; i < count; i += 1) {
          const rawCommit = resultHandle.commitAt(i);
          if (rawCommit !== undefined) {
            commits.push(commitResult(rawCommit));
          }
        }
        return Object.freeze(commits);
      } finally {
        resultHandle.free();
      }
    });
  }

  isDisposed(): boolean {
    return this.disposed;
  }

  free(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    liveRuntimeInstances.delete(this);
    invokeWasm(() => {
      this.runtime.free();
    });
  }

  [Symbol.dispose](): void {
    this.free();
  }

  private ensureActive(): WasmRuntimeHandle {
    if (this.disposed || !liveRuntimeInstances.has(this)) {
      throw createArcaError(
        "RuntimeDisposed",
        "ArcaRuntime handle has already been freed and cannot be used",
      );
    }
    return this.runtime;
  }

  private requireCommandConstructor(): WasmCommandConstructor {
    const CommandClass = this.bindings.Command ?? defaultBindings?.Command;
    if (!CommandClass) {
      throw createArcaError(
        "WasmNotInitialized",
        "WebAssembly Command constructor is not registered on the active bindings",
      );
    }
    return CommandClass;
  }

  private requireCommandBatchConstructor(): WasmCommandBatchConstructor {
    const BatchClass =
      this.bindings.CommandBatch ?? defaultBindings?.CommandBatch;
    if (!BatchClass) {
      throw createArcaError(
        "WasmNotInitialized",
        "WebAssembly CommandBatch constructor is not registered on the active bindings",
      );
    }
    return BatchClass;
  }

  private buildWasmCommand(spec: TextCommandSpec): WasmCommandHandle {
    const CommandClass = this.requireCommandConstructor();
    switch (spec.kind) {
      case "insertText": {
        const validScalarIndex = assertValidScalarIndex(
          spec.scalarIndex,
          "scalarIndex",
        );
        return CommandClass.insertText(
          spec.textIdHex,
          validScalarIndex,
          spec.text,
        );
      }
      case "deleteText": {
        const validStart = assertValidScalarIndex(
          spec.startScalar,
          "startScalar",
        );
        const validEnd = assertValidScalarIndex(spec.endScalar, "endScalar");
        return CommandClass.deleteText(spec.textIdHex, validStart, validEnd);
      }
      case "setMark": {
        const validStart = assertValidScalarIndex(
          spec.startScalar,
          "startScalar",
        );
        const validEnd = assertValidScalarIndex(spec.endScalar, "endScalar");
        const markVal = normalizeMarkValue(spec.value);
        switch (markVal.kind) {
          case "bool":
            return CommandClass.setMarkBool(
              spec.textIdHex,
              validStart,
              validEnd,
              spec.key,
              markVal.value,
              spec.boundaryMode,
            );
          case "int":
            return CommandClass.setMarkInt(
              spec.textIdHex,
              validStart,
              validEnd,
              spec.key,
              BigInt(markVal.value),
              spec.boundaryMode,
            );
          case "text":
            return CommandClass.setMarkText(
              spec.textIdHex,
              validStart,
              validEnd,
              spec.key,
              markVal.value,
              spec.boundaryMode,
            );
          case "cbor":
            if (typeof CommandClass.setMark !== "function") {
              throw createArcaError(
                "UnsupportedArtifactVersion",
                "the WebAssembly Command constructor does not export setMark(); rebuild it with npm run build:wasm",
              );
            }
            return CommandClass.setMark(
              spec.textIdHex,
              validStart,
              validEnd,
              spec.key,
              markVal.bytes,
              spec.boundaryMode,
            );
        }
      }
      case "clearMark": {
        const validStart = assertValidScalarIndex(
          spec.startScalar,
          "startScalar",
        );
        const validEnd = assertValidScalarIndex(spec.endScalar, "endScalar");
        return CommandClass.clearMark(
          spec.textIdHex,
          validStart,
          validEnd,
          spec.key,
          spec.boundaryMode,
        );
      }
      case "createTextComment": {
        const validStart = assertValidScalarIndex(
          spec.startScalar,
          "startScalar",
        );
        const validEnd = assertValidScalarIndex(spec.endScalar, "endScalar");
        return CommandClass.createTextComment(
          spec.textIdHex,
          validStart,
          validEnd,
          spec.body,
          spec.createdBy,
          spec.quotedContext ?? null,
        );
      }
    }
  }
}

export class ArcaWebRuntimeHost {
  private initialized = false;

  constructor(private readonly moduleBindings: WasmWebModuleBindings) {}

  isInitialized(): boolean {
    return this.initialized;
  }

  async init(input?: WebInitInput | Promise<WebInitInput>): Promise<void> {
    try {
      if (input === undefined) {
        await this.moduleBindings.default();
      } else {
        await this.moduleBindings.default({ module_or_path: input });
      }
      this.initialized = true;
      runtime_seedBindingsEntropy(this.moduleBindings);
    } catch (error) {
      throw normalizeArcaError(error);
    }
  }

  initSync(module: WebSyncInitInput): void {
    invokeWasm(() => {
      this.moduleBindings.initSync({ module });
      runtime_seedBindingsEntropy(this.moduleBindings);
    });
    this.initialized = true;
  }

  bindings(): WasmRuntimeBindings {
    if (!this.initialized) {
      throw createArcaError(
        "WasmNotInitialized",
        "WebAssembly module has not been initialized; call init() or initSync() first",
      );
    }
    return this.moduleBindings;
  }

  create(ids: RuntimeIds): ArcaRuntime {
    return ArcaRuntime.create(ids, this.bindings());
  }

  fromSnapshot(snapshot: Uint8Array, actorIdHex: string): ArcaRuntime {
    return ArcaRuntime.fromSnapshot(snapshot, actorIdHex, this.bindings());
  }

  abiVersion(): AbiVersionRecord {
    return ArcaRuntime.abiVersion(this.bindings());
  }

  checkAbiVersion(
    expectedMajor: number,
    minimumMinor: number,
  ): AbiVersionRecord {
    return ArcaRuntime.checkAbiVersion(
      expectedMajor,
      minimumMinor,
      this.bindings(),
    );
  }

  abiCapabilities(): AbiCapabilitiesRecord {
    return ArcaRuntime.abiCapabilities(this.bindings());
  }

  validatePatchBatch(
    currentInstanceIdHex: string,
    currentRevision: number | bigint,
    patchBatchCbor: Uint8Array,
  ): PatchBatchValidationResult {
    return ArcaRuntime.validatePatchBatch(
      currentInstanceIdHex,
      currentRevision,
      patchBatchCbor,
      this.bindings(),
    );
  }

  decodeSuccessorIdMap(cborBytes: Uint8Array): ArcaSuccessorIdMap {
    return ArcaRuntime.decodeSuccessorIdMap(cborBytes, this.bindings());
  }
}

type NormalizedMarkValue =
  | MarkValueSpec
  | { readonly kind: "cbor"; readonly bytes: Uint8Array };

function normalizeMarkValue(value: MarkValueInput): NormalizedMarkValue {
  if (typeof value === "boolean") {
    return { kind: "bool", value };
  }
  if (typeof value === "number" || typeof value === "bigint") {
    return { kind: "int", value };
  }
  if (typeof value === "string") {
    return { kind: "text", value };
  }
  if (value === null) {
    return { kind: "cbor", bytes: Uint8Array.of(0xf6) };
  }
  if (value instanceof Uint8Array) {
    return { kind: "cbor", bytes: value };
  }
  if (value.kind === "bool" || value.kind === "int" || value.kind === "text") {
    return value;
  }
  return { kind: "cbor", bytes: encodeCborValue(value) };
}

function projectionCursorFromHandle(
  handle: WasmProjectionCursorHandle,
): ProjectionCursor {
  try {
    return Object.freeze({
      instanceIdHex: handle.instanceIdHex,
      revision: handle.revision,
    });
  } finally {
    handle.free();
  }
}

function normalizeDatasetCellValue(
  value: DatasetCellValueSpec | string | number | bigint,
): DatasetCellValueSpec {
  if (typeof value === "string") {
    return { kind: "text", value };
  }
  if (typeof value === "number" || typeof value === "bigint") {
    return { kind: "int", value };
  }
  return value;
}

function extractPlacement(
  handle: WasmPatchPlacementHandle | undefined,
): PatchPlacement | undefined {
  if (handle === undefined) {
    return undefined;
  }
  try {
    const parentIdHex = handle.parentIdHex;
    const slot = handle.slot;
    return Object.freeze({
      targetKind: handle.targetKind === "Slot" ? "Slot" : "ScopeRoot",
      ...(parentIdHex !== undefined ? { parentIdHex } : {}),
      ...(slot !== undefined ? { slot } : {}),
      index: handle.index,
    }) as PatchPlacement;
  } finally {
    handle.free();
  }
}

function extractPatch(handle: WasmPatchHandle): Patch {
  try {
    const kind = handle.kind as PatchKind;
    const kindTag = handle.kindTag;
    const textIdHex = handle.textIdHex;
    const text = handle.text;
    const commentIdHex = handle.commentIdHex;
    const componentIdHex = handle.componentIdHex;
    let range: Utf16Range | undefined;
    const rawRange = handle.range;
    if (rawRange !== undefined) {
      try {
        range = Object.freeze({
          start: rawRange.start,
          len: rawRange.len,
        });
      } finally {
        rawRange.free();
      }
    }
    const placement = extractPlacement(handle.placement);
    const oldPlacement = extractPlacement(handle.oldPlacement);
    const newState = handle.newState;
    const fieldPaths: PatchFieldPath[] = [];
    const fieldPathCount = handle.fieldPathCount();
    for (let index = 0; index < fieldPathCount; index += 1) {
      const field = handle.fieldPathField(index);
      const key = handle.fieldPathKey(index);
      if (field !== undefined) {
        fieldPaths.push(Object.freeze({ field, ...(key !== undefined ? { key } : {}) }));
      }
    }
    const definitionHashesHex = handle.definitionHashesHex;
    const rawHex = handle.rawHex;
    const targetIdHex = handle.targetIdHex;
    const patch: Patch = {
      kind,
      kindTag,
      ...(textIdHex !== undefined ? { textIdHex } : {}),
      ...(range !== undefined ? { range } : {}),
      ...(text !== undefined ? { text } : {}),
      ...(commentIdHex !== undefined ? { commentIdHex } : {}),
      ...(componentIdHex !== undefined ? { componentIdHex } : {}),
      ...(placement !== undefined ? { placement } : {}),
      ...(oldPlacement !== undefined ? { oldPlacement } : {}),
      ...(newState === "Detached" || newState === "Tombstoned" ? { newState } : {}),
      ...(fieldPaths.length > 0 ? { fieldPaths: Object.freeze(fieldPaths) } : {}),
      ...(definitionHashesHex.length > 0
        ? { definitionHashesHex: Object.freeze([...definitionHashesHex]) }
        : {}),
      ...(rawHex !== undefined ? { rawHex } : {}),
      ...(targetIdHex !== undefined ? { targetIdHex } : {}),
    };
    return Object.freeze(patch);
  } finally {
    handle.free();
  }
}

function extractPatches(result: {
  readonly patchCount?: number;
  patchAt?: (index: number) => WasmPatchHandle | undefined;
}): readonly Patch[] {
  const count = typeof result.patchCount === "number" ? result.patchCount : 0;
  if (count === 0 || typeof result.patchAt !== "function") {
    return Object.freeze([]);
  }
  const patches: Patch[] = [];
  for (let i = 0; i < count; i += 1) {
    const rawPatch = result.patchAt(i);
    if (rawPatch !== undefined) {
      patches.push(extractPatch(rawPatch));
    }
  }
  return Object.freeze(patches);
}

const RUNTIME_CREATED_KINDS = [
  "component",
  "text",
  "comment",
  "rootText",
] as const;

function extractCreatedIdentities(
  result: {
    readonly createdCount?: number;
    createdKindAt?(index: number): number | undefined;
    createdIdHexAt?(index: number): string | undefined;
  },
  createdBytes: Uint8Array,
): readonly CreatedIdentity[] {
  if (
    typeof result.createdCount === "number" &&
    typeof result.createdKindAt === "function" &&
    typeof result.createdIdHexAt === "function"
  ) {
    const count = result.createdCount;
    const created: CreatedIdentity[] = new Array(count);
    let outLen = 0;
    for (let i = 0; i < count; i += 1) {
      const kindTag = result.createdKindAt(i);
      const idHex = result.createdIdHexAt(i);
      if (
        kindTag !== undefined &&
        kindTag >= 0 &&
        kindTag <= 3 &&
        idHex !== undefined
      ) {
        created[outLen] = Object.freeze({
          kind: RUNTIME_CREATED_KINDS[kindTag]!,
          kindTag: kindTag as 0 | 1 | 2 | 3,
          idHex,
        });
        outLen += 1;
      }
    }
    if (outLen !== count) {
      created.length = outLen;
    }
    return Object.freeze(created);
  }
  return decodeCreatedIdentities(createdBytes);
}

function commitResult(result: WasmCommitResultHandle): CommitResult {
  try {
    const patches = extractPatches(result);
    const patchesBytes =
      typeof result.patchesBytes === "function"
        ? copyBytes(result.patchesBytes())
        : new Uint8Array(0);
    const patchFormatVersion =
      typeof result.patchFormatVersion === "number"
        ? result.patchFormatVersion
        : 1;
    const createdBytes = copyBytes(result.createdBytes());
    const created = extractCreatedIdentities(result, createdBytes);
    return {
      changeIdHex: result.changeIdHex,
      stateHashHex: result.stateHashHex,
      outboundChange: copyBytes(result.outboundChange()),
      patchFormatVersion,
      patchesBytes,
      patches,
      createdBytes,
      created,
    };
  } finally {
    result.free();
  }
}

function applyResult(result: WasmApplyResultHandle): ApplyResult {
  try {
    const patches = extractPatches(result);
    const patchesBytes =
      typeof result.patchesBytes === "function"
        ? copyBytes(result.patchesBytes())
        : new Uint8Array(0);
    const patchFormatVersion =
      typeof result.patchFormatVersion === "number"
        ? result.patchFormatVersion
        : 1;
    return {
      acceptedChanges: result.acceptedChanges,
      pendingChanges: result.pendingChanges,
      stateHashHex: result.stateHashHex,
      patchFormatVersion,
      patchesBytes,
      patches,
    };
  } finally {
    result.free();
  }
}

function deferredCommitResult(
  result: WasmDeferredCommitResultHandle,
): DeferredCommitResult {
  try {
    const patches = extractPatches(result);
    const patchesBytes =
      typeof result.patchesBytes === "function"
        ? copyBytes(result.patchesBytes())
        : new Uint8Array(0);
    const patchFormatVersion =
      typeof result.patchFormatVersion === "number"
        ? result.patchFormatVersion
        : 1;
    const createdBytes = copyBytes(result.createdBytes());
    const created = extractCreatedIdentities(result, createdBytes);
    return {
      changeIdHex: result.changeIdHex,
      outboundChange: copyBytes(result.outboundChange()),
      patchFormatVersion,
      patchesBytes,
      patches,
      createdBytes,
      created,
    };
  } finally {
    result.free();
  }
}

function deferredApplyResult(
  result: WasmDeferredApplyResultHandle,
): DeferredApplyResult {
  try {
    const patches = extractPatches(result);
    const patchesBytes =
      typeof result.patchesBytes === "function"
        ? copyBytes(result.patchesBytes())
        : new Uint8Array(0);
    const patchFormatVersion =
      typeof result.patchFormatVersion === "number"
        ? result.patchFormatVersion
        : 1;
    return {
      acceptedChanges: result.acceptedChanges,
      pendingChanges: result.pendingChanges,
      patchFormatVersion,
      patchesBytes,
      patches,
    };
  } finally {
    result.free();
  }
}

const COMPONENT_COMMAND_KINDS: ReadonlySet<string> = new Set([
  "createParagraph",
  "createHeading",
  "createDataset",
  "setDatasetCell",
  "createTableView",
  "createChartView",
  "createRootText",
  "insertInline",
]);

function isComponentCommand(spec: RuntimeCommandSpec): spec is ComponentCommandSpec {
  return COMPONENT_COMMAND_KINDS.has(spec.kind);
}

function concatCborLists(first: Uint8Array, second: Uint8Array): Uint8Array {
  const left = decodeCborRoot(first);
  const right = decodeCborRoot(second);
  if (left.kind !== "array" || right.kind !== "array") {
    throw createArcaError("Structural", "a patch list and a created list are arrays");
  }
  return encodeCborValue(Cbor.array([...left.value, ...right.value]));
}

/** The result of two steps that one component command ran: patches and identities in order. */
function mergeCommandResults(first: CommandResult, second: CommandResult): CommandResult {
  return {
    patchFormatVersion: first.patchFormatVersion,
    patchesBytes: concatCborLists(first.patchesBytes, second.patchesBytes),
    patches: [...first.patches, ...second.patches],
    createdBytes: concatCborLists(first.createdBytes, second.createdBytes),
    created: [...first.created, ...second.created],
  };
}

function commandResult(result: WasmCommandResultHandle): CommandResult {
  try {
    const createdBytes = copyBytes(result.createdBytes());
    const created = extractCreatedIdentities(result, createdBytes);
    return {
      patchFormatVersion: result.patchFormatVersion,
      patchesBytes: copyBytes(result.patchesBytes()),
      patches: extractPatches(result),
      createdBytes,
      created,
    };
  } finally {
    result.free();
  }
}

function scalarRange(handle: WasmScalarRangeHandle): ScalarRange {
  try {
    return Object.freeze({
      startScalar: handle.startScalar,
      endScalar: handle.endScalar,
    });
  } finally {
    handle.free();
  }
}

function tableProjection(
  handle: WasmTableProjectionHandle,
): TableProjectionSnapshot {
  try {
    const fields: DatasetFieldSpec[] = [];
    for (let i = 0; i < handle.fieldCount; i += 1) {
      const fieldId = handle.fieldIdAt(i);
      const fieldType = handle.fieldTypeAt(i) as DatasetFieldTypeName | undefined;
      if (fieldId !== undefined && fieldType !== undefined) {
        fields.push(Object.freeze({ fieldId, fieldType }));
      }
    }
    const rows: TableRowProjection[] = [];
    for (let r = 0; r < handle.rowCount; r += 1) {
      const rowId = handle.rowIdAt(r) ?? "";
      const cellCount = handle.cellCountAt(r);
      const cells: TableCellProjection[] = [];
      for (let c = 0; c < cellCount; c += 1) {
        const fieldId = handle.cellFieldIdAt(r, c) ?? "";
        const kind = (handle.cellKindAt(r, c) ?? "Null") as
          | "Null"
          | "Text"
          | "Int";
        let value: string | number | null = null;
        if (kind === "Text") {
          value = handle.cellTextAt(r, c) ?? null;
        } else if (kind === "Int") {
          const intVal = handle.cellIntAt(r, c);
          value = intVal !== undefined ? Number(intVal) : null;
        }
        cells.push(Object.freeze({ fieldId, kind, value }));
      }
      rows.push(Object.freeze({ rowId, cells: Object.freeze(cells) }));
    }
    return Object.freeze({
      componentIdHex: handle.componentIdHex,
      datasetIdHex: handle.datasetIdHex,
      fields: Object.freeze(fields),
      rows: Object.freeze(rows),
      projectionBytes: copyBytes(handle.projectionBytes()),
    });
  } finally {
    handle.free();
  }
}

function chartProjection(
  handle: WasmChartProjectionHandle,
): ChartProjectionSnapshot {
  try {
    const points: ChartPointProjection[] = [];
    for (let i = 0; i < handle.pointCount; i += 1) {
      const rowId = handle.pointRowIdAt(i) ?? "";
      const label = handle.pointLabelAt(i) ?? "";
      const value = Number(handle.pointValueAt(i) ?? 0n);
      points.push(Object.freeze({ rowId, label, value }));
    }
    return Object.freeze({
      componentIdHex: handle.componentIdHex,
      datasetIdHex: handle.datasetIdHex,
      labelFieldId: handle.labelFieldId,
      valueFieldId: handle.valueFieldId,
      points: Object.freeze(points),
      projectionBytes: copyBytes(handle.projectionBytes()),
    });
  } finally {
    handle.free();
  }
}

function extractBudgetMetric(handle: WasmBudgetMetricHandle): BudgetMetricSnapshot {
  try {
    return Object.freeze({
      kind: handle.kind,
      used: handle.used,
      limit: handle.limit,
      exact: handle.exact,
      basisPoints: handle.basisPoints,
      warning: handle.warning ?? null,
      tier: handle.tier,
    });
  } finally {
    handle.free();
  }
}

function extractBudgetReport(handle: WasmBudgetReportHandle): BudgetReportSnapshot {
  try {
    const metrics: BudgetMetricSnapshot[] = [];
    for (let i = 0; i < handle.metricCount; i += 1) {
      const m = handle.metricAt(i);
      if (m !== undefined) {
        metrics.push(extractBudgetMetric(m));
      }
    }
    const warnings: BudgetMetricSnapshot[] = [];
    for (let i = 0; i < handle.warningCount; i += 1) {
      const w = handle.warningAt(i);
      if (w !== undefined) {
        warnings.push(extractBudgetMetric(w));
      }
    }
    return Object.freeze({
      metrics: Object.freeze(metrics),
      warnings: Object.freeze(warnings),
      hasWarnings: handle.hasWarnings,
      hasCritical: handle.hasCritical,
      exact: metrics.length > 0 && metrics.every((m) => m.exact),
    });
  } finally {
    handle.free();
  }
}

function undoToMarkResult(result: WasmUndoToMarkResultHandle): UndoToMarkResult {
  try {
    const changeIdsHex: string[] = [];
    const outboundChanges: Uint8Array[] = [];
    for (let i = 0; i < result.changeCount; i += 1) {
      const id = result.changeIdHexAt(i);
      const raw = result.outboundChangeAt(i);
      if (id !== undefined) {
        changeIdsHex.push(id);
      }
      if (raw !== undefined) {
        outboundChanges.push(copyBytes(raw));
      }
    }
    const patches = extractPatches(result);
    const patchesBytes = copyBytes(result.patchesBytes());
    return Object.freeze({
      markId: result.markId,
      undoDepth: result.undoDepth,
      redoDepth: result.redoDepth,
      canUndo: result.canUndo,
      canRedo: result.canRedo,
      changeIdsHex: Object.freeze(changeIdsHex),
      outboundChanges: Object.freeze(outboundChanges),
      stateHashHex: result.stateHashHex,
      patchesBytes,
      patches,
    });
  } finally {
    result.free();
  }
}

function deferredUndoToMarkResult(
  result: WasmDeferredUndoToMarkResultHandle,
): DeferredUndoToMarkResult {
  try {
    const changeIdsHex: string[] = [];
    const outboundChanges: Uint8Array[] = [];
    for (let i = 0; i < result.changeCount; i += 1) {
      const id = result.changeIdHexAt(i);
      const raw = result.outboundChangeAt(i);
      if (id !== undefined) {
        changeIdsHex.push(id);
      }
      if (raw !== undefined) {
        outboundChanges.push(copyBytes(raw));
      }
    }
    const patches = extractPatches(result);
    const patchesBytes = copyBytes(result.patchesBytes());
    return Object.freeze({
      markId: result.markId,
      undoDepth: result.undoDepth,
      redoDepth: result.redoDepth,
      canUndo: result.canUndo,
      canRedo: result.canRedo,
      changeIdsHex: Object.freeze(changeIdsHex),
      outboundChanges: Object.freeze(outboundChanges),
      patchesBytes,
      patches,
    });
  } finally {
    result.free();
  }
}

function chunkedCommitResult(
  result: WasmChunkedCommitResultHandle,
): ChunkedCommitResult {
  try {
    const changeIdsHex: string[] = [];
    const outboundChanges: Uint8Array[] = [];
    for (let i = 0; i < result.changeCount; i += 1) {
      const id = result.changeIdHexAt(i);
      const raw = result.outboundChangeAt(i);
      if (id !== undefined) {
        changeIdsHex.push(id);
      }
      if (raw !== undefined) {
        outboundChanges.push(copyBytes(raw));
      }
    }
    const patches = extractPatches(result);
    const patchesBytes = copyBytes(result.patchesBytes());
    const createdBytes = copyBytes(result.createdBytes());
    const created = extractCreatedIdentities(result, createdBytes);
    return Object.freeze({
      groupIdHex: result.groupIdHex,
      changeIdsHex: Object.freeze(changeIdsHex),
      outboundChanges: Object.freeze(outboundChanges),
      stateHashHex: result.stateHashHex,
      patchFormatVersion: result.patchFormatVersion,
      patchesBytes,
      patches,
      createdBytes,
      created,
    });
  } finally {
    result.free();
  }
}

function deferredChunkedCommitResult(
  result: WasmDeferredChunkedCommitResultHandle,
): DeferredChunkedCommitResult {
  try {
    const changeIdsHex: string[] = [];
    const outboundChanges: Uint8Array[] = [];
    for (let i = 0; i < result.changeCount; i += 1) {
      const id = result.changeIdHexAt(i);
      const raw = result.outboundChangeAt(i);
      if (id !== undefined) {
        changeIdsHex.push(id);
      }
      if (raw !== undefined) {
        outboundChanges.push(copyBytes(raw));
      }
    }
    const patches = extractPatches(result);
    const patchesBytes = copyBytes(result.patchesBytes());
    const createdBytes = copyBytes(result.createdBytes());
    const created = extractCreatedIdentities(result, createdBytes);
    return Object.freeze({
      groupIdHex: result.groupIdHex,
      changeIdsHex: Object.freeze(changeIdsHex),
      outboundChanges: Object.freeze(outboundChanges),
      patchFormatVersion: result.patchFormatVersion,
      patchesBytes,
      patches,
      createdBytes,
      created,
    });
  } finally {
    result.free();
  }
}

function snapshotArtifact(artifact: WasmSnapshotArtifactHandle): SnapshotArtifact {
  try {
    return {
      snapshotFormatVersion: artifact.snapshotFormatVersion,
      canonicalStateEpoch: artifact.canonicalStateEpoch,
      snapshotBlobBytes: copyBytes(artifact.snapshotBlobBytes()),
      snapshotBlobHashHex: artifact.snapshotBlobHashHex,
      canonicalStateBytes: copyBytes(artifact.canonicalStateBytes()),
      kernelStateHashHex: artifact.kernelStateHashHex,
    };
  } finally {
    artifact.free();
  }
}

function copyBytes(bytes: Uint8Array): Uint8Array {
  return new Uint8Array(bytes);
}
