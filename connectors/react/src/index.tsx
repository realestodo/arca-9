import React, {
  createContext,
  createElement,
  type ChangeEvent,
  type ReactNode,
  type SyntheticEvent,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import {
  ArcaDocumentSession,
  ArcaRelaySyncSession,
  ArcaRuntime,
  ArcaTextBridge,
  IMECompositionState,
  runConnectorConformanceSuite,
  type AnchorAssociation,
  type ApplyResult,
  type ArcaDocumentSeal,
  type ArcaDocumentSessionOptions,
  type ArcaDocumentSessionSnapshot,
  type ArcaError,
  type ArcaPatchStreamEvent,
  type ArcaPredecessorLink,
  type ArcaRelaySyncSnapshot,
  type ArcaSessionHashMode,
  type ArcaSuccessorIdMap,
  type ArcaSuccessorReapplyPlan,
  type BudgetReportSnapshot,
  type BudgetReportView,
  type BudgetUsageSnapshot,
  type CborValue,
  type ChartProjectionSnapshot,
  type CommandResult,
  type CommentStatus,
  type CommentView,
  type CommitResult,
  type ComponentView,
  type ConformanceVectorBundle,
  type ConnectorRuntimeFactory,
  type ConnectorVectorDigest,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type DeferredApplyResult,
  type DeferredCommitResult,
  type DocumentReadOptions,
  type DocumentView,
  type EffectiveRegistryEntryView,
  type HostPrecondition,
  type HostStepCommand,
  type InlineKind,
  type MarkBoundaryMode,
  type MarkValueInput,
  type MarkValueSpec,
  type Patch,
  type PlacementDiagnosticView,
  type PlacementTarget,
  type ProjectedDeferredApplyResult,
  type ProjectedDeferredCommitResult,
  type ReadQuerySingle,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type RegistryKey,
  type ReplaceFromSnapshotOptions,
  type RuntimeCommandSpec,
  type RuntimeIds,
  type ScalarRange,
  type ScopePolicyState,
  type ScopePolicyV1Input,
  type SeededSuccessorRuntimeResult,
  type SeededSuccessorSessionResult,
  type SelectionAffinity,
  type SelectionAnchorPair,
  type SessionApplyResult,
  type SessionChunkedCommitResult,
  type SessionCommitResult,
  type SessionUndoToMarkResult,
  type SnapshotArtifact,
  type SubtreeReadOptions,
  type SubtreeView,
  type TableProjectionSnapshot,
  type TextView,
  type TypingMarkSpec,
  type Utf16Range,
  type WasmRuntimeBindings,
} from "@arca9/collab";

export {
  ArcaDeviceActorLeaseManager,
  ArcaDocumentSession,
  ArcaRelaySyncSession,
  ArcaRuntime,
  ArcaTextBridge,
  ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
  ARCANINE_WS_SUBPROTOCOL,
  IMECompositionState,
  applyConnectorTextPatches,
  buildArcaWebSocketProtocols,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  computeSubtreeViewHashHex,
  computeTextViewHashHex,
  conditionalTransactionStep,
  createBrowserLocalStorageDeviceActorStorage,
  createMemoryDeviceActorLock,
  createMemoryDeviceActorStorage,
  createWebLocksDeviceActorLock,
  decodeBudgetReportView,
  decodeDocumentView,
  decodePlacementDiagnosticsView,
  decodeReadBatchView,
  decodeSubtreeView,
  decodeSuccessorIdMap,
  encodeHostConditionalTransaction,
  encodeSuccessorIdMap,
  extractCanonicalStateMetadata,
  extractSnapshotCoverage,
  extractSnapshotMetadata,
  initializeBrowserWasmBindings,
  initializeBrowserWasmBindingsSync,
  isArcaError,
  preconditionComponentLifecycle,
  preconditionFieldValueEquals,
  preconditionFrontierEquals,
  preconditionSlotChildrenEquals,
  preconditionStateHashEquals,
  preconditionSubtreeHashEquals,
  preconditionTextEquals,
  preconditionTextHashEquals,
  runConnectorConformanceSuite,
  dateValue,
  footnoteReferenceValue,
  inlineEquationValue,
  mentionValue,
  type AnchorAssociation,
  type ApplyResult,
  type ArcaActorMaxEntry,
  type ArcaCatchUpMode,
  type ArcaDeviceActorLease,
  type ArcaDeviceActorLock,
  type ArcaDeviceActorLockHandle,
  type ArcaDeviceActorOptions,
  type ArcaDeviceActorRecord,
  type ArcaDeviceActorRotationReason,
  type ArcaDeviceActorStorage,
  type ArcaDocumentSessionOptions,
  type ArcaDocumentSessionSnapshot,
  type ArcaError,
  type ArcaPatchStreamEvent,
  type ArcaRelayAckResult,
  type ArcaRelayConnectionStatus,
  type ArcaRelayConnectOptions,
  type ArcaRelayNackError,
  type ArcaRelayReconnectPolicy,
  type ArcaRelayRefreshOptions,
  type ArcaRelaySuccessorIdMapOutcome,
  type ArcaRelaySyncSessionOptions,
  type ArcaRelaySyncSnapshot,
  type ArcaResyncResult,
  type ArcaRoomTicketProvider,
  type ArcaSeedTextRunSpan,
  type ArcaSessionHashMode,
  type ArcaSuccessorIdMap,
  type ArcaTypingDelivery,
  type BudgetDimensionView,
  type BudgetMetricSnapshot,
  type BudgetReportSnapshot,
  type BudgetReportView,
  type BudgetTierName,
  type BudgetUsageSnapshot,
  type CborValue,
  type ChartPointProjection,
  type ChartProjectionSnapshot,
  type ChunkedCommitResult,
  type CommandResult,
  type CommentView,
  type CommitResult,
  type ComponentLifecycleExpected,
  type ComponentView,
  type ConformanceVectorBundle,
  type ConnectorRuntimeFactory,
  type ConnectorVectorDigest,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type DeferredApplyResult,
  type DeferredChunkedCommitResult,
  type DeferredCommitResult,
  type DeferredUndoToMarkResult,
  type DocumentReadOptions,
  type DocumentView,
  type EffectiveRegistryEntryView,
  type HostPrecondition,
  type HostStepCommand,
  type InlineKind,
  type MarkBoundaryMode,
  type MarkValueInput,
  type MarkValueSpec,
  type Patch,
  type PatchKind,
  type PlacementConflictReason,
  type PlacementDiagnosticView,
  type PlacementTarget,
  type ProjectedDeferredApplyResult,
  type ProjectedDeferredCommitResult,
  type ReadQuerySingle,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type RegistryKey,
  type ReplaceFromSnapshotOptions,
  type RuntimeCommandSpec,
  type RuntimeIds,
  type ScalarRange,
  type ScopePolicyState,
  type ScopePolicyV1Input,
  type SeededSuccessorRuntimeResult,
  type SeededSuccessorSessionResult,
  type SelectionAffinity,
  type SelectionAnchorPair,
  type SessionApplyResult,
  type SessionChunkedCommitResult,
  type SessionCommitResult,
  type SessionUndoToMarkResult,
  type SnapshotArtifact,
  type SnapshotCoverage,
  type SnapshotMetadata,
  type SubtreeReadOptions,
  type SubtreeView,
  type TableCellProjection,
  type TableProjectionSnapshot,
  type TableRowProjection,
  type TextView,
  type TypingMarkSpec,
  type UndoToMarkResult,
  type Utf16Range,
} from "@arca9/collab";

export interface SeededSuccessorStoreResult {
  readonly predecessor: ArcaPredecessorLink;
  readonly seedActorIdHex: string;
  readonly seedChanges: readonly Uint8Array[];
  readonly successorIdMapCbor: Uint8Array;
  readonly successorIdMap: ArcaSuccessorIdMap;
  readonly store: ArcaReactStore;
}

export type ArcaSnapshot = ArcaDocumentSessionSnapshot;

export interface Utf16ReplacementDiff {
  readonly startUtf16: number;
  readonly deleteLenUtf16: number;
  readonly insertedText: string;
}

/**
 * Computes the minimal single-span UTF-16 replacement diff transforming `previous`
 * into `next`, suitable for bridging DOM `<input>` / `<textarea>` value transitions
 * into `ArcaReactStore.replaceUtf16Range`.
 */
export function computeUtf16ReplacementDiff(
  previous: string,
  next: string,
): Utf16ReplacementDiff | null {
  if (previous === next) {
    return null;
  }
  const minLen = Math.min(previous.length, next.length);
  let prefix = 0;
  while (
    prefix < minLen &&
    previous.charCodeAt(prefix) === next.charCodeAt(prefix)
  ) {
    prefix += 1;
  }
  // Avoid splitting surrogate pairs at the prefix boundary
  if (
    prefix > 0 &&
    prefix < minLen &&
    previous.charCodeAt(prefix - 1) >= 0xd800 &&
    previous.charCodeAt(prefix - 1) <= 0xdbff
  ) {
    prefix -= 1;
  }

  let prevEnd = previous.length;
  let nextEnd = next.length;
  while (
    prevEnd > prefix &&
    nextEnd > prefix &&
    previous.charCodeAt(prevEnd - 1) === next.charCodeAt(nextEnd - 1)
  ) {
    prevEnd -= 1;
    nextEnd -= 1;
  }
  // Avoid splitting surrogate pairs at the suffix boundary
  if (
    prevEnd < previous.length &&
    previous.charCodeAt(prevEnd) >= 0xdc00 &&
    previous.charCodeAt(prevEnd) <= 0xdfff
  ) {
    prevEnd += 1;
    nextEnd += 1;
  }

  return Object.freeze({
    startUtf16: prefix,
    deleteLenUtf16: prevEnd - prefix,
    insertedText: next.slice(prefix, nextEnd),
  });
}

/**
 * Observable React store wrapping `ArcaDocumentSession`.
 *
 * Exposes the full connector semantic command surface, incremental UTF-16 patch
 * stream, `text-anchor-v1` selection remapping, SPEC-005 §13.3 empty-selection
 * typing attributes, extended grapheme navigation, selective local undo, and
 * outbound change queueing for `ArcaRelaySyncSession`.
 */
export class ArcaReactStore {
  public readonly session: ArcaDocumentSession;

  private constructor(session: ArcaDocumentSession) {
    this.session = session;
  }

  static create(
    ids: RuntimeIds,
    bindings?: WasmRuntimeBindings,
    options?: ArcaDocumentSessionOptions,
  ): ArcaReactStore {
    return new ArcaReactStore(ArcaDocumentSession.create(ids, bindings, options));
  }

  static fromSnapshot(
    snapshot: Uint8Array,
    actorIdHex: string,
    ids?: RuntimeIds,
    bindings?: WasmRuntimeBindings,
    options?: ArcaDocumentSessionOptions,
  ): ArcaReactStore {
    return new ArcaReactStore(
      ArcaDocumentSession.fromSnapshot(snapshot, actorIdHex, ids, bindings, options),
    );
  }

  static fromSession(session: ArcaDocumentSession): ArcaReactStore {
    return new ArcaReactStore(session);
  }

  subscribe = (listener: () => void): (() => void) =>
    this.session.subscribe(listener);

  subscribePatches = (
    listener: (event: ArcaPatchStreamEvent) => void,
  ): (() => void) => this.session.subscribePatches(listener);

  subscribeOutboundChanges = (
    listener: (changeBytes: Uint8Array) => void,
  ): (() => void) => this.session.subscribeOutboundChanges(listener);

  getSnapshot = (): ArcaSnapshot => this.session.getSnapshot();

  drainOutboundChanges(): Uint8Array[] {
    return this.session.drainOutboundChanges();
  }

  pendingOutboundChangeCount(): number {
    return this.session.pendingOutboundChangeCount();
  }

  /** Switches the local actor identity of the underlying session without altering replicated state. */
  setActor(actorIdHex: string): void {
    this.session.setActor(actorIdHex);
  }

  canUndoLocal(): boolean {
    return this.session.canUndoLocal();
  }

  insertText(
    textIdHex: string,
    scalarIndex: number,
    text: string,
  ): SessionCommitResult {
    return this.session.insertText(textIdHex, scalarIndex, text);
  }

  insertTextWithTypingMarks(
    textIdHex: string,
    scalarIndex: number,
    text: string,
  ): SessionCommitResult {
    return this.session.insertTextWithTypingMarks(textIdHex, scalarIndex, text);
  }

  replaceUtf16Range(
    textIdHex: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertStr: string,
  ): SessionCommitResult | null {
    return this.session.replaceUtf16Range(
      textIdHex,
      startUtf16,
      deleteLenUtf16,
      insertStr,
    );
  }

  deleteText(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
  ): SessionCommitResult {
    return this.session.deleteText(textIdHex, startScalar, endScalar);
  }

  setMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: MarkValueInput,
    boundaryMode: MarkBoundaryMode,
  ): SessionCommitResult {
    return this.session.setMark(
      textIdHex,
      startScalar,
      endScalar,
      key,
      value,
      boundaryMode,
    );
  }

  clearMark(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode: MarkBoundaryMode,
  ): SessionCommitResult {
    return this.session.clearMark(
      textIdHex,
      startScalar,
      endScalar,
      key,
      boundaryMode,
    );
  }

  createTextComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): SessionCommitResult {
    return this.session.createTextComment(
      textIdHex,
      startScalar,
      endScalar,
      body,
      createdBy,
      quotedContext,
    );
  }

  /**
   * Inserts one inline atom of `kind` at the visible gap `scalarIndex` (ADR-0024 decision 1): one
   * scalar, U+FFFC, with an immutable typed payload. The patches are `TextInserted` then
   * `InlineChanged`. The kind and the value are checked by the runtime with `InvalidRange`.
   */
  insertInline(
    textIdHex: string,
    scalarIndex: number,
    kind: InlineKind,
    value: CborValue,
  ): SessionCommitResult {
    return this.session.insertInline(textIdHex, scalarIndex, kind, value);
  }

  /** Inserts a mention (`ref`, and an optional `label`) at a visible gap. */
  insertMention(
    textIdHex: string,
    scalarIndex: number,
    ref: string,
    label?: string,
  ): SessionCommitResult {
    return this.session.insertMention(textIdHex, scalarIndex, ref, label);
  }

  /** Inserts a date at a visible gap. */
  insertDate(textIdHex: string, scalarIndex: number, value: string): SessionCommitResult {
    return this.session.insertDate(textIdHex, scalarIndex, value);
  }

  /** Inserts an inline equation (TeX source) at a visible gap. */
  insertInlineEquation(
    textIdHex: string,
    scalarIndex: number,
    tex: string,
  ): SessionCommitResult {
    return this.session.insertInlineEquation(textIdHex, scalarIndex, tex);
  }

  /** Inserts a footnote reference (the identifier of its footnote) at a visible gap. */
  insertFootnoteReference(
    textIdHex: string,
    scalarIndex: number,
    identifier: string,
  ): SessionCommitResult {
    return this.session.insertFootnoteReference(textIdHex, scalarIndex, identifier);
  }

  /**
   * Creates one root text (ADR-0022 decision 2.3, RT1) as one host-command change. The identity of
   * the text is derived by the runtime and read from `created` of the result as kind `rootText`: a
   * text exists only after this command, and a host never chooses a text identity.
   */
  createRootText(): SessionCommitResult {
    return this.session.createRootText();
  }

  /** Appends a paragraph at `blockIndex` among the attached text blocks (a host-command change). */
  createParagraph(blockIndex: number): SessionCommitResult {
    return this.session.createParagraph(blockIndex);
  }

  /** Appends a heading of `level` (1 to 6) at `blockIndex`. */
  createHeading(level: number, blockIndex: number): SessionCommitResult {
    return this.session.createHeading(level, blockIndex);
  }

  /** Creates a dataset; its identity is derived and read from `created` of the result. */
  createDataset(fields: readonly DatasetFieldSpec[]): SessionCommitResult {
    return this.session.createDataset(fields);
  }

  setDatasetCell(
    datasetIdHex: string,
    rowId: string,
    fieldId: string,
    value: DatasetCellValueSpec | string | number | bigint,
  ): SessionCommitResult {
    return this.session.setDatasetCell(datasetIdHex, rowId, fieldId, value);
  }

  createTableView(datasetIdHex: string): SessionCommitResult {
    return this.session.createTableView(datasetIdHex);
  }

  createChartView(
    datasetIdHex: string,
    labelFieldId: string,
    valueFieldId: string,
  ): SessionCommitResult {
    return this.session.createChartView(
      datasetIdHex,
      labelFieldId,
      valueFieldId,
    );
  }

  /** Creates a comment thread on a text range through the host command `CreateComment`. */
  createComment(
    textIdHex: string,
    startScalar: number,
    endScalar: number,
    body: string,
    createdBy: string,
    quotedContext?: string | null,
  ): SessionCommitResult {
    return this.session.createComment(
      textIdHex,
      startScalar,
      endScalar,
      body,
      createdBy,
      quotedContext,
    );
  }

  /** Appends one reply to a comment thread through the host command `AppendComment` (tag 17). */
  appendComment(commentIdHex: string, body: string, author: string): SessionCommitResult {
    return this.session.appendComment(commentIdHex, body, author);
  }

  /** Writes a comment thread's status through the host command `SetCommentStatus` (tag 18). */
  setCommentStatus(commentIdHex: string, status: CommentStatus): SessionCommitResult {
    return this.session.setCommentStatus(commentIdHex, status);
  }

  /** Resolves a comment thread through the host command `SetCommentStatus` (tag 18). */
  resolveComment(commentIdHex: string): SessionCommitResult {
    return this.session.resolveComment(commentIdHex);
  }

  /** Reopens a comment thread through the host command `SetCommentStatus` (tag 18). */
  reopenComment(commentIdHex: string): SessionCommitResult {
    return this.session.reopenComment(commentIdHex);
  }

  /** The executed state-profile set, read from the runtime. */
  stateProfiles(): readonly string[] {
    return this.session.stateProfiles();
  }

  beginTransaction(undoable = true): bigint {
    return this.session.beginTransaction(undoable);
  }

  executeCommand(
    txHandle: number | bigint,
    command: RuntimeCommandSpec,
  ): CommandResult {
    return this.session.executeCommand(txHandle, command);
  }

  /**
   * Runs one host step command (canonical CBOR in the closed `host-command` grammar; tag-14
   * batches are refused) inside the open transaction `txHandle`. The result lists the identities
   * created by the step so subsequent steps of the same transaction may reference them before
   * `commitTransaction(txHandle)` emits a single canonical `ChangeBody`.
   */
  executeHostCommand(
    txHandle: number | bigint,
    command: Uint8Array,
  ): CommandResult {
    return this.session.executeHostCommand(txHandle, command);
  }

  commitTransaction(txHandle: number | bigint): SessionCommitResult {
    return this.session.commitTransaction(txHandle);
  }

  commitTransactionChunked(txHandle: number | bigint): SessionChunkedCommitResult {
    return this.session.commitTransactionChunked(txHandle);
  }

  abortTransaction(txHandle: number | bigint): void {
    this.session.abortTransaction(txHandle);
  }

  transact(
    undoable: boolean,
    commands: readonly RuntimeCommandSpec[],
  ): SessionCommitResult {
    return this.session.transact(undoable, commands);
  }

  /**
   * Runs one host command (canonical CBOR in the closed `host-command` grammar) as one change.
   * It is the generic entry for every command that the sugar of this store does not cover, such
   * as appending a host definition (operation 131) or creating a component of any definition
   * (operation 129).
   */
  transactHostCommand(undoable: boolean, command: Uint8Array): SessionCommitResult {
    return this.session.transactHostCommand(undoable, command);
  }

  transactHostCommandChunked(
    undoable: boolean,
    command: Uint8Array,
  ): SessionChunkedCommitResult {
    return this.session.transactHostCommandChunked(undoable, command);
  }

  transactConditionalHostCommand(
    undoable: boolean,
    preconditions: readonly HostPrecondition[],
    steps: readonly HostStepCommand[],
  ): SessionCommitResult {
    return this.session.transactConditionalHostCommand(
      undoable,
      preconditions,
      steps,
    );
  }

  tombstoneSubtree(componentIdHex: string, undoable = true): SessionCommitResult {
    return this.session.tombstoneSubtree(componentIdHex, undoable);
  }

  tombstoneSubtreeChunked(
    componentIdHex: string,
    undoable = true,
  ): SessionChunkedCommitResult {
    return this.session.tombstoneSubtreeChunked(componentIdHex, undoable);
  }

  /** The keys of the effective registry (`registry-keys`), sorted by definition hash. */
  registryKeys(): readonly RegistryKey[] {
    return this.session.registryKeys();
  }

  readBytes(query: Uint8Array): Uint8Array { return this.session.readBytes(query); }

  /** The view of one component: its definition, lifecycle, fields, and slots. */
  readComponent(componentIdHex: string): ComponentView { return this.session.readComponent(componentIdHex); }

  /** The attached children of the scope root or of one slot, in order. */
  readChildren(target: PlacementTarget): readonly string[] { return this.session.readChildren(target); }

  /** Convenience helper returning the attached children of the scope root in order. */
  rootChildren(): readonly string[] { return this.session.rootChildren(); }

  /** The view of one text: visible text, mark ranges, and inline atoms, in Unicode scalar values. */
  readText(textIdHex: string): TextView { return this.session.readText(textIdHex); }

  /** The identities of every comment thread. */
  readCommentIds(): readonly string[] { return this.session.readCommentIds(); }

  /** The view of one comment thread: range, status, and messages in display order. */
  readComment(commentIdHex: string): CommentView { return this.session.readComment(commentIdHex); }

  /** The identities of the root texts. */
  readRootTexts(): readonly string[] { return this.session.readRootTexts(); }

  /** Resolves one declared reference field on `componentIdHex` (read query 7). */
  resolveReference(componentIdHex: string, field: string): ReferenceResolutionView {
    return this.session.resolveReference(componentIdHex, field);
  }

  /** Reads every definition in the effective registry sorted by definition hash (read query 8). */
  effectiveRegistry(): readonly EffectiveRegistryEntryView[] {
    return this.session.effectiveRegistry();
  }

  /** Reads the canonical scope-policy state (read query 9, ADR-0027), or `null` when unset. */
  readScopePolicy(): ScopePolicyState | null {
    return this.session.readScopePolicy();
  }

  readSubtree(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): SubtreeView {
    return this.session.readSubtree(componentIdHex, options);
  }

  readSubtreeWithHash(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): {
    readonly view: SubtreeView;
    readonly viewBytes: Uint8Array;
    readonly subtreeHashHex: string;
  } {
    return this.session.readSubtreeWithHash(componentIdHex, options);
  }

  readDocument(options?: DocumentReadOptions): DocumentView {
    return this.session.readDocument(options);
  }

  readBatch(queries: readonly ReadQuerySingle[]): readonly Uint8Array[] {
    return this.session.readBatch(queries);
  }

  readPlacementDiagnostics(): readonly PlacementDiagnosticView[] {
    return this.session.readPlacementDiagnostics();
  }

  budgetUsage(): BudgetUsageSnapshot {
    return this.session.budgetUsage();
  }

  budgetReport(): BudgetReportSnapshot {
    return this.session.budgetReport();
  }

  checkedBudgetReport(options?: {
    readonly exact?: boolean;
  }): BudgetReportSnapshot {
    return this.session.checkedBudgetReport(options);
  }

  exactBudgetReport(): BudgetReportSnapshot {
    return this.session.exactBudgetReport();
  }

  budgetReportCbor(): Uint8Array {
    return this.session.budgetReportCbor();
  }

  readBudgetReport(): BudgetReportView {
    return this.session.readBudgetReport();
  }

  lastErrorMessage(): string | null {
    return this.session.lastErrorMessage();
  }

  /**
   * Sets the document scope policy at genesis through host command `19` (`SetScopePolicy`, ADR-0027).
   * Requires `setAuthoringPrivileges(true)` on this local store.
   */
  setScopePolicy(policy: ScopePolicyV1Input, undoable = false): SessionCommitResult {
    return this.session.setScopePolicy(policy, undoable);
  }

  /**
   * Sets whether this local store holds structural authoring privilege (`ADR-0027`),
   * gating host command `19` (`SetScopePolicy`) and `scope_policy.protected_definitions`.
   */
  setAuthoringPrivileges(structural: boolean): void {
    this.session.setAuthoringPrivileges(structural);
  }

  /** Returns whether this local store currently holds structural authoring privilege. */
  hasStructuralPrivilege(): boolean {
    return this.session.hasStructuralPrivilege();
  }

  /**
   * Sets the default `ChangeMetadata.principal_id` stamped onto locally authored changes
   * (`SPEC-013`, `ADR-0029` §5.2). Passing `null` or an empty string clears the default principal.
   */
  setPrincipalId(principalId: string | null): void {
    this.session.setPrincipalId(principalId);
  }

  /** Returns the default `ChangeMetadata.principal_id` configured on this local store, if any. */
  principalId(): string | null {
    return this.session.principalId();
  }

  /** Sets the default `ChangeMetadata.origin` stamped on locally authored changes (`0.1.0-alpha.5` Item 9). */
  setOrigin(origin: string | null): void {
    this.session.setOrigin(origin);
  }

  /** Returns the default `ChangeMetadata.origin` configured on this local store, or `null` for `"local"`. */
  origin(): string | null {
    return this.session.origin();
  }

  /** Sets the default `acting_for` principal stamped on locally authored changes (`0.1.0-alpha.5` Item 9). */
  setActingFor(actingFor: string | null): void {
    this.session.setActingFor(actingFor);
  }

  /** Returns the default `acting_for` principal configured on this local store, if any. */
  actingFor(): string | null {
    return this.session.actingFor();
  }

  undoChange(targetChangeIdHex: string): SessionCommitResult {
    return this.session.undoChange(targetChangeIdHex);
  }

  undoLastLocalChange(): SessionCommitResult | null {
    return this.session.undoLastLocalChange();
  }

  /** Whether the runtime session undo stack holds an entry (native-abi 1.2, RM7a). */
  canUndo(): boolean {
    return this.session.canUndo();
  }

  /** Whether the runtime session redo stack holds an entry (native-abi 1.2, RM7a). */
  canRedo(): boolean {
    return this.session.canRedo();
  }

  /** Number of entries currently on the session undo stack (`ADR-0029` Item 10). */
  undoDepth(): number {
    return this.session.undoDepth();
  }

  /** Number of entries currently on the session redo stack (`ADR-0029` Item 10). */
  redoDepth(): number {
    return this.session.redoDepth();
  }

  /** Closes any open undo group and returns a monotonic `markId` (`ADR-0029` Item 10). */
  undoMark(): bigint {
    return this.session.undoMark();
  }

  /** Unwinds the session undo stack back to `markId` (`ADR-0029` Item 10). */
  undoToMark(markId: number | bigint): SessionUndoToMarkResult {
    return this.session.undoToMark(markId);
  }

  /** Ends the current runtime session undo entry (native-abi 1.2, RM7a). */
  closeUndoGroup(): void {
    this.session.closeUndoGroup();
  }

  /** Undoes the newest runtime session undo entry, or returns `null` (native-abi 1.2, RM7a). */
  undoSession(): SessionCommitResult | null {
    return this.session.undoSession();
  }

  /** Redoes the newest runtime session redo entry, or returns `null` (native-abi 1.2, RM7a). */
  redoSession(): SessionCommitResult | null {
    return this.session.redoSession();
  }

  applyChange(canonicalChange: Uint8Array): SessionApplyResult {
    return this.session.applyChange(canonicalChange);
  }

  applyChanges(changesOrCbor: readonly Uint8Array[] | Uint8Array): SessionApplyResult {
    return this.session.applyChanges(changesOrCbor);
  }

  selectionRevision(): number {
    return this.session.selectionRevision();
  }

  anchorAt(
    textIdHex: string,
    scalarIndex: number,
    association: AnchorAssociation,
  ): Uint8Array {
    return this.session.anchorAt(textIdHex, scalarIndex, association);
  }

  resolveAnchor(anchorBytes: Uint8Array): number {
    return this.session.resolveAnchor(anchorBytes);
  }

  captureSelectionAnchors(
    textIdHex: string,
    range: ScalarRange,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    return this.session.captureSelectionAnchors(textIdHex, range, affinity);
  }

  resolveSelectionAnchors(anchors: SelectionAnchorPair): ScalarRange {
    return this.session.resolveSelectionAnchors(anchors);
  }

  captureSelectionAnchorsUtf16(
    textIdHex: string,
    startUtf16: number,
    endUtf16: number,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    return this.session.captureSelectionAnchorsUtf16(
      textIdHex,
      startUtf16,
      endUtf16,
      affinity,
    );
  }

  resolveSelectionAnchorsUtf16(anchors: SelectionAnchorPair): Utf16Range {
    return this.session.resolveSelectionAnchorsUtf16(anchors);
  }

  setTrackedSelectionScalar(
    textIdHex: string,
    range: ScalarRange,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    return this.session.setTrackedSelectionScalar(textIdHex, range, affinity);
  }

  setTrackedSelectionUtf16(
    textIdHex: string,
    startUtf16: number,
    endUtf16: number,
    affinity: SelectionAffinity = "backward",
  ): SelectionAnchorPair {
    return this.session.setTrackedSelectionUtf16(
      textIdHex,
      startUtf16,
      endUtf16,
      affinity,
    );
  }

  trackedSelectionScalar(textIdHex: string): ScalarRange {
    return this.session.trackedSelectionScalar(textIdHex);
  }

  trackedSelectionUtf16(textIdHex: string): Utf16Range {
    return this.session.trackedSelectionUtf16(textIdHex);
  }

  moveCaretLeftByGrapheme(textIdHex: string): ScalarRange {
    return this.session.moveCaretLeftByGrapheme(textIdHex);
  }

  moveCaretRightByGrapheme(textIdHex: string): ScalarRange {
    return this.session.moveCaretRightByGrapheme(textIdHex);
  }

  deleteBackwardByGrapheme(textIdHex: string): SessionCommitResult | null {
    return this.session.deleteBackwardByGrapheme(textIdHex);
  }

  deleteForwardByGrapheme(textIdHex: string): SessionCommitResult | null {
    return this.session.deleteForwardByGrapheme(textIdHex);
  }

  setTypingMark(
    key: string,
    value: MarkValueSpec | boolean | number | bigint | string,
    boundaryMode: MarkBoundaryMode = "Expanding",
  ): void {
    this.session.setTypingMark(key, value, boundaryMode);
  }

  clearTypingMark(key: string): void {
    this.session.clearTypingMark(key);
  }

  clearAllTypingMarks(): void {
    this.session.clearAllTypingMarks();
  }

  typingMarks(): readonly TypingMarkSpec[] {
    return this.session.typingMarks();
  }

  resolveCommentRange(commentIdHex: string): ScalarRange {
    return this.session.resolveCommentRange(commentIdHex);
  }

  textBlockOrder(): readonly string[] {
    return this.session.textBlockOrder();
  }

  tableProjection(viewIdHex: string): TableProjectionSnapshot {
    return this.session.tableProjection(viewIdHex);
  }

  chartProjection(viewIdHex: string): ChartProjectionSnapshot {
    return this.session.chartProjection(viewIdHex);
  }

  snapshot(): SnapshotArtifact {
    return this.session.snapshot();
  }

  versionSummary(): {
    readonly actorMax: readonly {
      readonly actorIdHex: string;
      readonly sequence: number;
    }[];
    readonly headsHex: readonly string[];
  } {
    return this.session.versionSummary();
  }

  replaceFromSnapshot(
    snapshotBytes: Uint8Array,
    tailChanges: readonly Uint8Array[] = [],
    localChangesToReapply: readonly Uint8Array[] = [],
    options?: ReplaceFromSnapshotOptions,
  ): {
    readonly snapshotStateHashHex: string;
    readonly tailStateHashHex: string;
    readonly finalStateHashHex: string;
  } {
    return this.session.replaceFromSnapshot(
      snapshotBytes,
      tailChanges,
      localChangesToReapply,
      options,
    );
  }

  sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
  ): ArcaDocumentSeal {
    return this.session.sealDocument(
      successorDocumentIdHex,
      successorScopeIdHex,
    );
  }

  isSealed(): boolean {
    return this.session.isSealed();
  }

  sealInfo(): ArcaDocumentSeal | null {
    return this.session.sealInfo();
  }

  genesisPredecessorLink(): ArcaPredecessorLink | null {
    return this.session.genesisPredecessorLink();
  }

  seedSuccessor(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    localActorIdHex: string,
  ): SeededSuccessorStoreResult {
    const seeded = this.session.seedSuccessor(
      successorDocumentIdHex,
      successorScopeIdHex,
      localActorIdHex,
    );
    return Object.freeze({
      predecessor: seeded.predecessor,
      seedActorIdHex: seeded.seedActorIdHex,
      seedChanges: seeded.seedChanges,
      successorIdMapCbor: seeded.successorIdMapCbor,
      successorIdMap: seeded.successorIdMap,
      store: ArcaReactStore.fromSession(seeded.session),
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
    return this.session.planRefusedChangesReapplication(
      successorDocumentIdHex,
      successorScopeIdHex,
      refusedChanges,
    );
  }

  planRefusedCommandsReapplication(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    refusedCommands: readonly Uint8Array[],
  ): {
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  } {
    return this.session.planRefusedCommandsReapplication(
      successorDocumentIdHex,
      successorScopeIdHex,
      refusedCommands,
    );
  }

  applyReapplyPlan(
    planOrBytes: ArcaSuccessorReapplyPlan | Uint8Array,
    options?: {
      readonly undoable?: boolean;
      readonly undoGroup?: string | null;
    },
  ): readonly CommitResult[] {
    return this.session.applyReapplyPlan(planOrBytes, options);
  }

  stateHashHex(): string {
    return this.session.stateHashHex();
  }

  visibleText(textIdHex: string): string {
    return this.session.visibleText(textIdHex);
  }

  isDisposed(): boolean {
    return this.session.isDisposed();
  }

  free(): void {
    this.session.free();
  }

  [Symbol.dispose](): void {
    this.free();
  }
}

/**
 * Runs the 29-vector F1 cross-language conformance suite through `ArcaReactStore`
 * (verifying that the React store surface preserves every command, transaction,
 * patch projection, anchor resolution, undo, and `KernelStateHash` invariant).
 */
export function runReactConnectorConformanceSuite(
  bundle: ConformanceVectorBundle,
  bindings?: WasmRuntimeBindings,
): ConnectorVectorDigest[] {
  const reactStoreFactory: ConnectorRuntimeFactory = {
    create(ids: RuntimeIds): ArcaRuntime {
      const store = ArcaReactStore.create(ids, bindings, { hashMode: "eager" });
      return store as unknown as ArcaRuntime;
    },
    fromSnapshot(snapshotBytes: Uint8Array, actorIdHex: string): ArcaRuntime {
      const store = ArcaReactStore.fromSnapshot(
        snapshotBytes,
        actorIdHex,
        undefined,
        bindings,
        { hashMode: "eager" },
      );
      return store as unknown as ArcaRuntime;
    },
  };
  return runConnectorConformanceSuite(bundle, reactStoreFactory);
}

const ArcaRuntimeContext = createContext<ArcaReactStore | null>(null);

export interface ArcaRuntimeProviderProps {
  readonly store: ArcaReactStore;
  readonly children: ReactNode;
}

export function ArcaRuntimeProvider({
  store,
  children,
}: ArcaRuntimeProviderProps): React.ReactElement {
  return createElement(ArcaRuntimeContext.Provider, { value: store }, children);
}

export function useArcaRuntime(overrideStore?: ArcaReactStore): ArcaReactStore {
  const contextStore = useContext(ArcaRuntimeContext);
  const store = overrideStore ?? contextStore;
  if (!store) {
    throw new Error(
      "ArcaRuntimeProvider is required before using Arca-9 React hooks",
    );
  }
  return store;
}

export function useArcaSnapshot(overrideStore?: ArcaReactStore): ArcaSnapshot {
  const store = useArcaRuntime(overrideStore);
  return useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    store.getSnapshot,
  );
}

