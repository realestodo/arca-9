import React, {
  createContext,
  createElement,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import {
  ArcaThinClient,
  createArcaError,
  isArcaError,
  type ArcaCheckpointDeleteResult,
  type ArcaCheckpointMetadata,
  type ArcaError,
  type ArcaFeedSubscribeOptions,
  type ArcaFeedSubscribeResult,
  type ArcaRelayConnectionStatus,
  type ArcaScopeLineage,
  type ArcaSealFromCheckpointOptions,
  type ArcaSealPreconditions,
  type ArcaSuccessorIdMapOutcome,
  type ArcaSuccessorReapplyPlan,
  type ArcaThinBulkCommandOptions,
  type ArcaThinClientOptions,
  type ArcaThinClientSnapshot,
  type ArcaThinCommandOptions,
  type ArcaThinCommandOutcome,
  type ArcaThinConnectOptions,
  type ArcaThinDocumentWithCursor,
  type ArcaThinPatchEvent,
  type ArcaThinReadOutcome,
  type ArcaThinRefreshOptions,
  type ArcaThinUndoMarkOutcome,
  type BudgetReportView,
  type CommentView,
  type ComponentView,
  type DocumentReadOptions,
  type DocumentView,
  type EffectiveRegistryEntryView,
  type HostPrecondition,
  type HostStepCommand,
  type Patch,
  type PlacementDiagnosticView,
  type PlacementTarget,
  type ReadQuery,
  type ReadQuerySingle,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type RegistryKey,
  type ScopePolicyState,
  type ScopePolicyV1Input,
  type SubtreeReadOptions,
  type SubtreeView,
  type TextView,
} from "@arca9/collab/client";

export * from "@arca9/collab/client";

export interface ArcaThinReactSnapshot {
  readonly clientSnapshot: ArcaThinClientSnapshot;
  readonly revision: number;
  readonly lastPatchEvent: ArcaThinPatchEvent | null;
  readonly status: ArcaRelayConnectionStatus;
  readonly actorIdHex: string | null;
  readonly writerActorIdHex: string | null;
  readonly stateHashHex: string | null;
  readonly registryKeys: readonly RegistryKey[];
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly lineage: ArcaScopeLineage | null;
  readonly refusedCommands: readonly Uint8Array[];
  readonly reconnectCount: number;
  readonly isReconnecting: boolean;
  readonly reconnectAttempt: number;
}

export type ArcaThinReactStoreSnapshot = ArcaThinReactSnapshot;

/**
 * WASM-free observable React store wrapping `ArcaThinClient`.
 */
export class ArcaThinReactStore {
  public readonly client: ArcaThinClient;
  private readonly listeners = new Set<() => void>();
  private readonly unsubscribeClient: () => void;
  private readonly unsubscribePatches: () => void;
  private revision = 0;
  private lastPatchEvent: ArcaThinPatchEvent | null = null;
  private currentSnapshot: ArcaThinReactSnapshot;

  constructor(clientOrOptions: ArcaThinClient | ArcaThinClientOptions) {
    this.client =
      clientOrOptions instanceof ArcaThinClient
        ? clientOrOptions
        : new ArcaThinClient(clientOrOptions);
    this.currentSnapshot = this.buildSnapshot(this.client.getSnapshot());

    this.unsubscribeClient = this.client.subscribe(() => {
      this.revision += 1;
      this.currentSnapshot = this.buildSnapshot(this.client.getSnapshot());
      this.notifyListeners();
    });

    this.unsubscribePatches = this.client.subscribePatches((event) => {
      this.lastPatchEvent = event;
      this.revision += 1;
      this.currentSnapshot = this.buildSnapshot(this.client.getSnapshot());
      this.notifyListeners();
    });
  }

  static create(options: ArcaThinClientOptions): ArcaThinReactStore {
    return new ArcaThinReactStore(new ArcaThinClient(options));
  }

  static fromClient(client: ArcaThinClient): ArcaThinReactStore {
    return new ArcaThinReactStore(client);
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  subscribePatches = (
    listener: (event: ArcaThinPatchEvent) => void,
  ): (() => void) => this.client.subscribePatches(listener);

  getSnapshot = (): ArcaThinReactSnapshot => this.currentSnapshot;

  connect(
    url: string,
    options?: ArcaThinConnectOptions,
  ): Promise<ArcaThinClientSnapshot> {
    return this.client.connect(url, options);
  }

  refreshAndReconnect(
    options?: ArcaThinRefreshOptions,
  ): Promise<ArcaThinClientSnapshot> {
    return this.client.refreshAndReconnect(options);
  }

  disconnect(): void {
    this.client.disconnect();
  }

  dispose(): void {
    this.unsubscribeClient();
    this.unsubscribePatches();
    this.client.disconnect();
    this.listeners.clear();
  }

  executeHostCommandBytes(
    commandBytes: Uint8Array,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.executeHostCommandBytes(commandBytes, options);
  }

  executeStep(
    step: HostStepCommand,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.executeStep(step, options);
  }

  executeTransaction(
    steps: readonly HostStepCommand[],
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.executeTransaction(steps, options);
  }

  executeConditionalTransaction(
    preconditions: readonly HostPrecondition[],
    steps: readonly HostStepCommand[],
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.executeConditionalTransaction(
      preconditions,
      steps,
      options,
    );
  }

  executeBulkCommand(
    commandBytes: Uint8Array,
    options?: ArcaThinBulkCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.executeBulkCommand(commandBytes, options);
  }

  tombstoneSubtree(
    componentIdHex: string,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.tombstoneSubtree(componentIdHex, options);
  }

  undo(): Promise<ArcaThinCommandOutcome> {
    return this.client.undo();
  }

  redo(): Promise<ArcaThinCommandOutcome> {
    return this.client.redo();
  }

  closeUndoGroup(): Promise<ArcaThinCommandOutcome> {
    return this.client.closeUndoGroup();
  }

  undoMark(): Promise<ArcaThinUndoMarkOutcome> {
    return this.client.undoMark();
  }

  undoToMark(markId: number | bigint): Promise<ArcaThinUndoMarkOutcome> {
    return this.client.undoToMark(markId);
  }

  clearRefusedCommands(): void {
    this.client.clearRefusedCommands();
  }

  sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    options?: ArcaSealPreconditions,
  ): Promise<ArcaScopeLineage> {
    return this.client.sealDocument(
      successorDocumentIdHex,
      successorScopeIdHex,
      options,
    );
  }

  /**
   * Seals the current scope and seeds a successor scope from a named pinned checkpoint
   * (`SealFromCheckpointRequest` 41 -> `ScopeLineage` 23, `ADR-0030` Item 9 + `0.1.0-alpha.5` Items 12 & 13).
   */
  sealFromCheckpoint(
    checkpointIdHex: string,
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
    options?: ArcaSealFromCheckpointOptions,
  ): Promise<ArcaScopeLineage> {
    return this.client.sealFromCheckpoint(
      checkpointIdHex,
      successorDocumentIdHex,
      successorScopeIdHex,
      options,
    );
  }

  /** Subscribes to the per-scope protocol cursor change feed (`ADR-0030` Item 5). */
  subscribeFeed(
    options: ArcaFeedSubscribeOptions,
  ): Promise<ArcaFeedSubscribeResult> {
    return this.client.subscribeFeed(options);
  }

  /** Unsubscribes from the change feed and awaits the server's ordered barrier (`ADR-0030` Item 5). */
  unsubscribeFeed(): Promise<void> {
    return this.client.unsubscribeFeed();
  }

  /** Creates a named pinned checkpoint (`ADR-0030` Item 9). */
  createCheckpoint(label: string): Promise<ArcaCheckpointMetadata> {
    return this.client.createCheckpoint(label);
  }

  /** Lists all named pinned checkpoints for the current scope (`ADR-0030` Item 9). */
  listCheckpoints(): Promise<ArcaCheckpointMetadata[]> {
    return this.client.listCheckpoints();
  }

  /** Deletes (unpins) a named checkpoint idempotently (`ADR-0030` Item 9). */
  deleteCheckpoint(
    checkpointIdHex: string,
  ): Promise<ArcaCheckpointDeleteResult> {
    return this.client.deleteCheckpoint(checkpointIdHex);
  }

  /** Evaluates a canonical `read-query` CBOR payload off-room against a pinned checkpoint (`ADR-0030` Item 9). */
  readAsOfCheckpoint(
    checkpointIdHex: string,
    queryBytes: Uint8Array,
  ): Promise<ArcaThinReadOutcome> {
    return this.client.readAsOfCheckpoint(checkpointIdHex, queryBytes);
  }

  readQueryAsOfCheckpoint(
    checkpointIdHex: string,
    query: ReadQuery,
  ): Promise<ArcaThinReadOutcome> {
    return this.client.readQueryAsOfCheckpoint(checkpointIdHex, query);
  }

  /** Reads the full document snapshot view as of a pinned checkpoint (`ADR-0030` Item 9). */
  readDocumentAsOfCheckpoint(
    checkpointIdHex: string,
    options?: DocumentReadOptions,
  ): Promise<DocumentView> {
    return this.client.readDocumentAsOfCheckpoint(checkpointIdHex, options);
  }

  /** Reads a component subtree view as of a pinned checkpoint (`ADR-0030` Item 9). */
  readSubtreeAsOfCheckpoint(
    checkpointIdHex: string,
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<SubtreeView> {
    return this.client.readSubtreeAsOfCheckpoint(
      checkpointIdHex,
      componentIdHex,
      options,
    );
  }

  /** Evaluates `1..=256` single read queries against a pinned checkpoint (`ADR-0030` Item 9). */
  readBatchAsOfCheckpoint(
    checkpointIdHex: string,
    queries: readonly ReadQuerySingle[],
  ): Promise<readonly Uint8Array[]> {
    return this.client.readBatchAsOfCheckpoint(checkpointIdHex, queries);
  }

  queryLineage(): Promise<ArcaScopeLineage> {
    return this.client.queryLineage();
  }

  planRefusedCommandsReapplication(
    commands?: readonly Uint8Array[],
  ): Promise<{
    readonly plan: ArcaSuccessorReapplyPlan;
    readonly planBytes: Uint8Array;
  }> {
    return this.client.planRefusedCommandsReapplication(commands);
  }

  executeReapplyPlan(
    planOrBytes: ArcaSuccessorReapplyPlan | Uint8Array,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.executeReapplyPlan(planOrBytes, options);
  }

  readBytes(queryBytes: Uint8Array): Promise<ArcaThinReadOutcome> {
    return this.client.readBytes(queryBytes);
  }

  readQuery(query: ReadQuery): Promise<ArcaThinReadOutcome> {
    return this.client.readQuery(query);
  }

  readComponent(componentIdHex: string): Promise<ComponentView> {
    return this.client.readComponent(componentIdHex);
  }

  readChildren(target: PlacementTarget): Promise<readonly string[]> {
    return this.client.readChildren(target);
  }

  rootChildren(): Promise<readonly string[]> {
    return this.client.rootChildren();
  }

  readText(textIdHex: string): Promise<TextView> {
    return this.client.readText(textIdHex);
  }

  readCommentIds(): Promise<readonly string[]> {
    return this.client.readCommentIds();
  }

  readComment(commentIdHex: string): Promise<CommentView> {
    return this.client.readComment(commentIdHex);
  }

  readRootTexts(): Promise<readonly string[]> {
    return this.client.readRootTexts();
  }

  resolveReference(
    componentIdHex: string,
    field: string,
  ): Promise<ReferenceResolutionView> {
    return this.client.resolveReference(componentIdHex, field);
  }

  effectiveRegistry(): Promise<readonly EffectiveRegistryEntryView[]> {
    return this.client.effectiveRegistry();
  }

  /** Reads the canonical scope-policy state (read query 9, ADR-0027), or `null` when unset. */
  readScopePolicy(): Promise<ScopePolicyState | null> {
    return this.client.readScopePolicy();
  }

  readSubtree(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<SubtreeView> {
    return this.client.readSubtree(componentIdHex, options);
  }

  readSubtreeWithHash(
    componentIdHex: string,
    options?: SubtreeReadOptions,
  ): Promise<{
    readonly view: SubtreeView;
    readonly viewBytes: Uint8Array;
    readonly subtreeHashHex: string;
    readonly stateHashHex: string;
  }> {
    return this.client.readSubtreeWithHash(componentIdHex, options);
  }

  readDocument(options?: DocumentReadOptions): Promise<DocumentView> {
    return this.client.readDocument(options);
  }

  readDocumentWithCursor(
    options?: DocumentReadOptions,
  ): Promise<ArcaThinDocumentWithCursor> {
    return this.client.readDocumentWithCursor(options);
  }

  pingAndWait(timeoutMs?: number): Promise<{ readonly rttMs: number }> {
    return this.client.pingAndWait(timeoutMs);
  }

  readBatch(queries: readonly ReadQuerySingle[]): Promise<readonly Uint8Array[]> {
    return this.client.readBatch(queries);
  }

  readPlacementDiagnostics(): Promise<readonly PlacementDiagnosticView[]> {
    return this.client.readPlacementDiagnostics();
  }

  readBudgetReport(): Promise<BudgetReportView> {
    return this.client.readBudgetReport();
  }

  readSuccessorIdMap(): Promise<ArcaSuccessorIdMapOutcome> {
    return this.client.readSuccessorIdMap();
  }

  /**
   * Executes host command `19` (`SetScopePolicy`, ADR-0027) on the relay.
   * Authenticated relays require both `"write"` and `"structural"` ticket permissions.
   */
  setScopePolicy(
    policy: ScopePolicyV1Input,
    options?: ArcaThinCommandOptions,
  ): Promise<ArcaThinCommandOutcome> {
    return this.client.setScopePolicy(policy, options);
  }

  readRegistryKeys(): Promise<readonly RegistryKey[]> {
    return this.client.readRegistryKeys();
  }

  publishPresence(body: Uint8Array): void {
    this.client.publishPresence(body);
  }

  ping(): void {
    this.client.ping();
  }

  private notifyListeners(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  private buildSnapshot(
    clientSnapshot: ArcaThinClientSnapshot,
  ): ArcaThinReactSnapshot {
    return Object.freeze({
      clientSnapshot,
      revision: this.revision,
      lastPatchEvent: this.lastPatchEvent,
      status: clientSnapshot.status,
      actorIdHex: clientSnapshot.actorIdHex,
      writerActorIdHex: clientSnapshot.writerActorIdHex,
      stateHashHex: clientSnapshot.stateHashHex,
      registryKeys: clientSnapshot.registryKeys,
      canUndo: clientSnapshot.canUndo,
      canRedo: clientSnapshot.canRedo,
      lineage: clientSnapshot.lineage,
      refusedCommands: clientSnapshot.refusedCommands,
      reconnectCount: clientSnapshot.reconnectCount,
      isReconnecting: clientSnapshot.isReconnecting,
      reconnectAttempt: clientSnapshot.reconnectAttempt,
    });
  }
}

const ArcaThinStoreContext = createContext<ArcaThinReactStore | null>(null);

export interface ArcaThinDocumentProviderProps {
  readonly store: ArcaThinReactStore;
  readonly children: ReactNode;
}

export function ArcaThinDocumentProvider({
  store,
  children,
}: ArcaThinDocumentProviderProps): React.ReactElement {
  return createElement(ArcaThinStoreContext.Provider, { value: store }, children);
}

export function useArcaThinStore(
  overrideStore?: ArcaThinReactStore,
): ArcaThinReactStore {
  const contextStore = useContext(ArcaThinStoreContext);
  const store = overrideStore ?? contextStore;
  if (!store) {
    throw new Error(
      "ArcaThinDocumentProvider is required before using Arca-9 thin React hooks",
    );
  }
  return store;
}

export function useArcaThinSnapshot(
  overrideStore?: ArcaThinReactStore,
): ArcaThinReactSnapshot {
  const store = useArcaThinStore(overrideStore);
  return useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    store.getSnapshot,
  );
}

function toArcaError(error: unknown): ArcaError {
  if (isArcaError(error)) {
    return error;
  }
  const message =
    error instanceof Error ? error.message : String(error);
  return createArcaError("UnknownError", message);
}

function placementTargetKey(target: PlacementTarget): string {
  return target.kind === "scopeRoot"
    ? "scopeRoot"
    : `slot:${target.parentIdHex.toLowerCase()}:${target.slot}`;
}

function patchesInvalidateChildren(
  patches: readonly Patch[],
  _target: PlacementTarget,
): boolean {
  for (const patch of patches) {
    if (
      patch.kind === "ComponentInserted" ||
      patch.kind === "ComponentRemoved" ||
      patch.kind === "ComponentMoved" ||
      patch.kind === "Unrecognized"
    ) {
      return true;
    }
  }
  return false;
}

function patchesInvalidateComponent(
  patches: readonly Patch[],
  componentIdHex: string,
): boolean {
  for (const patch of patches) {
    if (
      patch.kind === "ComponentChanged" ||
      patch.kind === "DerivedChanged" ||
      patch.kind === "ComponentInserted" ||
      patch.kind === "ComponentRemoved" ||
      patch.kind === "ComponentMoved"
    ) {
      if (
        patch.componentIdHex === componentIdHex ||
        patch.placement?.parentIdHex === componentIdHex ||
        patch.oldPlacement?.parentIdHex === componentIdHex
      ) {
        return true;
      }
    } else if (patch.kind === "Unrecognized") {
      if (
        patch.targetIdHex === undefined ||
        patch.targetIdHex === componentIdHex
      ) {
        return true;
      }
    }
  }
  return false;
}

function patchesInvalidateText(
  patches: readonly Patch[],
  textIdHex: string,
): boolean {
  for (const patch of patches) {
    if (
      patch.kind === "TextInserted" ||
      patch.kind === "TextDeleted" ||
      patch.kind === "MarksChanged" ||
      patch.kind === "InlineChanged"
    ) {
      if (patch.textIdHex === textIdHex) {
        return true;
      }
    } else if (patch.kind === "Unrecognized") {
      if (patch.targetIdHex === undefined || patch.targetIdHex === textIdHex) {
        return true;
      }
    }
  }
  return false;
}

export interface ArcaThinChildrenHookResult {
  readonly childrenIdsHex: readonly string[] | null;
  readonly error: ArcaError | null;
  readonly loading: boolean;
  readonly reload: () => Promise<void>;
}

export function useArcaThinChildren(
  target: PlacementTarget,
  overrideStore?: ArcaThinReactStore,
): ArcaThinChildrenHookResult {
  const store = useArcaThinStore(overrideStore);
  const snapshot = useArcaThinSnapshot(store);
  const isConnected = snapshot.clientSnapshot.status === "connected";
  const targetKey = placementTargetKey(target);

  const [childrenIdsHex, setChildrenIdsHex] = useState<
    readonly string[] | null
  >(null);
  const [error, setError] = useState<ArcaError | null>(null);
  const [loading, setLoading] = useState<boolean>(false);

  const targetRef = useRef<PlacementTarget>(target);
  targetRef.current = target;
  const mountedRef = useRef(true);
  const seqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const reload = useCallback(async (): Promise<void> => {
    if (store.getSnapshot().clientSnapshot.status !== "connected") {
      return;
    }
    const seq = ++seqRef.current;
    setLoading(true);
    try {
      const ids = await store.readChildren(targetRef.current);
      if (mountedRef.current && seq === seqRef.current) {
        setChildrenIdsHex(ids);
        setError(null);
        setLoading(false);
      }
    } catch (err: unknown) {
      if (mountedRef.current && seq === seqRef.current) {
        const arcaErr = toArcaError(err);
        if (arcaErr.code !== "Disconnected") {
          setError(arcaErr);
        }
        setLoading(false);
      }
    }
  }, [store, targetKey]);

  const prevTargetKeyRef = useRef(targetKey);
  useEffect(() => {
    const targetChanged = prevTargetKeyRef.current !== targetKey;
    prevTargetKeyRef.current = targetKey;
    if (!isConnected) {
      seqRef.current += 1;
      if (targetChanged) {
        setChildrenIdsHex(null);
        setError(null);
      }
      setLoading(false);
      return;
    }
    void reload();
    return store.subscribePatches((event) => {
      if (patchesInvalidateChildren(event.patches, targetRef.current)) {
        void reload();
      }
    });
  }, [store, isConnected, snapshot.actorIdHex, snapshot.reconnectCount, targetKey, reload]);

  return { childrenIdsHex, error, loading, reload };
}

export interface ArcaThinComponentHookResult {
  readonly component: ComponentView | null;
  readonly error: ArcaError | null;
  readonly loading: boolean;
  readonly reload: () => Promise<void>;
}

export function useArcaThinComponent(
  componentIdHex: string | null,
  overrideStore?: ArcaThinReactStore,
): ArcaThinComponentHookResult {
  const store = useArcaThinStore(overrideStore);
  const snapshot = useArcaThinSnapshot(store);
  const isConnected = snapshot.clientSnapshot.status === "connected";
  const normalizedId =
    componentIdHex !== null ? componentIdHex.toLowerCase() : null;

  const [component, setComponent] = useState<ComponentView | null>(null);
  const [error, setError] = useState<ArcaError | null>(null);
  const [loading, setLoading] = useState<boolean>(false);

  const mountedRef = useRef(true);
  const seqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const reload = useCallback(async (): Promise<void> => {
    if (
      normalizedId === null ||
      store.getSnapshot().clientSnapshot.status !== "connected"
    ) {
      return;
    }
    const seq = ++seqRef.current;
    setLoading(true);
    try {
      const view = await store.readComponent(normalizedId);
      if (mountedRef.current && seq === seqRef.current) {
        setComponent(view);
        setError(null);
        setLoading(false);
      }
    } catch (err: unknown) {
      if (mountedRef.current && seq === seqRef.current) {
        const arcaErr = toArcaError(err);
        if (arcaErr.code !== "Disconnected") {
          setError(arcaErr);
        }
        setLoading(false);
      }
    }
  }, [store, normalizedId]);

  const prevComponentIdRef = useRef(normalizedId);
  useEffect(() => {
    const idChanged = prevComponentIdRef.current !== normalizedId;
    prevComponentIdRef.current = normalizedId;
    if (normalizedId === null) {
      seqRef.current += 1;
      setComponent(null);
      setError(null);
      setLoading(false);
      return;
    }
    if (!isConnected) {
      seqRef.current += 1;
      if (idChanged) {
        setComponent(null);
        setError(null);
      }
      setLoading(false);
      return;
    }
    void reload();
    return store.subscribePatches((event) => {
      if (patchesInvalidateComponent(event.patches, normalizedId)) {
        void reload();
      }
    });
  }, [store, isConnected, snapshot.actorIdHex, snapshot.reconnectCount, normalizedId, reload]);

  return { component, error, loading, reload };
}

export interface ArcaThinTextHookResult {
  readonly textView: TextView | null;
  readonly error: ArcaError | null;
  readonly loading: boolean;
  readonly reload: () => Promise<void>;
}

export function useArcaThinText(
  textIdHex: string | null,
  overrideStore?: ArcaThinReactStore,
): ArcaThinTextHookResult {
  const store = useArcaThinStore(overrideStore);
  const snapshot = useArcaThinSnapshot(store);
  const isConnected = snapshot.clientSnapshot.status === "connected";
  const normalizedId = textIdHex !== null ? textIdHex.toLowerCase() : null;

  const [textView, setTextView] = useState<TextView | null>(null);
  const [error, setError] = useState<ArcaError | null>(null);
  const [loading, setLoading] = useState<boolean>(false);

  const mountedRef = useRef(true);
  const seqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const reload = useCallback(async (): Promise<void> => {
    if (
      normalizedId === null ||
      store.getSnapshot().clientSnapshot.status !== "connected"
    ) {
      return;
    }
    const seq = ++seqRef.current;
    setLoading(true);
    try {
      const view = await store.readText(normalizedId);
      if (mountedRef.current && seq === seqRef.current) {
        setTextView(view);
        setError(null);
        setLoading(false);
      }
    } catch (err: unknown) {
      if (mountedRef.current && seq === seqRef.current) {
        const arcaErr = toArcaError(err);
        if (arcaErr.code !== "Disconnected") {
          setError(arcaErr);
        }
        setLoading(false);
      }
    }
  }, [store, normalizedId]);

  const prevTextIdRef = useRef(normalizedId);
  useEffect(() => {
    const idChanged = prevTextIdRef.current !== normalizedId;
    prevTextIdRef.current = normalizedId;
    if (normalizedId === null) {
      seqRef.current += 1;
      setTextView(null);
      setError(null);
      setLoading(false);
      return;
    }
    if (!isConnected) {
      seqRef.current += 1;
      if (idChanged) {
        setTextView(null);
        setError(null);
      }
      setLoading(false);
      return;
    }
    void reload();
    return store.subscribePatches((event) => {
      if (patchesInvalidateText(event.patches, normalizedId)) {
        void reload();
      }
    });
  }, [store, isConnected, snapshot.actorIdHex, snapshot.reconnectCount, normalizedId, reload]);

  return { textView, error, loading, reload };
}
