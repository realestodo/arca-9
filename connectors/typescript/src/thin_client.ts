import { recordPeerPresence } from "./presence";
export {
  ArcaPresenceController,
  decodePresenceBody,
  encodePresenceBody,
  type ArcaEmbeddedPresenceSource,
  type ArcaPresenceBody,
  type ArcaPresenceAnchors,
  type ArcaPresencePeer,
  type ArcaPresenceProfile,
  type ArcaPresenceSelection,
  type ArcaPresenceSnapshot,
} from "./presence";
import {
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  type CborValue,
} from "./cbor_codec";
import {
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
  type AnchorAssociation,
  type ArcaError,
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
  wasStableConnection,
} from "./core_types";
import {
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
  type ArcaAtomicGroupExtension,
  type BlockRef,
  type CommentStatus,
  type ComponentDefinitionKey,
  type ComponentLifecycleExpected,
  type ComponentReferenceSpec,
  type CreatedIdentity,
  type FieldValueSpec,
  type HostCommand,
  type HostPrecondition,
  type HostStepCommand,
  type InlineKind,
  type MarkCatalogKey,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type ProtectedAction,
  type ProtectedDefinitionRule,
  type ProtectedDefinitionRuleInput,
  type RegistryKey,
  type ScopePolicyFieldEqualsInput,
  type ScopePolicyV1,
  type ScopePolicyV1Input,
  type ScopeRootLeading,
  type ScopeRootLeadingEntry,
  type ScopeRootLeadingEntryInput,
  type ScopeRootLeadingInput,
  type ScopeRootPolicy,
  type ScopeRootPolicyInput,
  type SnapshotCoverage,
  type SnapshotMetadata,
  type TextPolicyOverride,
  type TextPolicyOverrideInput,
} from "./host_command";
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
import {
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
  type BudgetDimensionView,
  type BudgetReportView,
  type BudgetTierName,
  type CommentMessageView,
  type CommentView,
  type ComponentLifecycleView,
  type ComponentView,
  type DocumentReadOptions,
  type DocumentView,
  type EffectiveRegistryEntryView,
  type FieldView,
  type InlineView,
  type MarkRangeView,
  type OperationIdView,
  type PlacementConflictReason,
  type PlacementDiagnosticView,
  type ReadQuery,
  type ReadQuerySingle,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type ScopePolicyEntry,
  type ScopePolicyState,
  type ScopePolicyView,
  type SlotView,
  type SubtreeReadOptions,
  type SubtreeView,
  type TextView,
} from "./read_surface";
import {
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
  type ArcaDocumentSeal,
  type ArcaDocumentSealedDiagnostic,
  type ArcaPredecessorLink,
  type ArcaReapplyBlockRef,
  type ArcaReapplyFieldKey,
  type ArcaReapplyIdRef,
  type ArcaReapplyPlacementTarget,
  type ArcaReapplyReference,
  type ArcaReapplySkipReason,
  type ArcaReapplySkippedItem,
  type ArcaReapplyStep,
  type ArcaReapplyTextPos,
  type ArcaReapplyTextSpan,
  type ArcaScopeLineage,
  type ArcaSeedTextRunSpan,
  type ArcaSuccessorIdMap,
  type ArcaSuccessorReapplyPlan,
} from "./reapply_plan";
import {
  ArcaArtifactKind,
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
  isStateProfileIdentifier,
  isTransientNackCode,
  parsePreconditionFailedDiagnostic,
  parseRoomLeaseHeldDiagnostic,
  validateArcaRoomTicketPermissions,
  validateServerHello,
  type ArcaActorMaxEntry,
  type ArcaCatchUpMode,
  type ArcaChangeAttribution,
  type ArcaCheckpointDeleteResult,
  type ArcaCheckpointMetadata,
  type ArcaCheckpointRequest,
  type ArcaCheckpointResponse,
  type ArcaCommandRequest,
  type ArcaFeedBatch,
  type ArcaFeedCursorExpired,
  type ArcaFeedEntry,
  type ArcaFeedMode,
  type ArcaFeedSubscribeOptions,
  type ArcaFeedSubscribeResult,
  type ArcaMultiFeedBatch,
  type ArcaMultiFeedCursorExpired,
  type ArcaMultiFeedEvent,
  type ArcaPlanReapplyRequest,
  type ArcaPreconditionFailureDetail,
  type ArcaPurgeMode,
  type ArcaReadOutcome,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRetryScheduler,
  type ArcaRoomTicketClaims,
  type ArcaRoomTicketPermission,
  type ArcaRoomTicketProvider,
  type ArcaSealFromCheckpointOptions,
  type ArcaSealPreconditions,
  type ArcaThinActorMode,
  type ArcaTicketAttribution,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
} from "./wire_frames";

export {
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  type CborValue,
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
  type AnchorAssociation,
  type ArcaError,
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
  type ArcaAtomicGroupExtension,
  type BlockRef,
  type CommentStatus,
  type ComponentDefinitionKey,
  type ComponentLifecycleExpected,
  type ComponentReferenceSpec,
  type CreatedIdentity,
  type FieldValueSpec,
  type HostCommand,
  type HostPrecondition,
  type HostStepCommand,
  type InlineKind,
  type MarkCatalogKey,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type ProtectedAction,
  type ProtectedDefinitionRule,
  type ProtectedDefinitionRuleInput,
  type RegistryKey,
  type ScopePolicyFieldEqualsInput,
  type ScopePolicyV1,
  type ScopePolicyV1Input,
  type ScopeRootLeading,
  type ScopeRootLeadingEntry,
  type ScopeRootLeadingEntryInput,
  type ScopeRootLeadingInput,
  type ScopeRootPolicy,
  type ScopeRootPolicyInput,
  type SnapshotCoverage,
  type SnapshotMetadata,
  type TextPolicyOverride,
  type TextPolicyOverrideInput,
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
  type BudgetDimensionView,
  type BudgetReportView,
  type BudgetTierName,
  type CommentMessageView,
  type CommentView,
  type ComponentLifecycleView,
  type ComponentView,
  type DocumentReadOptions,
  type DocumentView,
  type EffectiveRegistryEntryView,
  type FieldView,
  type InlineView,
  type MarkRangeView,
  type OperationIdView,
  type PlacementConflictReason,
  type PlacementDiagnosticView,
  type ReadQuery,
  type ReadQuerySingle,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type ScopePolicyEntry,
  type ScopePolicyState,
  type ScopePolicyView,
  type SlotView,
  type SubtreeReadOptions,
  type SubtreeView,
  type TextView,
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
  type ArcaDocumentSeal,
  type ArcaDocumentSealedDiagnostic,
  type ArcaPredecessorLink,
  type ArcaReapplyBlockRef,
  type ArcaReapplyFieldKey,
  type ArcaReapplyIdRef,
  type ArcaReapplyPlacementTarget,
  type ArcaReapplyReference,
  type ArcaReapplySkipReason,
  type ArcaReapplySkippedItem,
  type ArcaReapplyStep,
  type ArcaReapplyTextPos,
  type ArcaReapplyTextSpan,
  type ArcaScopeLineage,
  type ArcaSeedTextRunSpan,
  type ArcaSuccessorIdMap,
  type ArcaSuccessorReapplyPlan,
  ArcaArtifactKind,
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
  isStateProfileIdentifier,
  isTransientNackCode,
  parsePreconditionFailedDiagnostic,
  parseRoomLeaseHeldDiagnostic,
  validateArcaRoomTicketPermissions,
  validateServerHello,
  type ArcaActorMaxEntry,
  type ArcaCatchUpMode,
  type ArcaChangeAttribution,
  type ArcaCheckpointDeleteResult,
  type ArcaCheckpointMetadata,
  type ArcaCheckpointRequest,
  type ArcaCheckpointResponse,
  type ArcaCommandRequest,
  type ArcaFeedBatch,
  type ArcaFeedCursorExpired,
  type ArcaFeedEntry,
  type ArcaFeedMode,
  type ArcaFeedSubscribeOptions,
  type ArcaFeedSubscribeResult,
  type ArcaMultiFeedBatch,
  type ArcaMultiFeedCursorExpired,
  type ArcaMultiFeedEvent,
  type ArcaPlanReapplyRequest,
  type ArcaPreconditionFailureDetail,
  type ArcaPurgeMode,
  type ArcaReadOutcome,
  type ArcaReadRequest,
  type ArcaRelayConnectionStatus,
  type ArcaRelayNackError,
  type ArcaRetryScheduler,
  type ArcaRoomTicketClaims,
  type ArcaRoomTicketPermission,
  type ArcaRoomTicketProvider,
  type ArcaSealFromCheckpointOptions,
  type ArcaSealPreconditions,
  type ArcaThinActorMode,
  type ArcaTicketAttribution,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketFactory,
  type WebSocketLike,
  type WebSocketMessageEventLike,
};

export {
  ArcaMultiFeedClient,
  type ArcaMultiFeedClientOptions,
  type ArcaMultiFeedClientSnapshot,
  type ArcaMultiFeedConnectOptions,
  type ArcaMultiFeedSilentEvent,
  type ArcaMultiFeedSubscribeOptions,
  type ArcaMultiFeedSubscribeResult,
} from "./multi_feed_client";

const DEFAULT_THIN_RECONNECT_BASE_DELAY_MS = 100;
const DEFAULT_THIN_RECONNECT_MAX_DELAY_MS = 5000;
const DEFAULT_THIN_MAX_RECONNECT_ATTEMPTS = Number.POSITIVE_INFINITY;
const DEFAULT_THIN_MAX_TOKEN_REFRESH_ATTEMPTS = 3;
const DEFAULT_THIN_LEASE_RETRY_DEADLINE_MS = 30_000;
const DEFAULT_THIN_PING_TIMEOUT_MS = 5000;
const MAX_TRACKED_SETTLED_BULK_REQUESTS = 256;

const TERMINAL_THIN_RECONNECT_ERROR_CODES: ReadonlySet<string> = new Set([
  "Forbidden",
  "PermissionDenied",
  "PolicyRefused",
  "DocumentSealed",
  "InvalidRoomTicket",
  "UnsupportedVersion",
  "UnsupportedStateProfile",
  "RegistryMismatch",
  "InvalidFrame",
  "InvalidCbor",
  "DocumentScopeMismatch",
  "SessionMismatch",
  "SlowConsumer",
  "LimitExceeded",
  "Unauthorized",
  "UnexpectedFrame",
  "ProtocolError",
]);

function defaultThinRetryScheduler(retry: () => void, delayMs: number): () => void {
  const handle = setTimeout(retry, delayMs);
  return () => clearTimeout(handle);
}

function normalizeThinDelayMs(value: number | undefined, fallback: number): number {
  if (value === undefined || !Number.isFinite(value) || value < 0) {
    return fallback;
  }
  return value;
}

function normalizeThinMaxReconnectAttempts(
  value: number | undefined,
  fallback: number,
): number {
  if (value === undefined) {
    return fallback;
  }
  if (value === Number.POSITIVE_INFINITY) {
    return Number.POSITIVE_INFINITY;
  }
  if (!Number.isFinite(value) || value < 0) {
    return fallback;
  }
  return Math.trunc(value);
}

function normalizeThinMaxTokenRefreshAttempts(
  value: number | undefined,
  fallback: number,
): number {
  if (value === undefined || !Number.isFinite(value) || value < 0) {
    return fallback;
  }
  return Math.trunc(value);
}

export interface ArcaThinRefreshOptions {
  /** Optional replacement JWT room ticket (static string or sync/async provider). */
  readonly ticket?: ArcaRoomTicketProvider;
}

export interface ArcaThinSilentEvent {
  readonly silentForMs: number;
  readonly lastInboundFrameAtMs: number;
}

export interface ArcaThinDocumentWithCursor {
  readonly view: DocumentView;
  readonly stateHashHex: string;
  readonly ingestCursor?: number;
  readonly logIdHex?: string;
  readonly globalFeedCursor?: number;
}

export interface ArcaThinConnectOptions {
  /** Optional per-connect JWT room ticket override (static string or sync/async provider). */
  readonly ticket?: ArcaRoomTicketProvider;
  /** Optional stable device identifier (`1..=128` UTF-8 bytes) for per-device actor reuse (`ADR-0029` Addition C). */
  readonly deviceId?: string;
  /** Optional thin-session actor mode (`"session"` default or `"service-writer"`, `ADR-0029` Q(a)). */
  readonly actorMode?: ArcaThinActorMode;
  /** Optional per-connect override enabling automatic exponential-backoff reconnection (default: false). */
  readonly autoReconnect?: boolean;
  /** Base backoff delay in ms for automatic reconnection (default: 100). */
  readonly reconnectBaseDelayMs?: number;
  /** Maximum backoff delay in ms for automatic reconnection (default: 5000). */
  readonly reconnectMaxDelayMs?: number;
  /** Maximum consecutive reconnect attempts before transitioning to `"failed"` (default: Infinity). */
  readonly maxReconnectAttempts?: number;
  /** Maximum consecutive `TokenExpired` refreshes without a connection that lasts 10 s, when `ticket` is a function (default: 3). */
  readonly maxTokenRefreshAttempts?: number;
  /** Schedules reconnect backoff delays; defaults to `setTimeout`. */
  readonly retryScheduler?: ArcaRetryScheduler;
  /**
   * Maximum time in ms to automatically retry initial `connect()` when the relay answers
   * `BlockingCapacityExhausted` with `reason=room_lease_held; retry_after_ms=...` (`0.1.0-alpha.5` Item 2).
   * Defaults to `30_000` ms (pass `0` to disable automatic room-lease retry).
   */
  readonly roomLeaseRetryDeadlineMs?: number;
  /** Optional periodic Ping interval in ms (`0.1.0-alpha.5` Item 7). */
  readonly heartbeatIntervalMs?: number;
  /** Optional silence threshold in ms firing `onConnectionSilent` (`0.1.0-alpha.5` Item 7). */
  readonly silentTimeoutMs?: number;
  /** Invoked when no inbound frame arrives for `silentTimeoutMs` (`0.1.0-alpha.5` Item 7). */
  readonly onConnectionSilent?: (event: ArcaThinSilentEvent) => void;
}