export function useArcaText(
  textIdHex: string,
  overrideStore?: ArcaReactStore,
): string {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const normalizedTextId = textIdHex.toLowerCase();
  const cacheRef = useRef<{
    readonly store: ArcaReactStore;
    readonly revision: number;
    readonly key: string;
    readonly value: string;
  } | null>(null);
  const cached = cacheRef.current;
  if (
    cached !== null &&
    cached.store === store &&
    cached.revision === snapshot.revision &&
    cached.key === normalizedTextId
  ) {
    return cached.value;
  }
  const value = store.visibleText(normalizedTextId);
  cacheRef.current = {
    store,
    revision: snapshot.revision,
    key: normalizedTextId,
    value,
  };
  return value;
}

/**
 * Subscribes to incremental UTF-16 `ArcaPatchStreamEvent` emissions (`TextInserted`,
 * `TextDeleted`, `MarksChanged`, etc.) from `ArcaReactStore`.
 */
export function useArcaPatchStream(
  onPatch: (event: ArcaPatchStreamEvent) => void,
  overrideStore?: ArcaReactStore,
): void {
  const store = useArcaRuntime(overrideStore);
  const callbackRef = useRef(onPatch);
  callbackRef.current = onPatch;

  useEffect(() => {
    return store.subscribePatches((event) => {
      callbackRef.current(event);
    });
  }, [store]);
}

