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
  type ArcaError,
  type ArcaRelayConnectionStatus,
  type ArcaScopeLineage,
  type ArcaSuccessorReapplyPlan,
  type ArcaThinClientOptions,
  type ArcaThinClientSnapshot,
  type ArcaThinCommandOptions,
  type ArcaThinCommandOutcome,
  type ArcaThinConnectOptions,
  type ArcaThinPatchEvent,
  type ArcaThinReadOutcome,
  type ArcaThinRefreshOptions,
  type CommentView,
  type ComponentView,
  type EffectiveRegistryEntryView,
  type HostStepCommand,
  type Patch,
  type PlacementTarget,
  type ReadQuery,
  type ReferenceResolutionState,
  type ReferenceResolutionView,
  type RegistryKey,
  type TextView,
} from "@arca9/collab/client";

export * from "@arca9/collab/client";

export interface ArcaThinReactSnapshot {
  readonly clientSnapshot: ArcaThinClientSnapshot;
  readonly revision: number;
  readonly lastPatchEvent: ArcaThinPatchEvent | null;
  readonly status: ArcaRelayConnectionStatus;
  readonly actorIdHex: string | null;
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

  undo(): Promise<ArcaThinCommandOutcome> {
    return this.client.undo();
  }

  redo(): Promise<ArcaThinCommandOutcome> {
    return this.client.redo();
  }

  closeUndoGroup(): Promise<ArcaThinCommandOutcome> {
    return this.client.closeUndoGroup();
  }

  clearRefusedCommands(): void {
    this.client.clearRefusedCommands();
  }

  sealDocument(
    successorDocumentIdHex: string,
    successorScopeIdHex: string,
  ): Promise<ArcaScopeLineage> {
    return this.client.sealDocument(
      successorDocumentIdHex,
      successorScopeIdHex,
    );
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