export interface ArcaThinClientOptions {
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly webSocketFactory?: WebSocketFactory;
  /** Optional JWT room ticket (static string or sync/async provider called on each connect/reconnect). */
  readonly ticket?: ArcaRoomTicketProvider;
  /** Optional stable device identifier (`1..=128` UTF-8 bytes) for per-device actor reuse (`ADR-0029` Addition C). */
  readonly deviceId?: string;
  /** Optional thin-session actor mode (`"session"` default or `"service-writer"`, `ADR-0029` Q(a)). */
  readonly actorMode?: ArcaThinActorMode;
  readonly maxFrameBytes?: number;
  readonly presence?: boolean;
  /** Automatically reconnect with exponential backoff on unexpected socket drops (default: false). */
  readonly autoReconnect?: boolean;
  /** Base backoff delay in ms for automatic reconnection (default: 100). */
  readonly reconnectBaseDelayMs?: number;
  /** Maximum backoff delay in ms for automatic reconnection (default: 5000). */
  readonly reconnectMaxDelayMs?: number;
  /** Maximum consecutive reconnect attempts before transitioning to `"failed"` (default: Infinity). */
  readonly maxReconnectAttempts?: number;
  /** Maximum consecutive `TokenExpired` refreshes without a connection that lasts 10 s, when `ticket` is a function (default: 3). */
  readonly maxTokenRefreshAttempts?: number;
  /** Schedules reconnect backoff delays; defaults to `setTimeout`. */
  readonly retryScheduler?: ArcaRetryScheduler;
  /** Optional initial connect retry budget in ms on `reason=room_lease_held;` (`0.1.0-alpha.5` Item 2). */
  readonly roomLeaseRetryDeadlineMs?: number;
  /** Optional periodic Ping interval in ms (`0.1.0-alpha.5` Item 7). */
  readonly heartbeatIntervalMs?: number;
  /** Optional silence threshold in ms firing `onConnectionSilent` (`0.1.0-alpha.5` Item 7). */
  readonly silentTimeoutMs?: number;
  /** Invoked when no inbound frame arrives for `silentTimeoutMs` (`0.1.0-alpha.5` Item 7). */
  readonly onConnectionSilent?: (event: ArcaThinSilentEvent) => void;
}

export interface ArcaThinClientSnapshot {
  readonly status: ArcaRelayConnectionStatus;
  readonly actorIdHex: string | null;
  readonly sessionIdHex: string | null;
  /**
   * Effective `ActorId` (lowercase 32-hex / 16 bytes) that stamps changes authored by this thin
   * client while connected: `deriveServiceWriterActorId(documentIdHex, scopeIdHex)` when
   * `actorMode === "service-writer"`, or `actorIdHex` (`sessionIdHex`) in `"session"` mode;
   * `null` while disconnected (`ADR-0029` Q(a) / §5.2).
   */
  readonly writerActorIdHex: string | null;
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly stateHashHex: string | null;
  readonly registryKeys: readonly RegistryKey[];
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly inFlightRequestCount: number;
  readonly peerPresence: Readonly<Record<string, Uint8Array>>;
  readonly lastError: string | null;
  readonly lineage: ArcaScopeLineage | null;
  readonly refusedCommands: readonly Uint8Array[];
  readonly reconnectCount: number;
  readonly isReconnecting: boolean;
  readonly reconnectAttempt: number;
  /** Epoch ms timestamp of the most recent inbound wire frame, or `null` if none yet (`0.1.0-alpha.5` Item 7). */
  readonly lastInboundFrameAtMs: number | null;
}

export interface ArcaThinCommandOptions {
  readonly undoable?: boolean;
  readonly undoGroup?: string | null;
}

export interface ArcaThinCommandOutcome {
  readonly changeIdHex: string | null;
  readonly stateHashHex: string;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  readonly createdBytes: Uint8Array;
  readonly created: readonly CreatedIdentity[];
  readonly canUndo: boolean;
  readonly canRedo: boolean;
}

export type ArcaThinReadOutcome = ArcaReadOutcome;

export interface ArcaThinUndoMarkOutcome {
  readonly markId: bigint;
  readonly undoDepth: number;
  readonly redoDepth: number;
  readonly changeIdsHex: readonly string[];
  readonly stateHashHex: string;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
  readonly canUndo: boolean;
  readonly canRedo: boolean;
}

export interface ArcaSuccessorIdMapOutcome {
  readonly sealedStateHashHex: string;
  readonly successorDocumentIdHex: string | null;
  readonly successorScopeIdHex: string | null;
  readonly mapBytes: Uint8Array;
  readonly successorIdMap: ArcaSuccessorIdMap;
}

export interface ArcaThinBulkCommandOptions extends ArcaThinCommandOptions {
  /** Optional maximum payload slice per `BulkCommandChunk` (clamped below negotiated frame limit). */
  readonly chunkBytes?: number;
}

export type ArcaThinPatchEventSource = "local" | "undo" | "redo" | "remote";

export interface ArcaThinPatchEvent {
  readonly source: ArcaThinPatchEventSource;
  readonly originActorIdHex: string;
  readonly changeIdsHex: readonly string[];
  readonly stateHashHex: string;
  readonly patchesBytes: Uint8Array;
  readonly patches: readonly Patch[];
}

interface ThinActiveReadStream {
  readonly stateHashHex: string;
  readonly totalBytes: number;
  readonly viewSha256Hex: string;
  readonly ingestCursor?: number;
  readonly logIdHex?: string;
  readonly globalFeedCursor?: number;
  readonly buffer: Uint8Array;
  receivedBytes: number;
}

interface ThinActiveFeedSubscription {
  readonly subscribeRequestId: number;
  readonly onBatch: (batch: ArcaFeedBatch) => void;
  readonly onCursorExpired?: (expired: ArcaFeedCursorExpired) => void;
  readonly onLineage?: (lineage: ArcaScopeLineage) => void;
  caughtUp: boolean;
}