export interface ArcaSelectionAnchorsHookResult {
  readonly scalarSelection: ScalarRange;
  readonly utf16Selection: Utf16Range;
  readonly setScalarSelection: (
    range: ScalarRange,
    affinity?: SelectionAffinity,
  ) => SelectionAnchorPair;
  readonly setUtf16Selection: (
    startUtf16: number,
    endUtf16: number,
    affinity?: SelectionAffinity,
  ) => SelectionAnchorPair;
  readonly captureAnchors: (
    range: ScalarRange,
    affinity?: SelectionAffinity,
  ) => SelectionAnchorPair;
  readonly resolveAnchors: (anchors: SelectionAnchorPair) => ScalarRange;
  readonly moveCaretLeft: () => ScalarRange;
  readonly moveCaretRight: () => ScalarRange;
  readonly deleteBackward: () => SessionCommitResult | null;
  readonly deleteForward: () => SessionCommitResult | null;
}

/**
 * Tracks and resolves `text-anchor-v1` selection anchors for `textIdHex` across
 * local and remote concurrent edits.
 */
export function useArcaSelectionAnchors(
  textIdHex: string,
  overrideStore?: ArcaReactStore,
): ArcaSelectionAnchorsHookResult {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const [localTick, setLocalTick] = useState(0);
  const normalizedTextId = textIdHex.toLowerCase();

  const setScalarSelection = useCallback(
    (range: ScalarRange, affinity: SelectionAffinity = "backward") => {
      const pair = store.setTrackedSelectionScalar(
        normalizedTextId,
        range,
        affinity,
      );
      setLocalTick((t) => t + 1);
      return pair;
    },
    [store, normalizedTextId],
  );

  const setUtf16Selection = useCallback(
    (
      startUtf16: number,
      endUtf16: number,
      affinity: SelectionAffinity = "backward",
    ) => {
      const pair = store.setTrackedSelectionUtf16(
        normalizedTextId,
        startUtf16,
        endUtf16,
        affinity,
      );
      setLocalTick((t) => t + 1);
      return pair;
    },
    [store, normalizedTextId],
  );

  const captureAnchors = useCallback(
    (range: ScalarRange, affinity: SelectionAffinity = "backward") =>
      store.captureSelectionAnchors(normalizedTextId, range, affinity),
    [store, normalizedTextId],
  );

  const resolveAnchors = useCallback(
    (anchors: SelectionAnchorPair) => store.resolveSelectionAnchors(anchors),
    [store],
  );

  const moveCaretLeft = useCallback(() => {
    const r = store.moveCaretLeftByGrapheme(normalizedTextId);
    setLocalTick((t) => t + 1);
    return r;
  }, [store, normalizedTextId]);

  const moveCaretRight = useCallback(() => {
    const r = store.moveCaretRightByGrapheme(normalizedTextId);
    setLocalTick((t) => t + 1);
    return r;
  }, [store, normalizedTextId]);

  const deleteBackward = useCallback(
    () => store.deleteBackwardByGrapheme(normalizedTextId),
    [store, normalizedTextId],
  );

  const deleteForward = useCallback(
    () => store.deleteForwardByGrapheme(normalizedTextId),
    [store, normalizedTextId],
  );

  const selRev = store.selectionRevision();
  const cacheRef = useRef<{
    readonly store: ArcaReactStore;
    readonly revision: number;
    readonly selRev: number;
    readonly localTick: number;
    readonly key: string;
    readonly value: ArcaSelectionAnchorsHookResult;
  } | null>(null);
  const cached = cacheRef.current;
  if (
    cached !== null &&
    cached.store === store &&
    cached.revision === snapshot.revision &&
    cached.selRev === selRev &&
    cached.localTick === localTick &&
    cached.key === normalizedTextId
  ) {
    return cached.value;
  }

  const value: ArcaSelectionAnchorsHookResult = Object.freeze({
    scalarSelection: store.trackedSelectionScalar(normalizedTextId),
    utf16Selection: store.trackedSelectionUtf16(normalizedTextId),
    setScalarSelection,
    setUtf16Selection,
    captureAnchors,
    resolveAnchors,
    moveCaretLeft,
    moveCaretRight,
    deleteBackward,
    deleteForward,
  });
  cacheRef.current = {
    store,
    revision: snapshot.revision,
    selRev,
    localTick,
    key: normalizedTextId,
    value,
  };
  return value;
}

export function useArcaTextBlockOrder(
  overrideStore?: ArcaReactStore,
): readonly string[] {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const cacheRef = useRef<{
    readonly store: ArcaReactStore;
    readonly revision: number;
    readonly value: readonly string[];
  } | null>(null);
  const cached = cacheRef.current;
  if (
    cached !== null &&
    cached.store === store &&
    cached.revision === snapshot.revision
  ) {
    return cached.value;
  }
  const raw = store.textBlockOrder();
  const value = Object.isFrozen(raw) ? raw : Object.freeze([...raw]);
  cacheRef.current = {
    store,
    revision: snapshot.revision,
    value,
  };
  return value;
}

export function useArcaRootChildren(
  overrideStore?: ArcaReactStore,
): readonly string[] {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const cacheRef = useRef<{
    readonly store: ArcaReactStore;
    readonly revision: number;
    readonly value: readonly string[];
  } | null>(null);
  const cached = cacheRef.current;
  if (
    cached !== null &&
    cached.store === store &&
    cached.revision === snapshot.revision
  ) {
    return cached.value;
  }
  const raw = store.rootChildren();
  const value = Object.isFrozen(raw) ? raw : Object.freeze([...raw]);
  cacheRef.current = {
    store,
    revision: snapshot.revision,
    value,
  };
  return value;
}