type ThinPendingRequest =
  | {
      readonly kind: "command";
      readonly commandSource: "local" | "undo" | "redo" | "closeUndoGroup";
      readonly refusedCommandCandidate: Uint8Array | null;
      readonly pipelinedFrames?: number;
      readonly resolve: (outcome: ArcaThinCommandOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "undoMark";
      readonly commandSource: "createUndoMark" | "undoToMark";
      readonly resolve: (outcome: ArcaThinUndoMarkOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "read";
      readonly isRegistryKeys: boolean;
      readonly preserveStateHash: boolean;
      readonly resolve: (outcome: ArcaThinReadOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "lineage";
      readonly resolve: (lineage: ArcaScopeLineage) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "successorIdMap";
      readonly resolve: (outcome: ArcaSuccessorIdMapOutcome) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "planReapply";
      readonly resolve: (result: {
        readonly plan: ArcaSuccessorReapplyPlan;
        readonly planBytes: Uint8Array;
      }) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "feedSubscribe";
      readonly subscription: ThinActiveFeedSubscription;
      readonly resolve: (result: ArcaFeedSubscribeResult) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "feedUnsubscribe";
      readonly unsubscribeRequestId: number;
      readonly resolve: () => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "checkpointCreate";
      readonly resolve: (checkpoint: ArcaCheckpointMetadata) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "checkpointList";
      readonly resolve: (checkpoints: ArcaCheckpointMetadata[]) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "checkpointDelete";
      readonly resolve: (result: ArcaCheckpointDeleteResult) => void;
      readonly reject: (error: unknown) => void;
    }
  | {
      readonly kind: "ping";
      readonly sentAtMs: number;
      readonly timer: ReturnType<typeof setTimeout> | null;
      readonly resolve: (outcome: { readonly rttMs: number }) => void;
      readonly reject: (error: unknown) => void;
    };

/**
 * Pure TypeScript thin client session speaking `sync-protocol-frame@4` tags `14..=20`
 * (`ClientOpen`, `ServerOpen`, `CommandRequest`, `CommandResponse`, `ReadRequest`,
 * `ReadResponse`, `PatchPush`) with zero WASM dependency.
 */
export class ArcaThinClient {
  public readonly documentIdHex: string;
  public readonly scopeIdHex: string;

  private readonly webSocketFactory: WebSocketFactory;
  private readonly defaultTicketProvider?: ArcaRoomTicketProvider;
  private readonly defaultDeviceId?: string;
  private readonly defaultActorMode?: ArcaThinActorMode;
  private readonly defaultAutoReconnect: boolean;
  private readonly defaultReconnectBaseDelayMs: number;
  private readonly defaultReconnectMaxDelayMs: number;
  private readonly defaultMaxReconnectAttempts: number;
  private readonly defaultMaxTokenRefreshAttempts: number;
  private readonly defaultRetryScheduler: ArcaRetryScheduler;
  private readonly defaultRoomLeaseRetryDeadlineMs?: number;
  private readonly defaultHeartbeatIntervalMs: number | null;
  private readonly defaultSilentTimeoutMs: number | null;
  private readonly defaultOnConnectionSilent?: (event: ArcaThinSilentEvent) => void;
  private readonly maxFrameBytes: number;
  private readonly presenceEnabled: boolean;
  private readonly listeners = new Set<() => void>();
  private readonly patchListeners = new Set<
    (event: ArcaThinPatchEvent) => void
  >();
  private readonly pendingRequests = new Map<number, ThinPendingRequest>();
  private readonly settledBulkRequestRemainingFrames = new Map<number, number>();
  private readonly activeReadStreams = new Map<number, ThinActiveReadStream>();
  private activeFeedSubscription: ThinActiveFeedSubscription | null = null;
  private readonly peerPresenceMap = new Map<string, Uint8Array>();
  private readonly peerPresenceSequences = new Map<string, number>();

  private lastConnectUrl: string | null = null;
  private activeTicketProvider?: ArcaRoomTicketProvider;
  private activeDeviceId?: string;
  private activeActorMode?: ArcaThinActorMode;
  private effectiveMaxFrameBytes: number;
  private nextUploadId = 1;
  private activeAutoReconnect: boolean;
  private activeReconnectBaseDelayMs: number;
  private activeReconnectMaxDelayMs: number;
  private activeMaxReconnectAttempts: number;
  private activeMaxTokenRefreshAttempts: number;
  private activeRetryScheduler: ArcaRetryScheduler;
  private activeRoomLeaseRetryDeadlineMs: number;
  private activeHeartbeatIntervalMs: number | null;
  private activeSilentTimeoutMs: number | null;
  private activeOnConnectionSilent?: (event: ArcaThinSilentEvent) => void;
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  private lastInboundFrameAtMs: number | null = null;
  private silenceNotifiedForLastInboundAt: number | null = null;

  private socket: WebSocketLike | null = null;
  private detachSocketListeners: (() => void) | null = null;
  private pendingConnectReject: ((error: unknown) => void) | null = null;
  private cancelReconnectTimer: (() => void) | null = null;
  private connectGeneration = 0;
  private status: ArcaRelayConnectionStatus = "disconnected";
  private actorIdHex: string | null = null;
  private stateHashHex: string | null = null;
  private registryKeys: readonly RegistryKey[] = Object.freeze([]);
  private canUndo = false;
  private canRedo = false;
  private lastError: string | null = null;
  private lineage: ArcaScopeLineage | null = null;
  private readonly refusedCommandList: Uint8Array[] = [];
  private reconnectCount = 0;
  private isReconnecting = false;
  private reconnectAttempt = 0;
  private tokenRefreshAttempts = 0;
  /** When the current connection was established; `null` once its loss has been handled. */
  private connectedAtMs: number | null = null;
  private isRefreshingToken = false;
  private nextRequestId = 1;
  // Device slots can reuse a session id after reconnect. Live peers retain its sequence watermark.
  private nextPresenceSequence = 1;
  private currentSnapshot: ArcaThinClientSnapshot;

  constructor(options: ArcaThinClientOptions) {
    hexToFixedBytes(options.documentIdHex, 16, "documentIdHex");
    hexToFixedBytes(options.scopeIdHex, 16, "scopeIdHex");

    this.documentIdHex = options.documentIdHex.toLowerCase();
    this.scopeIdHex = options.scopeIdHex.toLowerCase();
    this.webSocketFactory = options.webSocketFactory ?? defaultWebSocketFactory;
    this.defaultTicketProvider = options.ticket;
    this.defaultDeviceId = options.deviceId;
    this.defaultActorMode = options.actorMode;
    this.defaultAutoReconnect = options.autoReconnect ?? false;
    this.defaultReconnectBaseDelayMs = normalizeThinDelayMs(
      options.reconnectBaseDelayMs,
      DEFAULT_THIN_RECONNECT_BASE_DELAY_MS,
    );
    this.defaultReconnectMaxDelayMs = Math.max(
      this.defaultReconnectBaseDelayMs,
      normalizeThinDelayMs(
        options.reconnectMaxDelayMs,
        DEFAULT_THIN_RECONNECT_MAX_DELAY_MS,
      ),
    );
    this.defaultMaxReconnectAttempts = normalizeThinMaxReconnectAttempts(
      options.maxReconnectAttempts,
      DEFAULT_THIN_MAX_RECONNECT_ATTEMPTS,
    );
    this.defaultMaxTokenRefreshAttempts = normalizeThinMaxTokenRefreshAttempts(
      options.maxTokenRefreshAttempts,
      DEFAULT_THIN_MAX_TOKEN_REFRESH_ATTEMPTS,
    );
    this.defaultRetryScheduler =
      options.retryScheduler ?? defaultThinRetryScheduler;
    this.defaultRoomLeaseRetryDeadlineMs = options.roomLeaseRetryDeadlineMs;
    this.defaultHeartbeatIntervalMs =
      options.heartbeatIntervalMs !== undefined &&
      Number.isFinite(options.heartbeatIntervalMs) &&
      options.heartbeatIntervalMs > 0
        ? Math.trunc(options.heartbeatIntervalMs)
        : null;
    this.defaultSilentTimeoutMs =
      options.silentTimeoutMs !== undefined &&
      Number.isFinite(options.silentTimeoutMs) &&
      options.silentTimeoutMs > 0
        ? Math.trunc(options.silentTimeoutMs)
        : null;
    this.defaultOnConnectionSilent = options.onConnectionSilent;

    this.activeTicketProvider = this.defaultTicketProvider;
    this.activeDeviceId = this.defaultDeviceId;
    this.activeActorMode = this.defaultActorMode;
    this.activeAutoReconnect = this.defaultAutoReconnect;
    this.activeReconnectBaseDelayMs = this.defaultReconnectBaseDelayMs;
    this.activeReconnectMaxDelayMs = this.defaultReconnectMaxDelayMs;
    this.activeMaxReconnectAttempts = this.defaultMaxReconnectAttempts;
    this.activeMaxTokenRefreshAttempts = this.defaultMaxTokenRefreshAttempts;
    this.activeRetryScheduler = this.defaultRetryScheduler;
    this.activeRoomLeaseRetryDeadlineMs =
      this.defaultRoomLeaseRetryDeadlineMs !== undefined
        ? normalizeThinDelayMs(this.defaultRoomLeaseRetryDeadlineMs, 0)
        : this.defaultAutoReconnect
          ? DEFAULT_THIN_LEASE_RETRY_DEADLINE_MS
          : 0;
    this.activeHeartbeatIntervalMs = this.defaultHeartbeatIntervalMs;
    this.activeSilentTimeoutMs = this.defaultSilentTimeoutMs;
    this.activeOnConnectionSilent = this.defaultOnConnectionSilent;

    this.maxFrameBytes = options.maxFrameBytes ?? DEFAULT_MAX_FRAME_BYTES;
    this.effectiveMaxFrameBytes = this.maxFrameBytes;
    this.presenceEnabled = options.presence ?? true;
    this.currentSnapshot = this.buildSnapshot();
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  subscribePatches = (
    listener: (event: ArcaThinPatchEvent) => void,
  ): (() => void) => {
    this.patchListeners.add(listener);
    return () => {
      this.patchListeners.delete(listener);
    };
  };

  getSnapshot = (): ArcaThinClientSnapshot => this.currentSnapshot;

  private resolveWebSocketProtocolsSyncOrAsync(
    ticketProvider?: ArcaRoomTicketProvider,
  ): string[] | Promise<string[]> {
    if (ticketProvider === undefined) {
      return buildArcaWebSocketProtocols();
    }
    if (typeof ticketProvider === "string") {
      return buildArcaWebSocketProtocols(ticketProvider);
    }
    const result = ticketProvider();
    if (
      typeof result === "object" &&
      result !== null &&
      "then" in result &&
      typeof result.then === "function"
    ) {
      return result.then((resolved) => buildArcaWebSocketProtocols(resolved));
    }
    return buildArcaWebSocketProtocols(result as string);
  }

  connect(
    url: string,
    options?: ArcaThinConnectOptions,
  ): Promise<ArcaThinClientSnapshot> {
    this.disconnect();
    const generation = (this.connectGeneration += 1);
    const effectiveTicket =
      options?.ticket !== undefined
        ? options.ticket
        : this.defaultTicketProvider;
    const effectiveBaseDelay = normalizeThinDelayMs(
      options?.reconnectBaseDelayMs,
      this.defaultReconnectBaseDelayMs,
    );
    const effectiveMaxDelay = Math.max(
      effectiveBaseDelay,
      normalizeThinDelayMs(
        options?.reconnectMaxDelayMs,
        this.defaultReconnectMaxDelayMs,
      ),
    );

    this.lastConnectUrl = url;
    this.activeTicketProvider = effectiveTicket;
    this.activeDeviceId =
      options?.deviceId !== undefined ? options.deviceId : this.defaultDeviceId;
    this.activeActorMode =
      options?.actorMode !== undefined
        ? options.actorMode
        : this.defaultActorMode;
    this.effectiveMaxFrameBytes = this.maxFrameBytes;
    this.activeAutoReconnect =
      options?.autoReconnect !== undefined
        ? options.autoReconnect
        : this.defaultAutoReconnect;
    this.activeReconnectBaseDelayMs = effectiveBaseDelay;
    this.activeReconnectMaxDelayMs = effectiveMaxDelay;
    this.activeMaxReconnectAttempts = normalizeThinMaxReconnectAttempts(
      options?.maxReconnectAttempts,
      this.defaultMaxReconnectAttempts,
    );
    this.activeMaxTokenRefreshAttempts = normalizeThinMaxTokenRefreshAttempts(
      options?.maxTokenRefreshAttempts,
      this.defaultMaxTokenRefreshAttempts,
    );
    this.activeRetryScheduler =
      options?.retryScheduler ?? this.defaultRetryScheduler;
    const rawLeaseBudget =
      options?.roomLeaseRetryDeadlineMs !== undefined
        ? options.roomLeaseRetryDeadlineMs
        : this.defaultRoomLeaseRetryDeadlineMs;
    this.activeRoomLeaseRetryDeadlineMs =
      rawLeaseBudget !== undefined
        ? normalizeThinDelayMs(rawLeaseBudget, 0)
        : DEFAULT_THIN_LEASE_RETRY_DEADLINE_MS;
    this.activeHeartbeatIntervalMs =
      options?.heartbeatIntervalMs !== undefined
        ? Number.isFinite(options.heartbeatIntervalMs) && options.heartbeatIntervalMs > 0
          ? Math.trunc(options.heartbeatIntervalMs)
          : null
        : this.defaultHeartbeatIntervalMs;
    this.activeSilentTimeoutMs =
      options?.silentTimeoutMs !== undefined
        ? Number.isFinite(options.silentTimeoutMs) && options.silentTimeoutMs > 0
          ? Math.trunc(options.silentTimeoutMs)
          : null
        : this.defaultSilentTimeoutMs;
    this.activeOnConnectionSilent =
      options?.onConnectionSilent !== undefined
        ? options.onConnectionSilent
        : this.defaultOnConnectionSilent;

    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.settledBulkRequestRemainingFrames.clear();
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
    this.tokenRefreshAttempts = 0;
    this.isRefreshingToken = false;
    this.status = "connecting";
    this.lastError = null;
    this.actorIdHex = null;
    this.canUndo = false;
    this.canRedo = false;
    this.lineage = null;
    this.lastInboundFrameAtMs = null;
    this.silenceNotifiedForLastInboundAt = null;
    this.publish();

    return this.attemptConnectWithLeaseRetry(
      url,
      effectiveTicket,
      generation,
      this.activeRoomLeaseRetryDeadlineMs,
    );
  }

  private async attemptConnectWithLeaseRetry(
    url: string,
    ticketProvider: ArcaRoomTicketProvider | undefined,
    generation: number,
    leaseDeadlineMs: number,
  ): Promise<ArcaThinClientSnapshot> {
    const deadlineAt = leaseDeadlineMs > 0 ? Date.now() + leaseDeadlineMs : 0;
    while (true) {
      const canRetryLease = deadlineAt > 0 && Date.now() < deadlineAt;
      try {
        return await this.attemptOpenAndHandshake(url, ticketProvider, generation, {
          isReconnect: false,
          suppressFailPublish: canRetryLease,
        });
      } catch (error) {
        if (this.connectGeneration !== generation) {
          throw error;
        }
        const retryAfterMs =
          typeof error === "object" &&
          error !== null &&
          "nack" in error &&
          (error as ArcaRelayNackError).nack?.code === "BlockingCapacityExhausted"
            ? (error as ArcaRelayNackError).retryAfterMs ?? null
            : null;
        const remainingMs = deadlineAt > 0 ? deadlineAt - Date.now() : 0;
        if (retryAfterMs === null || remainingMs <= 0) {
          if (canRetryLease) {
            this.isReconnecting = false;
            this.isRefreshingToken = false;
            this.reconnectAttempt = 0;
            this.status = "failed";
            this.lastError = this.formatErrorMessage(error);
            this.publish();
          }
          throw error;
        }
        const waitMs = Math.min(Math.max(100, retryAfterMs), Math.min(2000, remainingMs));
        await new Promise<void>((resolve, reject) => {
          const cancel = this.activeRetryScheduler(() => {
            this.cancelReconnectTimer = null;
            if (this.connectGeneration !== generation) {
              reject(
                createArcaError(
                  "Disconnected",
                  "Thin client disconnected while waiting for room lease handoff",
                ),
              );
              return;
            }
            resolve();
          }, waitMs);
          this.cancelReconnectTimer = () => {
            cancel();
            reject(
              createArcaError(
                "Disconnected",
                "Thin client disconnected while waiting for room lease handoff",
              ),
            );
          };
        });
      }
    }
  }

  /**
   * Proactively rotates the room ticket and reconnects before TTL expiry.
   * Cleanly tears down the current socket, rejects any in-flight requests with
   * a structured `"Disconnected"` error so non-idempotent commands are never
   * silently double-applied, invokes the ticket provider freshly, completes
   * `ClientOpen`/`ServerOpen`, and increments `reconnectCount`.
   */
  refreshAndReconnect(
    options?: ArcaThinRefreshOptions,
  ): Promise<ArcaThinClientSnapshot> {
    if (this.lastConnectUrl === null) {
      return Promise.reject(
        createArcaError(
          "InvalidState",
          "Cannot call refreshAndReconnect() before connect(url)",
        ),
      );
    }
    const url = this.lastConnectUrl;
    if (options?.ticket !== undefined) {
      this.activeTicketProvider = options.ticket;
    }
    const effectiveTicket = this.activeTicketProvider;
    const generation = (this.connectGeneration += 1);
    this.cancelPendingReconnectTimer();

    const reconnectErr = createArcaError(
      "Disconnected",
      "Thin client reconnecting with refreshed room ticket",
    );
    this.teardownCurrentSocket(true, 1000, "ticket refresh", reconnectErr);

    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.settledBulkRequestRemainingFrames.clear();
    this.status = "connecting";
    this.isReconnecting = true;
    this.reconnectAttempt = 1;
    this.isRefreshingToken = true;
    this.tokenRefreshAttempts = 0;
    this.lastError = null;
    this.actorIdHex = null;
    this.canUndo = false;
    this.canRedo = false;
    this.publish();

    if (this.connectGeneration !== generation) {
      return Promise.reject(
        createArcaError(
          "Disconnected",
          "Thin client disconnected before opening refreshed WebSocket",
        ),
      );
    }

    return this.attemptOpenAndHandshake(url, effectiveTicket, generation, {
      isReconnect: true,
      suppressFailPublish: false,
    });
  }

  private attemptOpenAndHandshake(
    url: string,
    ticketProvider: ArcaRoomTicketProvider | undefined,
    generation: number,
    opts: {
      readonly isReconnect: boolean;
      readonly suppressFailPublish: boolean;
    },
  ): Promise<ArcaThinClientSnapshot> {
    let protocolsOrPromise: string[] | Promise<string[]>;
    try {
      protocolsOrPromise =
        this.resolveWebSocketProtocolsSyncOrAsync(ticketProvider);
    } catch (error) {
      if (!opts.suppressFailPublish && this.connectGeneration === generation) {
        this.isReconnecting = false;
        this.isRefreshingToken = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
      }
      return Promise.reject(error);
    }

    if (Array.isArray(protocolsOrPromise)) {
      return this.openSocketAndHandshake(
        url,
        protocolsOrPromise,
        generation,
        opts,
      );
    }

    return protocolsOrPromise.then(
      (protocols) => {
        if (this.connectGeneration !== generation) {
          throw createArcaError(
            "Disconnected",
            "Thin client disconnected before opening WebSocket",
          );
        }
        return this.openSocketAndHandshake(url, protocols, generation, opts);
      },
      (error: unknown) => {
        if (this.connectGeneration !== generation) {
          throw createArcaError(
            "Disconnected",
            "Thin client disconnected while resolving room ticket",
          );
        }
        if (!opts.suppressFailPublish) {
          this.isReconnecting = false;
          this.isRefreshingToken = false;
          this.reconnectAttempt = 0;
          this.status = "failed";
          this.lastError = this.formatErrorMessage(error);
          this.publish();
        }
        throw error;
      },
    );
  }

  private openSocketAndHandshake(
    url: string,
    protocols: readonly string[],
    generation: number,
    opts: {
      readonly isReconnect: boolean;
      readonly suppressFailPublish: boolean;
    },
  ): Promise<ArcaThinClientSnapshot> {
    let ws: WebSocketLike;
    try {
      ws = this.webSocketFactory(url, protocols);
    } catch (error) {
      if (!opts.suppressFailPublish && this.connectGeneration === generation) {
        this.isReconnecting = false;
        this.isRefreshingToken = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
      }
      return Promise.reject(error);
    }
    ws.binaryType = "arraybuffer";
    this.socket = ws;

    return new Promise<ArcaThinClientSnapshot>((resolve, reject) => {
      let handshakeCompleted = false;
      let connectSettled = false;
      let inboundChain: Promise<void> = Promise.resolve();
      this.pendingConnectReject = (error: unknown) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        reject(error);
      };
      const openRequestId = this.allocateRequestId();
      const clientOpen = createClientOpenFrame({
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId: openRequestId,
        maxFrameBytes: this.maxFrameBytes,
        presence: this.presenceEnabled,
        deviceId: this.activeDeviceId,
        actorMode: this.activeActorMode,
      });

      const failHandshake = (
        reason: string,
        err?: unknown,
        protocolTerminal = false,
      ) => {
        if (connectSettled) {
          return;
        }
        connectSettled = true;
        this.pendingConnectReject = null;
        if (this.socket === ws) {
          this.socket = null;
          if (this.detachSocketListeners) {
            this.detachSocketListeners();
            this.detachSocketListeners = null;
          }
          try {
            ws.close(protocolTerminal ? 1002 : 1000, "handshake failed");
          } catch {
            // Ignore close errors.
          }
        }
        const finalError =
          err ??
          createArcaError(
            protocolTerminal ? "ProtocolError" : "RelayHandshakeFailed",
            reason,
          );
        if (!opts.suppressFailPublish && this.connectGeneration === generation) {
          this.isReconnecting = false;
          this.isRefreshingToken = false;
          this.reconnectAttempt = 0;
          this.status = "failed";
          this.lastError = reason;
          this.publish();
        }
        reject(finalError);
      };

      const onOpen = () => {
        if (this.socket !== ws) {
          return;
        }
        try {
          ws.send(encodeWireFrame(clientOpen));
        } catch (error) {
          failHandshake("Failed to encode/send ClientOpen", error, false);
        }
      };

      const onMessage = (rawEvent: unknown) => {
        if (this.socket !== ws) {
          return;
        }
        const event = rawEvent as WebSocketMessageEventLike;
        inboundChain = inboundChain
          .then(() => extractBinaryFrameData(event.data))
          .then((bytes) => {
            if (this.socket !== ws) {
              return;
            }
            if (!bytes) {
              if (!handshakeCompleted) {
                failHandshake(
                  "Relay returned non-binary WebSocket message during handshake",
                  undefined,
                  true,
                );
              }
              return;
            }
            const frame = decodeWireFrame(bytes);
            if (!handshakeCompleted) {
              if (frame.payload.kind === "nack") {
                if (frame.payload.code === "DocumentSealed") {
                  this.applyDocumentSealedDiagnostic(frame.payload.diagnostic);
                }
                const error = createRelayNackError(
                  frame.payload,
                  "Relay rejected ClientOpen",
                );
                failHandshake(error.message, error, false);
                return;
              }
              if (frame.payload.kind !== "serverOpen") {
                failHandshake("Expected ServerOpen payload", undefined, true);
                return;
              }
              if (
                frame.documentIdHex !== this.documentIdHex ||
                frame.scopeIdHex !== this.scopeIdHex ||
                frame.requestId !== openRequestId ||
                frame.sessionIdHex === "0".repeat(32)
              ) {
                failHandshake(
                  "ServerOpen headers do not match ClientOpen request",
                  undefined,
                  true,
                );
                return;
              }
              const decodedKeys = decodeRegistryKeys(
                frame.payload.registryKeysBytes,
              );
              handshakeCompleted = true;
              connectSettled = true;
              this.pendingConnectReject = null;
              this.status = "connected";
              this.connectedAtMs = Date.now();
              this.isReconnecting = false;
              this.reconnectAttempt = 0;
              this.isRefreshingToken = false;
              if (opts.isReconnect) {
                this.reconnectCount += 1;
              }
              this.lastError = null;
              this.actorIdHex = frame.sessionIdHex;
              this.effectiveMaxFrameBytes = Math.min(
                this.maxFrameBytes,
                frame.payload.maxFrameBytes,
              );
              this.stateHashHex = frame.payload.stateHashHex;
              this.registryKeys = decodedKeys;
              this.canUndo = false;
              this.canRedo = false;
              this.lastInboundFrameAtMs = Date.now();
              this.silenceNotifiedForLastInboundAt = null;
              this.startHeartbeatTimerIfConfigured();
              this.publish();
              resolve(this.currentSnapshot);
              return;
            }
            this.lastInboundFrameAtMs = Date.now();
            this.silenceNotifiedForLastInboundAt = null;
            this.handleInboundFrame(frame);
          })
          .catch((error: unknown) => {
            if (this.socket !== ws) {
              return;
            }
            const msg = this.formatErrorMessage(error);
            if (!handshakeCompleted) {
              failHandshake(msg, error, true);
            } else {
              this.failSession(error, msg);
            }
          });
      };

      const onError = () => {
        if (this.socket !== ws) {
          return;
        }
        const transportErr = createArcaError(
          "Disconnected",
          "WebSocket transport error before receiving response",
        );
        if (!handshakeCompleted) {
          this.rejectAllPendingRequests(transportErr);
          failHandshake(
            "WebSocket transport error during handshake",
            undefined,
            false,
          );
        } else if (this.activeAutoReconnect && this.status === "connected") {
          this.handleUnexpectedDrop(
            ws,
            transportErr,
            "WebSocket transport error",
          );
        } else {
          this.failSession(transportErr, "WebSocket transport error");
        }
      };

      const onClose = () => {
        if (this.socket !== ws) {
          return;
        }
        const closeErr = createArcaError(
          "Disconnected",
          "WebSocket closed before receiving response",
        );
        if (!handshakeCompleted) {
          this.socket = null;
          this.detachSocketListeners = null;
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          this.rejectAllPendingRequests(closeErr);
          failHandshake(
            "WebSocket closed before ServerOpen handshake",
            undefined,
            false,
          );
        } else if (this.activeAutoReconnect && this.status === "connected") {
          this.handleUnexpectedDrop(
            ws,
            closeErr,
            "WebSocket closed unexpectedly",
          );
        } else {
          this.socket = null;
          this.detachSocketListeners = null;
          this.peerPresenceMap.clear();
          this.peerPresenceSequences.clear();
          this.rejectAllPendingRequests(closeErr);
          if (this.status === "connected") {
            this.status = "disconnected";
            this.canUndo = false;
            this.canRedo = false;
            this.publish();
          }
        }
      };

      ws.addEventListener("open", onOpen);
      ws.addEventListener("message", onMessage);
      ws.addEventListener("error", onError);
      ws.addEventListener("close", onClose);
      this.detachSocketListeners = () => {
        ws.removeEventListener("open", onOpen);
        ws.removeEventListener("message", onMessage);
        ws.removeEventListener("error", onError);
        ws.removeEventListener("close", onClose);
      };
    });
  }

  disconnect(): void {
    this.connectGeneration += 1;
    this.stopHeartbeatTimer();
    this.cancelPendingReconnectTimer();
    this.isReconnecting = false;
    this.reconnectAttempt = 0;
    this.isRefreshingToken = false;
    this.tokenRefreshAttempts = 0;
    this.teardownCurrentSocket(
      true,
      1000,
      "client disconnect",
      createArcaError(
        "Disconnected",
        "Thin client disconnected before receiving response",
      ),
      createArcaError(
        "Disconnected",
        "Thin client disconnected before ServerOpen handshake",
      ),
    );
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.settledBulkRequestRemainingFrames.clear();
    this.status = "disconnected";
    this.canUndo = false;
    this.canRedo = false;
    this.publish();
  }

  dispose(): void {
    this.disconnect();
    this.listeners.clear();
    this.patchListeners.clear();
  }

  [Symbol.dispose](): void {
    this.dispose();
  }

  async executeHostCommandBytes(
    commandBytes: Uint8Array,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    if (commandBytes.byteLength > this.effectiveMaxFrameBytes) {
      return this.executeBulkCommand(commandBytes, options);
    }
    const requestId = this.allocateRequestId();
    const frame = createCommandExecuteFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      commandBytes,
      undoable: options?.undoable ?? true,
      undoGroup: options?.undoGroup ?? null,
    });
    if (encodeWireFrame(frame).byteLength > this.effectiveMaxFrameBytes) {
      return this.executeBulkCommand(commandBytes, options);
    }
    return this.sendCommandFrame(
      requestId,
      frame,
      "local",
      new Uint8Array(commandBytes),
    );
  }

  async executeStep(
    step: HostStepCommand,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.executeHostCommandBytes(encodeHostStep(step), options);
  }

  /**
   * Executes an atomic host transaction. Transactions exceeding the single-change limit
   * (`> 4096` steps) or negotiated `maxFrameBytes` automatically upload via `executeBulkCommand`
   * (`BulkCommandStart..Commit` -> server chunked atomic group, `0.1.0-alpha.5` Item 3).
   */
  async executeTransaction(
    steps: readonly HostStepCommand[],
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const commandBytes = encodeHostTransaction(steps);
    if (steps.length > 4096) {
      return this.executeBulkCommand(commandBytes, options);
    }
    return this.executeHostCommandBytes(commandBytes, options);
  }

  /**
   * Executes a conditional atomic host transaction (`host-command` tag `20`, `ADR-0029` Item 4).
   * Automatically routes through `executeBulkCommand` when `steps.length > 4096` or the encoded
   * frame exceeds `effectiveMaxFrameBytes` (`0.1.0-alpha.5` Item 3).
   * If any precondition fails on the relay, rejects with `ArcaRelayNackError("PreconditionFailed")`
   * (with parsed `preconditionFailure`) without mutating state or closing the thin session.
   */
  async executeConditionalTransaction(
    preconditions: readonly HostPrecondition[],
    steps: readonly HostStepCommand[],
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const commandBytes = encodeHostConditionalTransaction(preconditions, steps);
    if (steps.length > 4096) {
      return this.executeBulkCommand(commandBytes, options);
    }
    return this.executeHostCommandBytes(commandBytes, options);
  }

  /**
   * Uploads an arbitrarily large canonical `host-command` CBOR buffer in chunks using
   * `BulkCommandStart`/`BulkCommandChunk`/`BulkCommandCommit` (frames `33..=35`, `ADR-0029` Item 7)
   * with pure-JS SHA-256 verification and awaits the single `CommandResponse`.
   */
  async executeBulkCommand(
    commandBytes: Uint8Array,
    options?: ArcaThinBulkCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    if (commandBytes.byteLength === 0) {
      throw createArcaError("InvalidCbor", "BulkCommand payload must not be empty");
    }
    const requestId = this.allocateRequestId();
    const uploadId = this.nextUploadId;
    this.nextUploadId += 1;
    const digestHex = sha256Hex(commandBytes);
    const maxSafeChunk = Math.max(
      1024,
      Math.min(
        MAX_SNAPSHOT_CHUNK_DATA_BYTES,
        this.effectiveMaxFrameBytes - 512,
      ),
    );
    const chunkLimit =
      options?.chunkBytes !== undefined &&
      Number.isSafeInteger(options.chunkBytes) &&
      options.chunkBytes > 0
        ? Math.min(options.chunkBytes, maxSafeChunk)
        : maxSafeChunk;

    const startFrame = encodeWireFrame(
      createBulkCommandStartFrame({
        sessionIdHex,
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId,
        uploadId,
        totalBytes: commandBytes.byteLength,
        sha256Hex: digestHex,
        undoable: options?.undoable ?? true,
        undoGroup: options?.undoGroup ?? null,
      }),
    );

    const chunkFrames: Uint8Array[] = [];
    for (let offset = 0; offset < commandBytes.byteLength; offset += chunkLimit) {
      const end = Math.min(offset + chunkLimit, commandBytes.byteLength);
      const slice = commandBytes.subarray(offset, end);
      chunkFrames.push(
        encodeWireFrame(
          createBulkCommandChunkFrame({
            sessionIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
            requestId,
            uploadId,
            offset,
            data: slice,
            done: end === commandBytes.byteLength,
          }),
        ),
      );
    }

    const commitFrame = encodeWireFrame(
      createBulkCommandCommitFrame({
        sessionIdHex,
        documentIdHex: this.documentIdHex,
        scopeIdHex: this.scopeIdHex,
        requestId,
        uploadId,
      }),
    );

    const ws = this.socket!;
    const totalSentFrames = 2 + chunkFrames.length;
    return new Promise<ArcaThinCommandOutcome>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "command",
        commandSource: "local",
        refusedCommandCandidate: new Uint8Array(commandBytes),
        pipelinedFrames: totalSentFrames,
        resolve,
        reject,
      });
      this.publish();
      let sentCount = 0;
      try {
        ws.send(startFrame);
        sentCount += 1;
        for (const chunkFrame of chunkFrames) {
          ws.send(chunkFrame);
          sentCount += 1;
        }
        ws.send(commitFrame);
        sentCount += 1;
      } catch (error) {
        this.pendingRequests.delete(requestId);
        if (sentCount > 0) {
          this.recordSettledBulkRequest(requestId, sentCount);
        }
        this.publish();
        reject(error);
      }
    });
  }

  /**
   * Captures a mid-session undo mark handle on the relay (`CommandRequest [5]` -> `UndoMarkResponse` 42,
   * `ADR-0029` Item 10). Works at any non-empty or empty undo depth.
   */
  async undoMark(): Promise<ArcaThinUndoMarkOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandCreateUndoMarkFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendUndoMarkFrame(requestId, frame, "createUndoMark");
  }

  /**
   * Rolls back the session undo stack to `markId` (`CommandRequest [6, markId]` -> `UndoMarkResponse` 42,
   * `ADR-0029` Item 10). Evicted or stale marks reject with `ArcaRelayNackError` without closing the session.
   */
  async undoToMark(markId: number | bigint): Promise<ArcaThinUndoMarkOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandUndoToMarkFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      markId,
    });
    return this.sendUndoMarkFrame(requestId, frame, "undoToMark");
  }

  /**
   * Reads the subtree rooted at `componentIdHex` and tombstones all non-tombstoned nodes bottom-up
   * (descendants before parents) in one atomic transaction (`ADR-0029` Item 8).
   */
  async tombstoneSubtree(
    componentIdHex: string,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const subtree = await this.readSubtree(componentIdHex, {
      includeTexts: false,
      includeComments: false,
    });
    const byId = new Map<string, ComponentView>();
    for (const comp of subtree.components) {
      byId.set(comp.componentIdHex, comp);
    }
    const visited = new Set<string>();
    const bottomUp: string[] = [];
    const visit = (id: string) => {
      if (visited.has(id)) {
        return;
      }
      visited.add(id);
      const node = byId.get(id);
      if (!node) {
        return;
      }
      for (const slot of node.slots) {
        for (const childId of slot.childrenIdHex) {
          visit(childId);
        }
      }
      if (node.lifecycle.state !== "tombstoned") {
        bottomUp.push(id);
      }
    };
    visit(subtree.rootComponentIdHex);
    if (bottomUp.length === 0) {
      bottomUp.push(subtree.rootComponentIdHex);
    }
    const steps: HostStepCommand[] = bottomUp.map((id) => ({
      kind: "tombstoneComponent",
      componentIdHex: id,
    }));
    const commandBytes = encodeHostTransaction(steps);
    const sessionIdHex = this.ensureConnectedSession();
    if (
      steps.length > 4096 ||
      commandBytes.byteLength > this.effectiveMaxFrameBytes
    ) {
      return this.executeBulkCommand(commandBytes, options);
    }
    const requestId = this.allocateRequestId();
    const frame = createCommandExecuteFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      commandBytes,
      undoable: options?.undoable ?? true,
      undoGroup: options?.undoGroup ?? null,
    });
    if (encodeWireFrame(frame).byteLength > this.effectiveMaxFrameBytes) {
      return this.executeBulkCommand(commandBytes, options);
    }
    return this.sendCommandFrame(
      requestId,
      frame,
      "local",
      new Uint8Array(commandBytes),
    );
  }

  async undo(): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandUndoFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendCommandFrame(requestId, frame, "undo");
  }

  async redo(): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandRedoFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendCommandFrame(requestId, frame, "redo");
  }

  async closeUndoGroup(): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCommandCloseUndoGroupFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendCommandFrame(requestId, frame, "closeUndoGroup");
  }

  clearRefusedCommands(): void {
    if (this.refusedCommandList.length === 0) {
      return;
    }
    this.refusedCommandList.length = 0;
    this.publish();
  }

  async sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    options?: ArcaSealPreconditions,
  ): Promise<ArcaScopeLineage> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createSealRequestFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      successorDocumentIdHex,
      successorScopeIdHex,
      expectedStateHashHex: options?.expectedStateHashHex ?? null,
      expectedCursor: options?.expectedCursor ?? null,
    });
    return this.sendLineageFrame(requestId, frame);
  }

  /**
   * Seals the current scope and seeds a successor scope from a named pinned checkpoint
   * (`SealFromCheckpointRequest` 41 -> `ScopeLineage` 23, `ADR-0030` Item 9 + `0.1.0-alpha.5` Items 12 & 13).
   * Supports checkpoints from predecessor scopes in the document lineage and optional CAS preconditions.
   */
  async sealFromCheckpoint(
    checkpointIdHex: string,
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    options?: ArcaSealFromCheckpointOptions,
  ): Promise<ArcaScopeLineage> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createSealFromCheckpointRequestFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      checkpointIdHex,
      successorDocumentIdHex,
      successorScopeIdHex,
      expectedStateHashHex: options?.expectedStateHashHex ?? null,
      expectedCursor: options?.expectedCursor ?? null,
      sourceScopeIdHex: options?.sourceScopeIdHex ?? null,
    });
    return this.sendLineageFrame(requestId, frame);
  }

  /**
   * Subscribes to the per-scope protocol cursor change feed (`FeedSubscribe` 27 -> `FeedBatch` 28 /
   * `FeedCursorExpired` 29, `ADR-0030` Item 5). Historical pages are delivered to `options.onBatch`
   * before this promise resolves on the first `caughtUp: true` batch (or `FeedCursorExpired`);
   * subsequent live commits continue streaming to `options.onBatch` until `unsubscribeFeed()`.
   */
  async subscribeFeed(
    options: ArcaFeedSubscribeOptions,
  ): Promise<ArcaFeedSubscribeResult> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createFeedSubscribeFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      afterCursor: options.afterCursor ?? null,
      mode: options.mode ?? "changes",
      maxBatchChanges: options.maxBatchChanges ?? 256,
      expectedLogIdHex: options.expectedLogIdHex ?? null,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;

    if (this.activeFeedSubscription !== null) {
      const prevReqId = this.activeFeedSubscription.subscribeRequestId;
      const prevPending = this.pendingRequests.get(prevReqId);
      if (prevPending && prevPending.kind === "feedSubscribe") {
        this.pendingRequests.delete(prevReqId);
        prevPending.reject(
          createArcaError(
            "Superseded",
            "Feed subscription was replaced by a newer subscribeFeed() call",
          ),
        );
      }
    }

    const subscription: ThinActiveFeedSubscription = {
      subscribeRequestId: requestId,
      onBatch: options.onBatch,
      onCursorExpired: options.onCursorExpired,
      onLineage: options.onLineage,
      caughtUp: false,
    };
    this.activeFeedSubscription = subscription;

    return new Promise<ArcaFeedSubscribeResult>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "feedSubscribe",
        subscription,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        if (this.activeFeedSubscription === subscription) {
          this.activeFeedSubscription = null;
        }
        this.publish();
        reject(error);
      }
    });
  }

  /**
   * Unsubscribes from the per-scope change feed (`FeedUnsubscribe` 30), awaits the server's
   * FIFO-ordered echoed `FeedUnsubscribe` barrier, and clears the local handler without closing
   * the WebSocket session (`ADR-0030` Item 5).
   */
  async unsubscribeFeed(): Promise<void> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createFeedUnsubscribeFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<void>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "feedUnsubscribe",
        unsubscribeRequestId: requestId,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  /**
   * Creates a named pinned checkpoint on the current scope (`CheckpointRequest [0, label]`, `ADR-0030` Item 9).
   */
  async createCheckpoint(label: string): Promise<ArcaCheckpointMetadata> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCheckpointCreateFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      label,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaCheckpointMetadata>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "checkpointCreate",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  /**
   * Lists all named pinned checkpoints for the current scope ordered ascending by
   * `(snapshotGeneration, checkpointIdHex)` (`CheckpointRequest [1]`, `ADR-0030` Item 9).
   */
  async listCheckpoints(): Promise<ArcaCheckpointMetadata[]> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCheckpointListFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaCheckpointMetadata[]>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "checkpointList",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  /**
   * Deletes (unpins) a named checkpoint idempotently (`CheckpointRequest [2, checkpointId]`, `ADR-0030` Item 9).
   */
  async deleteCheckpoint(
    checkpointIdHex: string,
  ): Promise<ArcaCheckpointDeleteResult> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createCheckpointDeleteFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      checkpointIdHex,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaCheckpointDeleteResult>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "checkpointDelete",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  async queryLineage(): Promise<ArcaScopeLineage> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createLineageRequestFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    return this.sendLineageFrame(requestId, frame);
  }

  async planRefusedCommandsReapplication(
    commands?: readonly Uint8Array[],
  ): Promise<{
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  }> {
    const sessionIdHex = this.ensureConnectedSession();
    const sourceCommands = commands ?? this.refusedCommandList;
    const requestId = this.allocateRequestId();
    const frame = createPlanReapplyCommandsFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      commands: sourceCommands,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<{
      readonly plan: ArcaSuccessorReapplyPlan;
      readonly planBytes: Uint8Array;
    }>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "planReapply",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  async executeReapplyPlan(
    planOrBytes: ArcaSuccessorReapplyPlan | Uint8Array,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const planBytes =
      planOrBytes instanceof Uint8Array
        ? planOrBytes
        : encodeSuccessorReapplyPlan(planOrBytes);
    const requestId = this.allocateRequestId();
    const frame = createCommandExecuteReapplyPlanFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      planBytes,
      undoable: options?.undoable ?? true,
      undoGroup: options?.undoGroup ?? null,
    });
    return this.sendCommandFrame(requestId, frame, "local");
  }

  async readBytes(queryBytes: Uint8Array): Promise<ArcaThinReadOutcome> {
    return this.readLiveBytes(queryBytes, false);
  }

  private readLiveBytes(queryBytes: Uint8Array, preserveStateHash: boolean): Promise<ArcaThinReadOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createReadQueryFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      queryBytes,
    });
    return this.sendReadFrame(requestId, frame, false, preserveStateHash);
  }

  /**
   * Evaluates a canonical `read-query` CBOR payload off-room against a named pinned checkpoint
   * (`ReadRequest [3, checkpointId, queryBytes]`, `ADR-0030` Item 9), seamlessly handling both
   * inline `ReadResponse` (`19`) and streamed `ReadStreamStart`/`ReadStreamChunk` (`31..=32`)
   * without altering the client's live `stateHashHex`.
   */
  async readAsOfCheckpoint(
    checkpointIdHex: string,
    queryBytes: Uint8Array,
  ): Promise<ArcaThinReadOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createReadAsOfCheckpointFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
      checkpointIdHex,
      queryBytes,
    });
    return this.sendReadFrame(requestId, frame, false, true);
  }

  async readQueryAsOfCheckpoint(
    checkpointIdHex: string,
    query: ReadQuery,
  ): Promise<ArcaThinReadOutcome> {
    return this.readAsOfCheckpoint(checkpointIdHex, encodeReadQuery(query));
  }

  /** Reads the full document snapshot view as of a pinned checkpoint (`ADR-0030` Item 9). */
  async readDocumentAsOfCheckpoint(
    checkpointIdHex: string,
    options?: DocumentReadOptions,
  ): Promise<DocumentView> {
    const res = await this.readAsOfCheckpoint(
      checkpointIdHex,
      encodeDocumentReadQuery(options),
    );
    return decodeDocumentView(res.viewBytes);
  }

  /** Reads a component subtree view as of a pinned checkpoint (`ADR-0030` Item 9). */
  async readSubtreeAsOfCheckpoint(
    checkpointIdHex: string,
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<SubtreeView> {
    const res = await this.readAsOfCheckpoint(
      checkpointIdHex,
      encodeSubtreeReadQuery(componentIdHex, options),
    );
    return decodeSubtreeView(res.viewBytes);
  }

  /** Evaluates `1..=256` single read queries against a pinned checkpoint (`ADR-0030` Item 9). */
  async readBatchAsOfCheckpoint(
    checkpointIdHex: string,
    queries: readonly ReadQuerySingle[],
  ): Promise<readonly Uint8Array[]> {
    const res = await this.readAsOfCheckpoint(
      checkpointIdHex,
      encodeReadBatchQuery(queries),
    );
    return decodeReadBatchView(res.viewBytes);
  }

  /** Ephemeral reads can compare the returned hash without advancing the live document cursor. */
  async readQuery(
    query: ReadQuery,
    options?: { readonly preserveStateHash?: boolean },
  ): Promise<ArcaThinReadOutcome> {
    return this.readLiveBytes(encodeReadQuery(query), options?.preserveStateHash ?? false);
  }

  async readComponent(componentIdHex: string): Promise<ComponentView> {
    const res = await this.readQuery({ kind: "component", componentIdHex });
    return decodeComponentView(res.viewBytes);
  }

  async readChildren(target: PlacementTarget): Promise<readonly string[]> {
    const res = await this.readQuery({ kind: "children", target });
    return decodeComponentChildren(res.viewBytes);
  }

  async rootChildren(): Promise<readonly string[]> {
    return this.readChildren({ kind: "scopeRoot" });
  }

  async readText(textIdHex: string): Promise<TextView> {
    const res = await this.readQuery({ kind: "text", textIdHex });
    return decodeTextView(res.viewBytes);
  }

  async anchorAt(
    textIdHex: string,
    scalarIndex: number,
    association: AnchorAssociation,
  ): Promise<Uint8Array> {
    const result = await this.readQuery({ kind: "anchorAt", textIdHex, scalarIndex, association });
    return decodeAnchorAtView(result.viewBytes, textIdHex);
  }

  async resolveAnchor(anchorBytes: Uint8Array): Promise<number | null> {
    const result = await this.readQuery({ kind: "resolveAnchor", anchorBytes });
    return decodeResolveAnchorView(result.viewBytes);
  }

  async readCommentIds(): Promise<readonly string[]> {
    const res = await this.readQuery({ kind: "commentIds" });
    return decodeCommentIds(res.viewBytes);
  }

  async readComment(commentIdHex: string): Promise<CommentView> {
    const res = await this.readQuery({ kind: "comment", commentIdHex });
    return decodeCommentView(res.viewBytes);
  }

  async readRootTexts(): Promise<readonly string[]> {
    const res = await this.readQuery({ kind: "rootTexts" });
    return decodeRootTexts(res.viewBytes);
  }

  async resolveReference(
    componentIdHex: string,
    field: string,
  ): Promise<ReferenceResolutionView> {
    const res = await this.readQuery({
      kind: "resolveReference",
      componentIdHex,
      field,
    });
    return decodeReferenceResolutionView(res.viewBytes);
  }

  async effectiveRegistry(): Promise<readonly EffectiveRegistryEntryView[]> {
    const res = await this.readQuery({ kind: "effectiveRegistry" });
    return decodeEffectiveRegistryView(res.viewBytes);
  }

  /** Reads the canonical scope-policy state (read query 9, ADR-0027), or `null` when unset. */
  async readScopePolicy(): Promise<ScopePolicyState | null> {
    const res = await this.readQuery({ kind: "scopePolicy" });
    return decodeScopePolicyView(res.viewBytes);
  }

  /** Reads a component subtree in one query (read query `10`, `ADR-0029` Item 6; auto-reassembles >1 MiB streams). */
  async readSubtree(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<SubtreeView> {
    const res = await this.readBytes(encodeSubtreeReadQuery(componentIdHex, options));
    return decodeSubtreeView(res.viewBytes);
  }

  /** Reads a component subtree together with its canonical CBOR bytes and SHA-256 digest (`SubtreeHashEquals`). */
  async readSubtreeWithHash(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<{
    readonly stateHashHex: string;
    readonly viewBytes: Uint8Array;
    readonly subtreeHashHex: string;
    readonly view: SubtreeView;
  }> {
    const res = await this.readBytes(encodeSubtreeReadQuery(componentIdHex, options));
    return Object.freeze({
      stateHashHex: res.stateHashHex,
      viewBytes: res.viewBytes,
      subtreeHashHex: computeSubtreeViewHashHex(res.viewBytes),
      view: decodeSubtreeView(res.viewBytes),
    });
  }

  /** Reads the full document snapshot view in one query (read query `11`, `ADR-0029` Item 6; auto-reassembles >1 MiB streams). */
  async readDocument(options?: DocumentReadOptions): Promise<DocumentView> {
    const res = await this.readBytes(encodeDocumentReadQuery(options));
    return decodeDocumentView(res.viewBytes);
  }

  /**
   * Reads the full document view together with the atomic feed position (`ingestCursor`, `logIdHex`,
   * `globalFeedCursor`) at which the snapshot was taken (`0.1.0-alpha.5` Items 5 & 6).
   */
  async readDocumentWithCursor(
    options?: DocumentReadOptions,
  ): Promise<ArcaThinDocumentWithCursor> {
    const res = await this.readBytes(encodeDocumentReadQuery(options));
    return Object.freeze({
      view: decodeDocumentView(res.viewBytes),
      stateHashHex: res.stateHashHex,
      ...(res.ingestCursor !== undefined ? { ingestCursor: res.ingestCursor } : {}),
      ...(res.logIdHex !== undefined ? { logIdHex: res.logIdHex } : {}),
      ...(res.globalFeedCursor !== undefined
        ? { globalFeedCursor: res.globalFeedCursor }
        : {}),
    });
  }

  /** Evaluates `1..=256` single read queries against one consistent state snapshot (read query `12`, `ADR-0029` Item 6). */
  async readBatch(queries: readonly ReadQuerySingle[]): Promise<readonly Uint8Array[]> {
    const res = await this.readBytes(encodeReadBatchQuery(queries));
    return decodeReadBatchView(res.viewBytes);
  }

  /** Reads placement conflict diagnostics (read query `13`, `ADR-0029` Item 10). */
  async readPlacementDiagnostics(): Promise<readonly PlacementDiagnosticView[]> {
    const res = await this.readBytes(encodePlacementDiagnosticsQuery());
    return decodePlacementDiagnosticsView(res.viewBytes);
  }

  /** Reads room budget telemetry (`ReadRequest [2]`, `ADR-0029` Item 8). */
  async readBudgetReport(): Promise<BudgetReportView> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createReadBudgetReportFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const res = await this.sendReadFrame(requestId, frame, false, false);
    return decodeBudgetReportView(res.viewBytes);
  }

  /**
   * Fetches the durable old-to-new `SuccessorIdMap` for a sealed scope (`SuccessorIdMapRequest` 43 ->
   * `SuccessorIdMapResponse` 44 or streamed `ReadStreamStart`/`ReadStreamChunk` 31..32, `ADR-0029` Addition A).
   */
  async readSuccessorIdMap(): Promise<ArcaSuccessorIdMapOutcome> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createSuccessorIdMapRequestFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaSuccessorIdMapOutcome>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "successorIdMap",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  /**
   * Executes host command `19` (`SetScopePolicy`, ADR-0027) on the relay.
   * Authenticated relays require both `"write"` and `"structural"` ticket permissions.
   */
  async setScopePolicy(
    policy: ScopePolicyV1Input,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.executeStep(setScopePolicyStep(policy), {
      undoable: false,
      ...options,
    });
  }

  async readRegistryKeys(): Promise<readonly RegistryKey[]> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const frame = createReadRegistryKeysFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const res = await this.sendReadFrame(requestId, frame, true, false);
    return decodeRegistryKeys(res.viewBytes);
  }

  publishPresence(body: Uint8Array): void {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.actorIdHex === null
    ) {
      return;
    }
    const sequence = this.nextPresenceSequence;
    this.nextPresenceSequence += 1;
    const frame = createPresenceUpdateFrame({
      sessionIdHex: this.actorIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      sequence,
      body,
    });
    this.socket.send(encodeWireFrame(frame));
  }

  ping(): void {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.actorIdHex === null
    ) {
      return;
    }
    const frame = createPingFrame({
      sessionIdHex: this.actorIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId: this.allocateRequestId(),
    });
    this.socket.send(encodeWireFrame(frame));
  }

  /**
   * Sends a `Ping` frame with a fresh `requestId` and resolves with round-trip latency when
   * the matching `Pong` arrives, or rejects with `"Timeout"` / `"Disconnected"` (`0.1.0-alpha.5` Item 7).
   */
  pingAndWait(
    timeoutMs = DEFAULT_THIN_PING_TIMEOUT_MS,
  ): Promise<{ readonly rttMs: number }> {
    const sessionIdHex = this.ensureConnectedSession();
    const requestId = this.allocateRequestId();
    const sentAtMs = Date.now();
    const frame = createPingFrame({
      sessionIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      requestId,
    });
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    const effectiveTimeout =
      Number.isFinite(timeoutMs) && timeoutMs > 0
        ? Math.trunc(timeoutMs)
        : DEFAULT_THIN_PING_TIMEOUT_MS;
    return new Promise<{ readonly rttMs: number }>((resolve, reject) => {
      const timer = setTimeout(() => {
        const pending = this.pendingRequests.get(requestId);
        if (pending && pending.kind === "ping") {
          this.pendingRequests.delete(requestId);
          this.publish();
          pending.reject(
            createArcaError(
              "Timeout",
              `Thin client Ping request ${requestId} timed out after ${effectiveTimeout}ms`,
            ),
          );
        }
      }, effectiveTimeout);
      this.pendingRequests.set(requestId, {
        kind: "ping",
        sentAtMs,
        timer,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        clearTimeout(timer);
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  /** Returns the epoch ms timestamp of the last inbound frame, or `null` if none yet (`0.1.0-alpha.5` Item 7). */
  getLastInboundFrameAtMs(): number | null {
    return this.lastInboundFrameAtMs;
  }

  private ensureConnectedSession(): string {
    if (
      this.status !== "connected" ||
      !this.socket ||
      this.actorIdHex === null
    ) {
      throw createArcaError("Disconnected", "Thin client is not connected");
    }
    return this.actorIdHex;
  }

  private sendCommandFrame(
    requestId: number,
    frame: ArcaWireFrame,
    commandSource: "local" | "undo" | "redo" | "closeUndoGroup",
    refusedCommandCandidate: Uint8Array | null = null,
  ): Promise<ArcaThinCommandOutcome> {
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaThinCommandOutcome>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "command",
        commandSource,
        refusedCommandCandidate,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  private sendUndoMarkFrame(
    requestId: number,
    frame: ArcaWireFrame,
    commandSource: "createUndoMark" | "undoToMark",
  ): Promise<ArcaThinUndoMarkOutcome> {
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaThinUndoMarkOutcome>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "undoMark",
        commandSource,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  private sendLineageFrame(
    requestId: number,
    frame: ArcaWireFrame,
  ): Promise<ArcaScopeLineage> {
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaScopeLineage>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "lineage",
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  private sendReadFrame(
    requestId: number,
    frame: ArcaWireFrame,
    isRegistryKeys: boolean,
    preserveStateHash: boolean,
  ): Promise<ArcaThinReadOutcome> {
    const encoded = encodeWireFrame(frame);
    const ws = this.socket!;
    return new Promise<ArcaThinReadOutcome>((resolve, reject) => {
      this.pendingRequests.set(requestId, {
        kind: "read",
        isRegistryKeys,
        preserveStateHash,
        resolve,
        reject,
      });
      this.publish();
      try {
        ws.send(encoded);
      } catch (error) {
        this.pendingRequests.delete(requestId);
        this.publish();
        reject(error);
      }
    });
  }

  private handleInboundFrame(frame: ArcaWireFrame): void {
    if (
      frame.documentIdHex !== this.documentIdHex ||
      frame.scopeIdHex !== this.scopeIdHex
    ) {
      const err = createArcaError(
        "DocumentScopeMismatch",
        "Inbound frame document_id or scope_id mismatch",
      );
      this.failSession(err);
      return;
    }

    switch (frame.payload.kind) {
      case "commandResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound CommandResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "command") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        let patches: readonly Patch[];
        let created: readonly CreatedIdentity[];
        try {
          patches = decodePatchListV1(frame.payload.patchesBytes);
          created = decodeCreatedIdentities(frame.payload.createdBytes);
        } catch (error) {
          pending.reject(error);
          this.failSession(error);
          return;
        }
        this.tokenRefreshAttempts = 0;
        this.stateHashHex = frame.payload.stateHashHex;
        this.canUndo = frame.payload.canUndo;
        this.canRedo = frame.payload.canRedo;
        if (patches.some((p) => p.kindTag === 11)) {
          this.refreshRegistryKeysInBackground();
        }
        const outcome: ArcaThinCommandOutcome = Object.freeze({
          changeIdHex: frame.payload.changeIdHex,
          stateHashHex: frame.payload.stateHashHex,
          patchesBytes: frame.payload.patchesBytes,
          patches,
          createdBytes: frame.payload.createdBytes,
          created,
          canUndo: frame.payload.canUndo,
          canRedo: frame.payload.canRedo,
        });
        this.publish();
        if (
          frame.payload.changeIdHex !== null &&
          pending.commandSource !== "closeUndoGroup" &&
          this.actorIdHex !== null
        ) {
          this.emitPatchEvent({
            source: pending.commandSource,
            originActorIdHex: this.actorIdHex,
            changeIdsHex: Object.freeze([frame.payload.changeIdHex]),
            stateHashHex: frame.payload.stateHashHex,
            patchesBytes: frame.payload.patchesBytes,
            patches,
          });
        }
        pending.resolve(outcome);
        break;
      }
      case "undoMarkResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound UndoMarkResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "undoMark") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        let patches: readonly Patch[];
        try {
          patches = decodePatchListV1(frame.payload.patchesBytes);
        } catch (error) {
          pending.reject(error);
          this.failSession(error);
          return;
        }
        this.tokenRefreshAttempts = 0;
        this.stateHashHex = frame.payload.stateHashHex;
        this.canUndo = frame.payload.canUndo;
        this.canRedo = frame.payload.canRedo;
        if (patches.some((p) => p.kindTag === 11)) {
          this.refreshRegistryKeysInBackground();
        }
        const outcome: ArcaThinUndoMarkOutcome = Object.freeze({
          markId: frame.payload.markId,
          undoDepth: frame.payload.undoDepth,
          redoDepth: frame.payload.redoDepth,
          changeIdsHex: frame.payload.changeIdsHex,
          stateHashHex: frame.payload.stateHashHex,
          patchesBytes: frame.payload.patchesBytes,
          patches,
          canUndo: frame.payload.canUndo,
          canRedo: frame.payload.canRedo,
        });
        this.publish();
        if (
          pending.commandSource === "undoToMark" &&
          frame.payload.changeIdsHex.length > 0 &&
          this.actorIdHex !== null
        ) {
          this.emitPatchEvent({
            source: "undo",
            originActorIdHex: this.actorIdHex,
            changeIdsHex: frame.payload.changeIdsHex,
            stateHashHex: frame.payload.stateHashHex,
            patchesBytes: frame.payload.patchesBytes,
            patches,
          });
        }
        pending.resolve(outcome);
        break;
      }
      case "readResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound ReadResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "read") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        this.activeReadStreams.delete(frame.requestId);
        if (pending.isRegistryKeys) {
          try {
            this.registryKeys = decodeRegistryKeys(frame.payload.viewBytes);
          } catch (error) {
            pending.reject(error);
            this.failSession(error);
            return;
          }
        }
        this.tokenRefreshAttempts = 0;
        if (!pending.preserveStateHash) {
          this.stateHashHex = frame.payload.stateHashHex;
        }
        const outcome: ArcaThinReadOutcome = Object.freeze({
          stateHashHex: frame.payload.stateHashHex,
          viewBytes: frame.payload.viewBytes,
          ...(frame.payload.ingestCursor !== undefined &&
          frame.payload.ingestCursor !== null
            ? { ingestCursor: frame.payload.ingestCursor }
            : {}),
          ...(frame.payload.logIdHex !== undefined &&
          frame.payload.logIdHex !== null
            ? { logIdHex: frame.payload.logIdHex }
            : {}),
          ...(frame.payload.globalFeedCursor !== undefined &&
          frame.payload.globalFeedCursor !== null
            ? { globalFeedCursor: frame.payload.globalFeedCursor }
            : {}),
        });
        this.publish();
        pending.resolve(outcome);
        break;
      }
      case "readStreamStart": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound ReadStreamStart session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (
          !pending ||
          (pending.kind !== "read" && pending.kind !== "successorIdMap")
        ) {
          return;
        }
        if (this.activeReadStreams.has(frame.requestId)) {
          const err = createArcaError(
            "ProtocolError",
            "Duplicate ReadStreamStart for in-flight request",
          );
          this.failSession(err);
          return;
        }
        this.activeReadStreams.set(frame.requestId, {
          stateHashHex: frame.payload.stateHashHex,
          totalBytes: frame.payload.totalBytes,
          viewSha256Hex: frame.payload.viewSha256Hex,
          ...(frame.payload.ingestCursor !== undefined &&
          frame.payload.ingestCursor !== null
            ? { ingestCursor: frame.payload.ingestCursor }
            : {}),
          ...(frame.payload.logIdHex !== undefined &&
          frame.payload.logIdHex !== null
            ? { logIdHex: frame.payload.logIdHex }
            : {}),
          ...(frame.payload.globalFeedCursor !== undefined &&
          frame.payload.globalFeedCursor !== null
            ? { globalFeedCursor: frame.payload.globalFeedCursor }
            : {}),
          buffer: new Uint8Array(frame.payload.totalBytes),
          receivedBytes: 0,
        });
        break;
      }
      case "readStreamChunk": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound ReadStreamChunk session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const stream = this.activeReadStreams.get(frame.requestId);
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending) {
          return;
        }
        if (!stream) {
          this.pendingRequests.delete(frame.requestId);
          const err = createArcaError(
            "InvalidFrame",
            `Orphan ReadStreamChunk for request ${frame.requestId} without preceding ReadStreamStart`,
          );
          this.lastError = err.message;
          this.publish();
          pending.reject(err);
          return;
        }
        if (pending.kind !== "read" && pending.kind !== "successorIdMap") {
          this.activeReadStreams.delete(frame.requestId);
          this.pendingRequests.delete(frame.requestId);
          const err = createArcaError(
            "InvalidFrame",
            `Unexpected ReadStreamChunk for non-stream request ${frame.requestId}`,
          );
          this.lastError = err.message;
          this.publish();
          pending.reject(err);
          return;
        }
        if (
          frame.payload.offset !== stream.receivedBytes ||
          frame.payload.offset + frame.payload.data.byteLength > stream.totalBytes
        ) {
          const err = createArcaError(
            "ProtocolError",
            `ReadStreamChunk offset/length mismatch (offset=${frame.payload.offset}, received=${stream.receivedBytes}, len=${frame.payload.data.byteLength}, total=${stream.totalBytes})`,
          );
          this.failSession(err);
          return;
        }
        stream.buffer.set(frame.payload.data, frame.payload.offset);
        stream.receivedBytes += frame.payload.data.byteLength;
        if (!frame.payload.done) {
          return;
        }
        this.activeReadStreams.delete(frame.requestId);
        this.pendingRequests.delete(frame.requestId);
        if (stream.receivedBytes !== stream.totalBytes) {
          const err = createArcaError(
            "ProtocolError",
            `ReadStream truncated: expected ${stream.totalBytes} bytes, received ${stream.receivedBytes}`,
          );
          pending.reject(err);
          this.failSession(err);
          return;
        }
        const actualSha = sha256Hex(stream.buffer);
        if (actualSha !== stream.viewSha256Hex) {
          const err = createArcaError(
            "ChecksumMismatch",
            `ReadStream SHA-256 mismatch: expected ${stream.viewSha256Hex}, got ${actualSha}`,
          );
          pending.reject(err);
          this.failSession(err);
          return;
        }
        if (pending.kind === "read") {
          if (pending.isRegistryKeys) {
            try {
              this.registryKeys = decodeRegistryKeys(stream.buffer);
            } catch (error) {
              pending.reject(error);
              this.failSession(error);
              return;
            }
          }
          this.tokenRefreshAttempts = 0;
          if (!pending.preserveStateHash) {
            this.stateHashHex = stream.stateHashHex;
          }
          const outcome: ArcaThinReadOutcome = Object.freeze({
            stateHashHex: stream.stateHashHex,
            viewBytes: stream.buffer,
            ...(stream.ingestCursor !== undefined
              ? { ingestCursor: stream.ingestCursor }
              : {}),
            ...(stream.logIdHex !== undefined ? { logIdHex: stream.logIdHex } : {}),
            ...(stream.globalFeedCursor !== undefined
              ? { globalFeedCursor: stream.globalFeedCursor }
              : {}),
          });
          this.publish();
          pending.resolve(outcome);
        } else {
          let successorIdMap: ArcaSuccessorIdMap;
          try {
            successorIdMap = decodeSuccessorIdMap(stream.buffer);
          } catch (error) {
            pending.reject(error);
            this.failSession(error);
            return;
          }
          this.tokenRefreshAttempts = 0;
          const outcome: ArcaSuccessorIdMapOutcome = Object.freeze({
            sealedStateHashHex: stream.stateHashHex,
            successorDocumentIdHex:
              this.lineage?.seal?.successorDocumentIdHex ?? null,
            successorScopeIdHex:
              this.lineage?.seal?.successorScopeIdHex ?? null,
            mapBytes: stream.buffer,
            successorIdMap,
          });
          this.publish();
          pending.resolve(outcome);
        }
        break;
      }
      case "successorIdMapResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound SuccessorIdMapResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "successorIdMap") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        this.activeReadStreams.delete(frame.requestId);
        let successorIdMap: ArcaSuccessorIdMap;
        try {
          successorIdMap = decodeSuccessorIdMap(frame.payload.mapBytes);
        } catch (error) {
          pending.reject(error);
          this.failSession(error);
          return;
        }
        this.tokenRefreshAttempts = 0;
        const outcome: ArcaSuccessorIdMapOutcome = Object.freeze({
          sealedStateHashHex: frame.payload.sealedStateHashHex,
          successorDocumentIdHex: frame.payload.successorDocumentIdHex,
          successorScopeIdHex: frame.payload.successorScopeIdHex,
          mapBytes: frame.payload.mapBytes,
          successorIdMap,
        });
        this.publish();
        pending.resolve(outcome);
        break;
      }
      case "patchPush": {
        let patches: readonly Patch[];
        try {
          patches = decodePatchListV1(frame.payload.patchesBytes);
        } catch (error) {
          this.failSession(error);
          return;
        }
        this.stateHashHex = frame.payload.stateHashHex;
        if (patches.some((p) => p.kindTag === 11)) {
          this.refreshRegistryKeysInBackground();
        }
        this.publish();
        this.emitPatchEvent({
          source: "remote",
          originActorIdHex: frame.sessionIdHex,
          changeIdsHex: frame.payload.changeIdsHex,
          stateHashHex: frame.payload.stateHashHex,
          patchesBytes: frame.payload.patchesBytes,
          patches,
        });
        break;
      }
      case "scopeLineage": {
        const nextLineage: ArcaScopeLineage =
          frame.payload.successorIdMapBytes != null &&
          frame.payload.successorIdMap != null
            ? Object.freeze({
                predecessor: frame.payload.predecessor,
                seal: frame.payload.seal,
                successorIdMapBytes: frame.payload.successorIdMapBytes,
                successorIdMap: frame.payload.successorIdMap,
              })
            : Object.freeze({
                predecessor: frame.payload.predecessor,
                seal: frame.payload.seal,
              });
        if (frame.requestId === null) {
          this.lineage = nextLineage;
          this.publish();
          const sub = this.activeFeedSubscription;
          if (sub?.onLineage !== undefined) {
            try {
              sub.onLineage(nextLineage);
            } catch (error) {
              this.lastError = this.formatErrorMessage(error);
              this.publish();
            }
          }
          break;
        }
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound ScopeLineage response session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "lineage") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        this.tokenRefreshAttempts = 0;
        this.lineage = nextLineage;
        this.publish();
        pending.resolve(nextLineage);
        break;
      }
      case "planReapplyResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound PlanReapplyResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "planReapply") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        let plan: ArcaSuccessorReapplyPlan;
        try {
          plan = decodeSuccessorReapplyPlan(frame.payload.planBytes);
        } catch (error) {
          pending.reject(error);
          this.failSession(error);
          return;
        }
        this.tokenRefreshAttempts = 0;
        this.publish();
        pending.resolve(
          Object.freeze({
            plan,
            planBytes: frame.payload.planBytes,
          }),
        );
        break;
      }
      case "feedBatch": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound FeedBatch session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        const batch: ArcaFeedBatch = Object.freeze({
          entries: frame.payload.entries,
          nextCursor: frame.payload.nextCursor,
          caughtUp: frame.payload.caughtUp,
          stateHashHex: frame.payload.stateHashHex,
          ...(frame.payload.logIdHex !== undefined
            ? { logIdHex: frame.payload.logIdHex }
            : {}),
        });
        if (frame.requestId !== null) {
          const pending = this.pendingRequests.get(frame.requestId);
          if (
            !pending ||
            pending.kind !== "feedSubscribe" ||
            this.activeFeedSubscription !== pending.subscription
          ) {
            return;
          }
          this.tokenRefreshAttempts = 0;
          if (batch.caughtUp) {
            this.pendingRequests.delete(frame.requestId);
            pending.subscription.caughtUp = true;
            this.publish();
            try {
              pending.subscription.onBatch(batch);
            } catch (error) {
              if (this.activeFeedSubscription === pending.subscription) {
                this.activeFeedSubscription = null;
                if (this.status === "connected" && this.socket) {
                  void this.unsubscribeFeed().catch(() => {});
                }
                this.publish();
              }
              pending.reject(error);
              return;
            }
            pending.resolve(
              Object.freeze({
                status: "caughtUp" as const,
                batch,
                nextCursor: batch.nextCursor,
                stateHashHex: batch.stateHashHex,
                ...(batch.logIdHex !== undefined ? { logIdHex: batch.logIdHex } : {}),
              }),
            );
          } else {
            try {
              pending.subscription.onBatch(batch);
            } catch (error) {
              this.pendingRequests.delete(frame.requestId);
              if (this.activeFeedSubscription === pending.subscription) {
                this.activeFeedSubscription = null;
                if (this.status === "connected" && this.socket) {
                  void this.unsubscribeFeed().catch(() => {});
                }
              }
              this.publish();
              pending.reject(error);
              return;
            }
          }
        } else {
          const sub = this.activeFeedSubscription;
          if (sub !== null && sub.caughtUp) {
            try {
              sub.onBatch(batch);
            } catch (error) {
              this.lastError = this.formatErrorMessage(error);
              this.publish();
            }
          }
        }
        break;
      }
      case "feedCursorExpired": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound FeedCursorExpired session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "feedSubscribe") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        if (this.activeFeedSubscription === pending.subscription) {
          this.activeFeedSubscription = null;
        }
        this.tokenRefreshAttempts = 0;
        const expired: ArcaFeedCursorExpired = Object.freeze({
          prunedThroughCursor: frame.payload.prunedThroughCursor,
          latestCursor: frame.payload.latestCursor,
          stateHashHex: frame.payload.stateHashHex,
          ...(frame.payload.logIdHex !== undefined
            ? { logIdHex: frame.payload.logIdHex }
            : {}),
        });
        this.publish();
        try {
          pending.subscription.onCursorExpired?.(expired);
        } catch (error) {
          pending.reject(error);
          return;
        }
        pending.resolve(
          Object.freeze({
            status: "cursorExpired" as const,
            expired,
            prunedThroughCursor: expired.prunedThroughCursor,
            latestCursor: expired.latestCursor,
            stateHashHex: expired.stateHashHex,
            ...(expired.logIdHex !== undefined ? { logIdHex: expired.logIdHex } : {}),
          }),
        );
        break;
      }
      case "feedUnsubscribe": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound FeedUnsubscribe session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending || pending.kind !== "feedUnsubscribe") {
          return;
        }
        this.pendingRequests.delete(frame.requestId);
        if (
          this.activeFeedSubscription !== null &&
          this.activeFeedSubscription.subscribeRequestId <
            pending.unsubscribeRequestId
        ) {
          const staleSubReqId = this.activeFeedSubscription.subscribeRequestId;
          this.activeFeedSubscription = null;
          const staleSubPending = this.pendingRequests.get(staleSubReqId);
          if (staleSubPending && staleSubPending.kind === "feedSubscribe") {
            this.pendingRequests.delete(staleSubReqId);
            staleSubPending.reject(
              createArcaError(
                "Disconnected",
                "Feed subscription unsubscribed before reaching caught-up state",
              ),
            );
          }
        }
        this.tokenRefreshAttempts = 0;
        this.publish();
        pending.resolve();
        break;
      }
      case "checkpointResponse": {
        if (frame.sessionIdHex !== this.actorIdHex) {
          const err = createArcaError(
            "SessionMismatch",
            "Inbound CheckpointResponse session_id does not match assigned actor_id",
          );
          this.failSession(err);
          return;
        }
        if (frame.requestId === null) {
          return;
        }
        const pending = this.pendingRequests.get(frame.requestId);
        if (!pending) {
          return;
        }
        const resp = frame.payload.response;
        if (pending.kind === "checkpointCreate" && resp.kind === "created") {
          this.pendingRequests.delete(frame.requestId);
          this.tokenRefreshAttempts = 0;
          this.publish();
          pending.resolve(resp.checkpoint);
        } else if (pending.kind === "checkpointList" && resp.kind === "listed") {
          this.pendingRequests.delete(frame.requestId);
          this.tokenRefreshAttempts = 0;
          this.publish();
          pending.resolve([...resp.checkpoints]);
        } else if (
          pending.kind === "checkpointDelete" &&
          resp.kind === "deleted"
        ) {
          this.pendingRequests.delete(frame.requestId);
          this.tokenRefreshAttempts = 0;
          this.publish();
          pending.resolve(
            Object.freeze({
              checkpointIdHex: resp.checkpointIdHex,
              deleted: resp.deleted,
            }),
          );
        } else if (
          pending.kind === "checkpointCreate" ||
          pending.kind === "checkpointList" ||
          pending.kind === "checkpointDelete"
        ) {
          this.pendingRequests.delete(frame.requestId);
          const err = createArcaError(
            "ProtocolError",
            `Mismatched CheckpointResponse variant ${resp.kind} for ${pending.kind}`,
          );
          pending.reject(err);
          this.failSession(err);
        }
        break;
      }
      case "nack": {
        if (
          frame.requestId !== null &&
          !this.pendingRequests.has(frame.requestId) &&
          this.consumeSettledBulkTrailingNack(frame.requestId)
        ) {
          // Silently drop trailing Nacks from pipelined multi-frame executeBulkCommand
          // frames whose requestId already settled on the first Nack.
          return;
        }
        const error = createRelayNackError(frame.payload);
        const diag = `${frame.payload.code}: ${frame.payload.diagnostic}`;
        if (frame.payload.code === "DocumentSealed") {
          this.applyDocumentSealedDiagnostic(frame.payload.diagnostic);
        }
        const matchingPending =
          frame.requestId !== null && this.pendingRequests.has(frame.requestId)
            ? this.pendingRequests.get(frame.requestId)!
            : null;
        if (matchingPending !== null && frame.requestId !== null) {
          this.pendingRequests.delete(frame.requestId);
          this.activeReadStreams.delete(frame.requestId);
          if (
            matchingPending.kind === "command" &&
            matchingPending.pipelinedFrames !== undefined &&
            matchingPending.pipelinedFrames > 1
          ) {
            this.recordSettledBulkRequest(
              frame.requestId,
              matchingPending.pipelinedFrames - 1,
            );
          }
          if (
            matchingPending.kind === "feedSubscribe" &&
            this.activeFeedSubscription === matchingPending.subscription
          ) {
            this.activeFeedSubscription = null;
          }
          if (
            matchingPending.kind === "command" &&
            matchingPending.refusedCommandCandidate !== null &&
            (frame.payload.code === "LimitExceeded" ||
              frame.payload.code === "DocumentSealed")
          ) {
            this.refusedCommandList.push(
              new Uint8Array(matchingPending.refusedCommandCandidate),
            );
          }
        }
        if (frame.payload.code === "TokenExpired") {
          this.handleTokenExpiredNack(error, diag, matchingPending);
          return;
        }
        if (matchingPending !== null) {
          this.lastError = diag;
          this.publish();
          matchingPending.reject(error);
          return;
        }
        // Unsolicited terminal Nack (e.g. SlowConsumer, Forbidden).
        this.failSession(error, diag);
        break;
      }
      case "presenceUpdate": {
        if (recordPeerPresence(
          this.peerPresenceMap, this.peerPresenceSequences,
          frame.sessionIdHex, frame.payload.sequence, frame.payload.body,
        )) {
          this.publish();
        }
        break;
      }
      case "ping": {
        if (
          this.status === "connected" &&
          this.socket &&
          this.actorIdHex !== null
        ) {
          const pong = createPongFrame({
            sessionIdHex: this.actorIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
            requestId: frame.requestId,
          });
          this.socket.send(encodeWireFrame(pong));
        }
        break;
      }
      case "pong": {
        if (frame.requestId !== null) {
          const pending = this.pendingRequests.get(frame.requestId);
          if (pending && pending.kind === "ping") {
            this.pendingRequests.delete(frame.requestId);
            if (pending.timer !== null) {
              clearTimeout(pending.timer);
            }
            this.publish();
            pending.resolve(
              Object.freeze({
                rttMs: Math.max(0, Date.now() - pending.sentAtMs),
              }),
            );
          }
        }
        break;
      }
      case "close":
        this.teardownCloseFromServer();
        break;
      default:
        break;
    }
  }

  private refreshRegistryKeysInBackground(): void {
    void this.readRegistryKeys().catch((err: unknown) => {
      if (
        this.status !== "connected" ||
        (isArcaError(err) && err.code === "Disconnected")
      ) {
        return;
      }
      this.lastError = this.formatErrorMessage(err);
      this.publish();
    });
  }

  private cancelPendingReconnectTimer(): void {
    if (this.cancelReconnectTimer !== null) {
      const cancel = this.cancelReconnectTimer;
      this.cancelReconnectTimer = null;
      cancel();
    }
  }

  private teardownCurrentSocket(
    sendCloseFrame: boolean,
    closeCode: number,
    closeReason: string,
    pendingRequestError: unknown,
    pendingConnectError?: unknown,
  ): void {
    const ws = this.socket;
    const sessionIdHex = this.actorIdHex;
    const wasConnected = this.status === "connected";
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    if (this.pendingConnectReject) {
      const rejectConnect = this.pendingConnectReject;
      this.pendingConnectReject = null;
      rejectConnect(pendingConnectError ?? pendingRequestError);
    }
    this.rejectAllPendingRequests(pendingRequestError);
    if (ws) {
      if (sendCloseFrame && wasConnected && sessionIdHex !== null) {
        try {
          const closeFrame = createCloseFrame({
            sessionIdHex,
            documentIdHex: this.documentIdHex,
            scopeIdHex: this.scopeIdHex,
          });
          ws.send(encodeWireFrame(closeFrame));
        } catch {
          // Ignore send errors during teardown.
        }
      }
      try {
        ws.close(closeCode, closeReason);
      } catch {
        // Ignore close errors.
      }
    }
  }

  private startHeartbeatTimerIfConfigured(): void {
    this.stopHeartbeatTimer();
    if (
      this.activeHeartbeatIntervalMs === null &&
      this.activeSilentTimeoutMs === null
    ) {
      return;
    }
    const tickMs = Math.max(
      25,
      Math.min(
        this.activeHeartbeatIntervalMs ?? Number.POSITIVE_INFINITY,
        this.activeSilentTimeoutMs !== null
          ? Math.max(25, Math.floor(this.activeSilentTimeoutMs / 2))
          : Number.POSITIVE_INFINITY,
      ),
    );
    let lastPingSentAt = Date.now();
    this.heartbeatTimer = setInterval(() => {
      if (this.status !== "connected" || !this.socket || this.actorIdHex === null) {
        return;
      }
      const now = Date.now();
      if (
        this.activeHeartbeatIntervalMs !== null &&
        now - lastPingSentAt >= this.activeHeartbeatIntervalMs
      ) {
        lastPingSentAt = now;
        try {
          this.ping();
        } catch {
          // Ignore send error; socket drop handler will trigger.
        }
      }
      if (
        this.activeSilentTimeoutMs !== null &&
        this.lastInboundFrameAtMs !== null &&
        now - this.lastInboundFrameAtMs >= this.activeSilentTimeoutMs &&
        this.silenceNotifiedForLastInboundAt !== this.lastInboundFrameAtMs
      ) {
        this.silenceNotifiedForLastInboundAt = this.lastInboundFrameAtMs;
        try {
          this.activeOnConnectionSilent?.(
            Object.freeze({
              silentForMs: now - this.lastInboundFrameAtMs,
              lastInboundFrameAtMs: this.lastInboundFrameAtMs,
            }),
          );
        } catch {
          // Ignore callback error.
        }
      }
    }, tickMs);
  }

  private stopHeartbeatTimer(): void {
    if (this.heartbeatTimer !== null) {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }

  /** Starts a new ticket-renewal budget when the connection being lost had been stable. */
  private renewTicketBudgetAfterStableConnection(): void {
    if (wasStableConnection(this.connectedAtMs)) {
      this.tokenRefreshAttempts = 0;
    }
    this.connectedAtMs = null;
  }

  private handleUnexpectedDrop(
    ws: WebSocketLike,
    requestError: unknown,
    reason: string,
  ): void {
    this.stopHeartbeatTimer();
    this.renewTicketBudgetAfterStableConnection();
    if (this.socket === ws) {
      this.socket = null;
      if (this.detachSocketListeners) {
        this.detachSocketListeners();
        this.detachSocketListeners = null;
      }
      try {
        ws.close(1000, "reconnecting");
      } catch {
        // Ignore close errors.
      }
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.settledBulkRequestRemainingFrames.clear();
    this.canUndo = false;
    this.canRedo = false;
    this.actorIdHex = null;
    this.rejectAllPendingRequests(requestError);
    this.scheduleAutoReconnect(reason);
  }

  private scheduleAutoReconnect(reason: string, delayHintMs?: number | null): void {
    if (this.lastConnectUrl === null) {
      this.isReconnecting = false;
      this.isRefreshingToken = false;
      this.reconnectAttempt = 0;
      this.status = "failed";
      this.lastError = reason;
      this.publish();
      return;
    }
    if (this.cancelReconnectTimer !== null) {
      return;
    }
    const nextAttempt = this.reconnectAttempt + 1;
    if (nextAttempt > this.activeMaxReconnectAttempts) {
      this.isReconnecting = false;
      this.isRefreshingToken = false;
      this.reconnectAttempt = 0;
      this.status = "failed";
      this.lastError = reason;
      this.publish();
      return;
    }
    const baseDelayMs = Math.min(
      this.activeReconnectBaseDelayMs * 2 ** (nextAttempt - 1),
      this.activeReconnectMaxDelayMs,
    );
    const delayMs =
      delayHintMs !== undefined && delayHintMs !== null && delayHintMs > 0
        ? Math.min(Math.max(100, delayHintMs), this.activeReconnectMaxDelayMs)
        : baseDelayMs;
    const scheduledGen = this.connectGeneration;
    this.reconnectAttempt = nextAttempt;
    this.isReconnecting = true;
    this.status = "connecting";
    this.actorIdHex = null;
    this.lastError = reason;
    this.publish();
    if (this.connectGeneration !== scheduledGen) {
      return;
    }
    let firedSynchronously = false;
    const cancelHandle = this.activeRetryScheduler(() => {
      firedSynchronously = true;
      this.cancelReconnectTimer = null;
      if (this.connectGeneration !== scheduledGen) {
        return;
      }
      this.executeScheduledReconnect(scheduledGen);
    }, delayMs);
    if (!firedSynchronously && this.connectGeneration === scheduledGen) {
      this.cancelReconnectTimer = cancelHandle;
    }
  }

  private executeScheduledReconnect(scheduledGen: number): void {
    if (
      this.connectGeneration !== scheduledGen ||
      this.lastConnectUrl === null
    ) {
      return;
    }
    const url = this.lastConnectUrl;
    const attemptGen = (this.connectGeneration += 1);
    void this.attemptOpenAndHandshake(url, this.activeTicketProvider, attemptGen, {
      isReconnect: true,
      suppressFailPublish: true,
    }).catch((error: unknown) => {
      if (this.connectGeneration !== attemptGen) {
        return;
      }
      const disposition = this.consumeReconnectFailureDisposition(error);
      if (disposition === "retry") {
        const leaseHint =
          typeof error === "object" &&
          error !== null &&
          "retryAfterMs" in error &&
          typeof (error as ArcaRelayNackError).retryAfterMs === "number"
            ? (error as ArcaRelayNackError).retryAfterMs
            : null;
        this.scheduleAutoReconnect(this.formatErrorMessage(error), leaseHint);
      } else {
        this.isReconnecting = false;
        this.isRefreshingToken = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(error);
        this.publish();
      }
    });
  }

  private consumeReconnectFailureDisposition(
    error: unknown,
  ): "retry" | "terminal" {
    if (
      typeof error === "object" &&
      error !== null &&
      "nack" in error &&
      typeof (error as { nack?: { code?: unknown } }).nack?.code === "string"
    ) {
      const code = (error as ArcaRelayNackError).nack.code;
      if (isTransientNackCode(code)) {
        return "retry";
      }
      if (
        code === "TokenExpired" &&
        typeof this.activeTicketProvider === "function" &&
        this.tokenRefreshAttempts < this.activeMaxTokenRefreshAttempts
      ) {
        this.tokenRefreshAttempts += 1;
        return "retry";
      }
      return "terminal";
    }
    if (isArcaError(error)) {
      if (TERMINAL_THIN_RECONNECT_ERROR_CODES.has(error.code)) {
        return "terminal";
      }
      if (error.code === "TokenExpired") {
        if (
          typeof this.activeTicketProvider === "function" &&
          this.tokenRefreshAttempts < this.activeMaxTokenRefreshAttempts
        ) {
          this.tokenRefreshAttempts += 1;
          return "retry";
        }
        return "terminal";
      }
      return "retry";
    }
    return "retry";
  }

  private handleTokenExpiredNack(
    error: ArcaRelayNackError,
    diag: string,
    matchingPending: ThinPendingRequest | null,
  ): void {
    this.renewTicketBudgetAfterStableConnection();
    const canRefresh =
      typeof this.activeTicketProvider === "function" &&
      this.lastConnectUrl !== null &&
      !this.isRefreshingToken &&
      this.tokenRefreshAttempts < this.activeMaxTokenRefreshAttempts;

    if (!canRefresh) {
      this.failSession(error, diag);
      if (matchingPending !== null) {
        matchingPending.reject(error);
      }
      return;
    }

    this.tokenRefreshAttempts += 1;
    this.isRefreshingToken = true;
    this.isReconnecting = true;
    this.reconnectAttempt = this.tokenRefreshAttempts;
    this.cancelPendingReconnectTimer();

    const reconnectUrl = this.lastConnectUrl!;
    const ticketProvider = this.activeTicketProvider!;
    const generation = (this.connectGeneration += 1);

    const reconnectErr = createArcaError(
      "Disconnected",
      "Thin client reconnecting after TokenExpired",
    );
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.settledBulkRequestRemainingFrames.clear();
    this.canUndo = false;
    this.canRedo = false;
    this.actorIdHex = null;
    this.status = "connecting";
    this.lastError = diag;
    const remainingPending = [...this.pendingRequests.values()];
    this.pendingRequests.clear();
    this.activeReadStreams.clear();
    this.activeFeedSubscription = null;
    if (ws) {
      try {
        ws.close(1000, "token refresh");
      } catch {
        // Ignore close errors.
      }
    }
    this.publish();
    if (matchingPending !== null) {
      matchingPending.reject(error);
    }
    for (const pending of remainingPending) {
      pending.reject(reconnectErr);
    }

    if (this.connectGeneration !== generation) {
      return;
    }

    void this.attemptOpenAndHandshake(reconnectUrl, ticketProvider, generation, {
      isReconnect: true,
      suppressFailPublish: true,
    }).catch((refreshErr: unknown) => {
      if (this.connectGeneration !== generation) {
        return;
      }
      this.isRefreshingToken = false;
      if (
        this.activeAutoReconnect &&
        this.consumeReconnectFailureDisposition(refreshErr) === "retry"
      ) {
        this.reconnectAttempt = 0;
        this.scheduleAutoReconnect(this.formatErrorMessage(refreshErr));
      } else {
        this.isReconnecting = false;
        this.reconnectAttempt = 0;
        this.status = "failed";
        this.lastError = this.formatErrorMessage(refreshErr);
        this.publish();
      }
    });
  }

  private teardownCloseFromServer(): void {
    const closeErr = createArcaError(
      "Disconnected",
      "Relay closed thin client session before receiving response",
    );
    if (this.activeAutoReconnect && this.status === "connected" && this.socket) {
      this.handleUnexpectedDrop(
        this.socket,
        closeErr,
        "Relay closed thin client session",
      );
      return;
    }
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.settledBulkRequestRemainingFrames.clear();
    this.canUndo = false;
    this.canRedo = false;
    this.rejectAllPendingRequests(closeErr);
    if (ws) {
      try {
        ws.close(1000, "server close");
      } catch {
        // Ignore close errors.
      }
    }
    if (this.status === "connected") {
      this.status = "disconnected";
    }
    this.publish();
  }

  private failSession(error: unknown, fallbackReason?: string): void {
    this.stopHeartbeatTimer();
    this.cancelPendingReconnectTimer();
    this.isReconnecting = false;
    this.isRefreshingToken = false;
    this.reconnectAttempt = 0;
    const ws = this.socket;
    this.socket = null;
    if (this.detachSocketListeners) {
      this.detachSocketListeners();
      this.detachSocketListeners = null;
    }
    this.peerPresenceMap.clear();
    this.peerPresenceSequences.clear();
    this.settledBulkRequestRemainingFrames.clear();
    this.status = "failed";
    this.canUndo = false;
    this.canRedo = false;
    this.lastError = fallbackReason ?? this.formatErrorMessage(error);
    this.rejectAllPendingRequests(error);
    if (ws) {
      try {
        ws.close(1002, "protocol error");
      } catch {
        // Ignore close errors.
      }
    }
    this.publish();
  }

  private formatErrorMessage(error: unknown): string {
    return error instanceof Error
      ? error.message
      : typeof error === "object" && error !== null && "message" in error
        ? String((error as { message: unknown }).message)
        : String(error);
  }

  private recordSettledBulkRequest(
    requestId: number,
    remainingFrames: number,
  ): void {
    if (remainingFrames <= 0) {
      return;
    }
    if (!this.settledBulkRequestRemainingFrames.has(requestId)) {
      while (
        this.settledBulkRequestRemainingFrames.size >=
        MAX_TRACKED_SETTLED_BULK_REQUESTS
      ) {
        const oldest = this.settledBulkRequestRemainingFrames.keys().next().value;
        if (oldest === undefined) {
          break;
        }
        this.settledBulkRequestRemainingFrames.delete(oldest);
      }
    }
    this.settledBulkRequestRemainingFrames.set(requestId, remainingFrames);
  }

  private consumeSettledBulkTrailingNack(requestId: number): boolean {
    const remaining = this.settledBulkRequestRemainingFrames.get(requestId);
    if (remaining === undefined) {
      return false;
    }
    if (remaining <= 1) {
      this.settledBulkRequestRemainingFrames.delete(requestId);
    } else {
      this.settledBulkRequestRemainingFrames.set(requestId, remaining - 1);
    }
    return true;
  }

  private rejectAllPendingRequests(error: unknown): void {
    this.settledBulkRequestRemainingFrames.clear();
    this.activeReadStreams.clear();
    this.activeFeedSubscription = null;
    if (this.pendingRequests.size === 0) {
      return;
    }
    const entries = [...this.pendingRequests.values()];
    this.pendingRequests.clear();
    for (const pending of entries) {
      if (pending.kind === "ping" && pending.timer !== null) {
        clearTimeout(pending.timer);
      }
      pending.reject(error);
    }
  }

  private emitPatchEvent(event: ArcaThinPatchEvent): void {
    const frozen = Object.freeze(event);
    for (const listener of this.patchListeners) {
      listener(frozen);
    }
  }

  private allocateRequestId(): number {
    const id = this.nextRequestId;
    this.nextRequestId += 1;
    return id;
  }

  private applyDocumentSealedDiagnostic(diagnostic: string): void {
    const parsed = parseDocumentSealedDiagnostic(diagnostic);
    if (parsed === null) {
      return;
    }
    if (
      this.lineage?.seal !== null &&
      this.lineage?.seal !== undefined &&
      this.lineage.seal.successorDocumentIdHex ===
        parsed.successorDocumentIdHex &&
      this.lineage.seal.successorScopeIdHex === parsed.successorScopeIdHex &&
      this.lineage.seal.sealedHeadsHex.length > 0
    ) {
      return;
    }
    const seal: ArcaDocumentSeal = Object.freeze({
      successorDocumentIdHex: parsed.successorDocumentIdHex,
      successorScopeIdHex: parsed.successorScopeIdHex,
      sealedStateHashHex:
        parsed.sealedStateHashHex ?? this.stateHashHex ?? "0".repeat(64),
      sealedHeadsHex: this.lineage?.seal?.sealedHeadsHex ?? Object.freeze([]),
    });
    this.lineage =
      this.lineage?.successorIdMapBytes != null &&
      this.lineage?.successorIdMap != null
        ? Object.freeze({
            predecessor: this.lineage?.predecessor ?? null,
            seal,
            successorIdMapBytes: this.lineage.successorIdMapBytes,
            successorIdMap: this.lineage.successorIdMap,
          })
        : Object.freeze({
            predecessor: this.lineage?.predecessor ?? null,
            seal,
          });
  }

  private publish(): void {
    this.currentSnapshot = this.buildSnapshot();
    for (const listener of this.listeners) {
      listener();
    }
  }

  private buildSnapshot(): ArcaThinClientSnapshot {
    const peerPresence: Record<string, Uint8Array> = {};
    for (const [k, v] of this.peerPresenceMap.entries()) {
      peerPresence[k] = v;
    }
    const writerActorIdHex =
      this.status === "connected" && this.actorIdHex !== null
        ? this.activeActorMode === "service-writer"
          ? deriveServiceWriterActorId(this.documentIdHex, this.scopeIdHex)
          : this.actorIdHex
        : null;
    return Object.freeze({
      status: this.status,
      actorIdHex: this.actorIdHex,
      sessionIdHex: this.actorIdHex,
      writerActorIdHex,
      documentIdHex: this.documentIdHex,
      scopeIdHex: this.scopeIdHex,
      stateHashHex: this.stateHashHex,
      registryKeys: this.registryKeys,
      canUndo: this.canUndo,
      canRedo: this.canRedo,
      inFlightRequestCount: this.pendingRequests.size,
      peerPresence: Object.freeze(peerPresence),
      lastError: this.lastError,
      lineage: this.lineage,
      refusedCommands: Object.freeze(
        this.refusedCommandList.map((c) => new Uint8Array(c)),
      ),
      reconnectCount: this.reconnectCount,
      isReconnecting: this.isReconnecting,
      reconnectAttempt: this.reconnectAttempt,
      lastInboundFrameAtMs: this.lastInboundFrameAtMs,
    });
  }
}

export {
  exportThinClientToPlateDocument,
  flattenClassicPlateLists,
  importPlateDocumentToThinClient,
  manifestJsonToCborValue,
  nestClassicPlateLists,
  type CustomPlateBlockAdapter,
  type CustomPlateBlockImportPlan,
  type PlateDescendant,
  type PlateElement,
  type PlateExportOptions,
  type PlateImportOptions,
  type PlateImportResult,
  type PlateJsonPrimitive,
  type PlateJsonValue,
  type PlateListExportFormat,
  type PlateTextLeaf,
} from "./plate_bridge";