export function useArcaCommentRange(
  commentIdHex: string,
  overrideStore?: ArcaReactStore,
): ScalarRange {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const normalizedCommentId = commentIdHex.toLowerCase();
  const cacheRef = useRef<{
    readonly store: ArcaReactStore;
    readonly revision: number;
    readonly key: string;
    readonly value: ScalarRange;
  } | null>(null);
  const cached = cacheRef.current;
  if (
    cached !== null &&
    cached.store === store &&
    cached.revision === snapshot.revision &&
    cached.key === normalizedCommentId
  ) {
    return cached.value;
  }
  const value = store.resolveCommentRange(normalizedCommentId);
  cacheRef.current = {
    store,
    revision: snapshot.revision,
    key: normalizedCommentId,
    value,
  };
  return value;
}

export function useArcaTableProjection(
  viewIdHex: string,
  overrideStore?: ArcaReactStore,
): TableProjectionSnapshot {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const normalizedViewId = viewIdHex.toLowerCase();
  const cacheRef = useRef<{
    readonly store: ArcaReactStore;
    readonly revision: number;
    readonly key: string;
    readonly value: TableProjectionSnapshot;
  } | null>(null);
  const cached = cacheRef.current;
  if (
    cached !== null &&
    cached.store === store &&
    cached.revision === snapshot.revision &&
    cached.key === normalizedViewId
  ) {
    return cached.value;
  }
  const value = store.tableProjection(normalizedViewId);
  cacheRef.current = {
    store,
    revision: snapshot.revision,
    key: normalizedViewId,
    value,
  };
  return value;
}

export function useArcaChartProjection(
  viewIdHex: string,
  overrideStore?: ArcaReactStore,
): ChartProjectionSnapshot {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const normalizedViewId = viewIdHex.toLowerCase();
  const cacheRef = useRef<{
    readonly store: ArcaReactStore;
    readonly revision: number;
    readonly key: string;
    readonly value: ChartProjectionSnapshot;
  } | null>(null);
  const cached = cacheRef.current;
  if (
    cached !== null &&
    cached.store === store &&
    cached.revision === snapshot.revision &&
    cached.key === normalizedViewId
  ) {
    return cached.value;
  }
  const value = store.chartProjection(normalizedViewId);
  cacheRef.current = {
    store,
    revision: snapshot.revision,
    key: normalizedViewId,
    value,
  };
  return value;
}

/**
 * Subscribes a React component to an `ArcaRelaySyncSession` using `useSyncExternalStore`.
 */
export function useArcaRelaySync(
  syncSession: ArcaRelaySyncSession,
): ArcaRelaySyncSnapshot {
  return useSyncExternalStore(
    syncSession.subscribe,
    syncSession.getSnapshot,
    syncSession.getSnapshot,
  );
}

export interface ArcaTextProps {
  readonly textIdHex: string;
  readonly store?: ArcaReactStore;
  readonly as?: keyof React.JSX.IntrinsicElements;
}

export function ArcaText({
  textIdHex,
  store,
  as = "span",
}: ArcaTextProps): React.ReactElement {
  return createElement(
    as,
    { "data-arca-text-id": textIdHex },
    useArcaText(textIdHex, store),
  );
}

export interface ArcaCollaborativeEditorProps {
  readonly textIdHex: string;
  readonly store?: ArcaReactStore;
  readonly className?: string;
  readonly placeholder?: string;
  readonly disabled?: boolean;
  readonly "data-testid"?: string;
  readonly onPatch?: (event: ArcaPatchStreamEvent) => void;
}

/**
 * Collaborative `<textarea>` renderer helper that:
 * 1. Consumes incremental UTF-16 projections and patch events from `ArcaReactStore`,
 * 2. Buffers uncommitted IME preedit text via `IMECompositionState` during
 *    `compositionstart` / `compositionupdate` so zero CRDT operations are emitted
 *    until `compositionend`,
 * 3. Remaps the user's DOM selection range via `text-anchor-v1` across concurrent
 *    remote changes.
 */
export function ArcaCollaborativeEditor({
  textIdHex,
  store: overrideStore,
  className,
  placeholder,
  disabled,
  "data-testid": testId,
  onPatch,
}: ArcaCollaborativeEditorProps): React.ReactElement {
  const store = useArcaRuntime(overrideStore);
  const snapshot = useArcaSnapshot(store);
  const committedText = store.visibleText(textIdHex);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const imeRef = useRef<IMECompositionState>(new IMECompositionState());
  const imeReplacementAnchorsRef = useRef<SelectionAnchorPair | null>(null);
  const committedTextRef = useRef<string>(committedText);
  committedTextRef.current = committedText;
  const [composingDraft, setComposingDraft] = useState<string | null>(null);
  const lastRemappedRevisionRef = useRef<number>(snapshot.revision);

  useEffect(() => {
    if (!onPatch) {
      return undefined;
    }
    return store.subscribePatches(onPatch);
  }, [store, onPatch]);

  // Remap DOM selection after committed revision updates when not in IME composition
  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el || imeRef.current.isComposing) {
      return;
    }
    if (lastRemappedRevisionRef.current !== snapshot.revision) {
      lastRemappedRevisionRef.current = snapshot.revision;
      const remapped = store.trackedSelectionUtf16(textIdHex);
      try {
        el.setSelectionRange(remapped.start, remapped.start + remapped.len);
      } catch {
        // Ignore DOM selection errors on detached elements.
      }
    }
  }, [snapshot.revision, store, textIdHex]);

  const syncDomSelection = useCallback(
    (target: HTMLTextAreaElement) => {
      if (imeRef.current.isComposing) {
        return;
      }
      const start = target.selectionStart ?? 0;
      const end = target.selectionEnd ?? start;
      store.setTrackedSelectionUtf16(textIdHex, start, end);
    },
    [store, textIdHex],
  );

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) {
      return undefined;
    }
    const onNativeSelect = () => {
      syncDomSelection(el);
    };
    const onNativeCompositionStart = (event: globalThis.CompositionEvent) => {
      const currentCommitted = store.visibleText(textIdHex);
      const startUtf16 = el.selectionStart ?? 0;
      const endUtf16 = el.selectionEnd ?? startUtf16;
      const scalarRange = ArcaTextBridge.utf16RangeToScalarRange(
        currentCommitted,
        startUtf16,
        endUtf16,
      );
      imeReplacementAnchorsRef.current = store.captureSelectionAnchors(
        textIdHex,
        scalarRange,
        "backward",
      );
      imeRef.current.startComposition(scalarRange, event.data ?? "");
      setComposingDraft(imeRef.current.previewText(currentCommitted));
    };
    const onNativeCompositionUpdate = (event: globalThis.CompositionEvent) => {
      const currentCommitted = store.visibleText(textIdHex);
      imeRef.current.updateComposition(event.data ?? "");
      setComposingDraft(imeRef.current.previewText(currentCommitted));
    };
    const onNativeCompositionEnd = (event: globalThis.CompositionEvent) => {
      const currentCommitted = store.visibleText(textIdHex);
      const remappedRange = imeReplacementAnchorsRef.current
        ? store.resolveSelectionAnchors(imeReplacementAnchorsRef.current)
        : null;
      imeReplacementAnchorsRef.current = null;
      const payload = imeRef.current.commitComposition(
        event.data !== undefined ? event.data : undefined,
      );
      const finalValue = el.value;
      setComposingDraft(null);
      if (payload) {
        const targetRange = remappedRange ?? payload.replacementRangeScalar;
        if (
          payload.committedText.length > 0 ||
          targetRange.endScalar > targetRange.startScalar
        ) {
          const utf16Range = ArcaTextBridge.scalarRangeToUtf16Range(
            currentCommitted,
            targetRange,
          );
          store.replaceUtf16Range(
            textIdHex,
            utf16Range.start,
            utf16Range.len,
            payload.committedText,
          );
          return;
        }
        if (event.data === "") {
          return;
        }
      }
      const diff = computeUtf16ReplacementDiff(currentCommitted, finalValue);
      if (diff) {
        store.replaceUtf16Range(
          textIdHex,
          diff.startUtf16,
          diff.deleteLenUtf16,
          diff.insertedText,
        );
      }
    };

    el.addEventListener("select", onNativeSelect);
    el.addEventListener("compositionstart", onNativeCompositionStart);
    el.addEventListener("compositionupdate", onNativeCompositionUpdate);
    el.addEventListener("compositionend", onNativeCompositionEnd);
    return () => {
      el.removeEventListener("select", onNativeSelect);
      el.removeEventListener("compositionstart", onNativeCompositionStart);
      el.removeEventListener("compositionupdate", onNativeCompositionUpdate);
      el.removeEventListener("compositionend", onNativeCompositionEnd);
    };
  }, [store, syncDomSelection, textIdHex]);

  const handleSelect = useCallback(
    (event: SyntheticEvent<HTMLTextAreaElement>) => {
      syncDomSelection(event.currentTarget);
    },
    [syncDomSelection],
  );

  const handleChange = useCallback(
    (event: ChangeEvent<HTMLTextAreaElement>) => {
      const nextValue = event.currentTarget.value;
      const nativeEvent = event.nativeEvent as InputEvent | undefined;
      if (imeRef.current.isComposing || nativeEvent?.isComposing) {
        setComposingDraft(nextValue);
        return;
      }
      const liveCommitted = store.visibleText(textIdHex);
      const diff = computeUtf16ReplacementDiff(liveCommitted, nextValue);
      if (diff) {
        store.replaceUtf16Range(
          textIdHex,
          diff.startUtf16,
          diff.deleteLenUtf16,
          diff.insertedText,
        );
      }
    },
    [store, textIdHex],
  );

  const displayedValue = useMemo(
    () => (composingDraft !== null ? composingDraft : committedText),
    [composingDraft, committedText],
  );

  return createElement("textarea", {
    ref: textareaRef,
    "data-arca-editor-text-id": textIdHex,
    "data-arca-composing": composingDraft !== null ? "true" : "false",
    "data-testid": testId,
    className,
    placeholder,
    disabled,
    value: displayedValue,
    onChange: handleChange,
    onSelect: handleSelect,
  });
}

export interface ArcaTableViewProps {
  readonly viewIdHex: string;
  readonly store?: ArcaReactStore;
  readonly className?: string;
}

/**
 * Declarative renderer helper for an ArcaNine `TableProjectionSnapshot`.
 */
export function ArcaTableView({
  viewIdHex,
  store,
  className,
}: ArcaTableViewProps): React.ReactElement {
  const projection = useArcaTableProjection(viewIdHex, store);
  return createElement(
    "table",
    {
      "data-arca-table-view-id": viewIdHex,
      "data-arca-dataset-id": projection.datasetIdHex,
      className,
    },
    createElement(
      "thead",
      null,
      createElement(
        "tr",
        null,
        ...projection.fields.map((field) =>
          createElement(
            "th",
            { key: field.fieldId, "data-field-type": field.fieldType },
            field.fieldId,
          ),
        ),
      ),
    ),
    createElement(
      "tbody",
      null,
      ...projection.rows.map((row) =>
        createElement(
          "tr",
          { key: row.rowId, "data-row-id": row.rowId },
          ...row.cells.map((cell) =>
            createElement(
              "td",
              { key: cell.fieldId, "data-cell-kind": cell.kind },
              cell.value === null ? "" : String(cell.value),
            ),
          ),
        ),
      ),
    ),
  );
}

export * from "./thin_client";
export * from "./blocks";
