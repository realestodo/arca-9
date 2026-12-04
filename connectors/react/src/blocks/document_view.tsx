import React, {
  createElement,
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from "react";

import {
  ArcaBlockLocalState,
  ArcaEmbeddedBlockDataSource,
  ArcaThinBlockDataSource,
  createArcaEmbeddedBlockDataSource,
  createArcaThinBlockDataSource,
  type ArcaBlockDataSource,
  type ArcaEmbeddedStoreLike,
  type ArcaThinStoreLike,
} from "./data_source";
import { ArcaEditorController } from "./editor_controller";
import {
  ArcaBlockRendererRegistry,
  createArcaBlockRenderContext,
} from "./registry";
import {
  DEFAULT_ARCA_BLOCK_THEME,
  arcaThemeStyleVariables,
  mergeArcaBlockTheme,
  type ArcaBlockTheme,
} from "./theme";
import { normalizeArcaHexId, type ArcaBlockActions } from "./types";

const EMPTY_ACTIONS: ArcaBlockActions = Object.freeze({});
const EMPTY_ANCESTORS: ReadonlySet<string> = new Set();
let lastActiveEditableContainer: HTMLElement | null = null;

export interface ArcaBlockNodeProps {
  readonly blockId: string;
  readonly dataSource: ArcaBlockDataSource;
  readonly registry: ArcaBlockRendererRegistry;
  readonly theme?: ArcaBlockTheme;
  readonly unstyled?: boolean;
  readonly localState: ArcaBlockLocalState;
  readonly actions: ArcaBlockActions;
  readonly isEditable: boolean;
  readonly editorController?: ArcaEditorController | null;
  readonly focusedTextId?: string | null;
  readonly setFocusedTextId: (textId: string | null) => void;
  readonly onBlurText?: (textId: string) => void;
  readonly ancestorIds?: ReadonlySet<string>;
}

/**
 * Granular per-block React node wrapped in `React.memo`.
 * Subscribes ONLY to `dataSource.subscribeBlock(blockId)` so editing any sibling
 * block's fields or text produces `0` re-renders here.
 */
export const ArcaBlockNode = memo(function ArcaBlockNode({
  blockId,
  dataSource,
  registry,
  theme = DEFAULT_ARCA_BLOCK_THEME,
  unstyled = false,
  localState,
  actions,
  isEditable,
  editorController = null,
  focusedTextId = null,
  setFocusedTextId,
  onBlurText,
  ancestorIds = EMPTY_ANCESTORS,
}: ArcaBlockNodeProps): React.ReactElement | null {
  const normalizedId = normalizeArcaHexId(blockId);

  const subscribeBlock = useCallback(
    (listener: () => void) => dataSource.subscribeBlock(normalizedId, listener),
    [dataSource, normalizedId],
  );
  const getBlock = useCallback(
    () => dataSource.getBlock(normalizedId),
    [dataSource, normalizedId],
  );
  const block = useSyncExternalStore(subscribeBlock, getBlock, getBlock);

  const nextAncestors = useMemo(() => {
    const next = new Set<string>(ancestorIds);
    next.add(normalizedId);
    return next;
  }, [ancestorIds, normalizedId]);

  const renderChildBlock = useCallback(
    (childId: string): ReactNode => {
      const normalizedChild = normalizeArcaHexId(childId);
      if (nextAncestors.has(normalizedChild)) {
        return null;
      }
      return createElement(ArcaBlockNode, {
        key: normalizedChild,
        blockId: normalizedChild,
        dataSource,
        registry,
        theme,
        unstyled,
        localState,
        actions,
        isEditable,
        editorController,
        focusedTextId,
        setFocusedTextId,
        onBlurText,
        ancestorIds: nextAncestors,
      });
    },
    [
      nextAncestors,
      dataSource,
      registry,
      theme,
      unstyled,
      localState,
      actions,
      isEditable,
      editorController,
      focusedTextId,
      setFocusedTextId,
      onBlurText,
    ],
  );

  if (!block) {
    return null;
  }

  const context = createArcaBlockRenderContext({
    blockId: normalizedId,
    block,
    dataSource,
    registry,
    theme,
    unstyled,
    localState,
    actions,
    isEditable,
    editorController,
    focusedTextId,
    setFocusedTextId,
    onBlurText,
    renderBlock: renderChildBlock,
    visited: ancestorIds,
  });

  if (!context) {
    return null;
  }

  return createElement(React.Fragment, null, registry.render(context));
});

export interface ArcaDocumentViewProps {
  /** Caller-owned granular data source (takes precedence over `store` / `thinStore`). */
  readonly dataSource?: ArcaBlockDataSource;
  /** Convenience embedded `ArcaReactStore` adapter (created & disposed automatically). */
  readonly store?: ArcaEmbeddedStoreLike;
  /** Convenience WASM-free `ArcaThinReactStore` adapter (created, hydrated & disposed automatically). */
  readonly thinStore?: ArcaThinStoreLike;
  readonly registry?: ArcaBlockRendererRegistry;
  readonly theme?: Partial<ArcaBlockTheme>;
  readonly unstyled?: boolean;
  readonly isEditable?: boolean;
  readonly actions?: ArcaBlockActions;
  readonly localState?: ArcaBlockLocalState;
  readonly controller?: ArcaEditorController;
  readonly className?: string;
  readonly style?: CSSProperties;
  readonly emptyState?: ReactNode;
  readonly onFocusTextChange?: (textId: string | null) => void;
}

/**
 * Top-level collaborative React document view rendering all 24 official catalog blocks
 * plus custom `131` blocks over either embedded `ArcaReactStore`, WASM-free
 * `ArcaThinReactStore`, or any custom `ArcaBlockDataSource`.
 *
 * Subscribes ONLY to `dataSource.subscribeRootChildren` so editing any block's fields
 * or text triggers `0` re-renders of `<ArcaDocumentView />` and `0` re-renders of
 * unrelated sibling `<ArcaBlockNode />`s.
 */
export function ArcaDocumentView({
  dataSource: externalDataSource,
  store,
  thinStore,
  registry,
  theme,
  unstyled = false,
  isEditable = false,
  actions,
  localState: externalLocalState,
  controller: externalController,
  className,
  style,
  emptyState,
  onFocusTextChange,
}: ArcaDocumentViewProps): React.ReactElement {
  const [ownedLocalState] = useState<ArcaBlockLocalState>(
    () => new ArcaBlockLocalState(),
  );
  const [ownedController] = useState<ArcaEditorController>(
    () => new ArcaEditorController(),
  );
  const activeLocalState = externalLocalState ?? ownedLocalState;
  const activeController = externalController ?? ownedController;
  const containerRef = useRef<HTMLDivElement | null>(null);
  const activeRegistry = registry ?? ArcaBlockRendererRegistry.standard;
  const activeActions = actions ?? EMPTY_ACTIONS;

  useEffect(() => {
    activeController.setContainer(containerRef.current);
    return () => {
      activeController.setContainer(null);
    };
  }, [activeController]);

  const resolvedTheme = useMemo(
    () => (theme ? mergeArcaBlockTheme(theme) : DEFAULT_ARCA_BLOCK_THEME),
    [theme],
  );

  // Construct owned adapters purely via useMemo with autoAttach: false so render has
  // zero side effects or render-time disposals, and attach/detach idempotently in
  // useEffect to survive React 19 <StrictMode> double-invocation cleanly.
  const ownedAdapter = useMemo<
    ArcaEmbeddedBlockDataSource | ArcaThinBlockDataSource | null
  >(() => {
    if (externalDataSource) {
      return null;
    }
    if (store) {
      return createArcaEmbeddedBlockDataSource(store, { autoAttach: false });
    }
    if (thinStore) {
      return createArcaThinBlockDataSource(thinStore, { autoAttach: false });
    }
    return null;
  }, [externalDataSource, store, thinStore]);

  const activeDataSource: ArcaBlockDataSource | null =
    externalDataSource ?? ownedAdapter ?? null;

  useEffect(() => {
    if (!ownedAdapter) {
      return undefined;
    }
    if (ownedAdapter instanceof ArcaThinBlockDataSource) {
      ownedAdapter.attach({ hydrateIfConnected: true });
    } else {
      ownedAdapter.attach();
    }
    return () => {
      ownedAdapter.detach();
    };
  }, [ownedAdapter]);

  useEffect(() => {
    if (!isEditable || !activeDataSource || typeof document === "undefined") {
      return undefined;
    }
    const container = containerRef.current;
    if (!container) {
      return undefined;
    }

    const handleFocusIn = () => {
      lastActiveEditableContainer = container;
    };

    const handleDocKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || lastActiveEditableContainer !== container) {
        return;
      }
      const active = document.activeElement;
      if (
        active instanceof HTMLElement &&
        (active.tagName === "TEXTAREA" ||
          (active.tagName === "INPUT" &&
            !["checkbox", "radio", "button", "submit", "reset"].includes(
              (active as HTMLInputElement).type.toLowerCase(),
            )))
      ) {
        return;
      }
      const focusInsideOrBody =
        active === null ||
        active === document.body ||
        active === document.documentElement ||
        container.contains(active);
      if (!focusInsideOrBody) {
        return;
      }
      const mod = event.metaKey || event.ctrlKey;
      if (!mod || event.altKey) {
        return;
      }
      const lower = event.key.toLowerCase();
      const isUndo = !event.shiftKey && lower === "z";
      const isRedo =
        (event.shiftKey && lower === "z") ||
        (event.ctrlKey && !event.metaKey && !event.shiftKey && lower === "y");
      if (isUndo && activeDataSource.canUndo()) {
        event.preventDefault();
        void activeDataSource.undo();
      } else if (isRedo && activeDataSource.canRedo()) {
        event.preventDefault();
        void activeDataSource.redo();
      }
    };

    container.addEventListener("focusin", handleFocusIn);
    document.addEventListener("keydown", handleDocKeyDown);
    return () => {
      container.removeEventListener("focusin", handleFocusIn);
      document.removeEventListener("keydown", handleDocKeyDown);
      if (lastActiveEditableContainer === container) {
        lastActiveEditableContainer = null;
      }
    };
  }, [activeDataSource, isEditable]);

  const focusedTextIdRef = useRef<string | null>(null);
  const onFocusRef = useRef(onFocusTextChange);
  onFocusRef.current = onFocusTextChange;

  // Stable callbacks keep sibling ArcaBlockNode React.memo props 100% invariant on focus/blur changes.
  const setFocusedTextId = useCallback((textId: string | null) => {
    const normalized = textId !== null ? normalizeArcaHexId(textId) : null;
    if (focusedTextIdRef.current !== normalized) {
      focusedTextIdRef.current = normalized;
      onFocusRef.current?.(normalized);
    }
  }, []);

  const onBlurText = useCallback((textId: string) => {
    const normalized = normalizeArcaHexId(textId);
    if (focusedTextIdRef.current === normalized) {
      focusedTextIdRef.current = null;
      onFocusRef.current?.(null);
    }
  }, []);

  const subscribeRoot = useCallback(
    (listener: () => void) =>
      activeDataSource ? activeDataSource.subscribeRootChildren(listener) : () => {},
    [activeDataSource],
  );
  const getRootChildren = useCallback(
    () => (activeDataSource ? activeDataSource.getRootChildren() : EMPTY_ROOTS),
    [activeDataSource],
  );
  const rootChildren = useSyncExternalStore(
    subscribeRoot,
    getRootChildren,
    getRootChildren,
  );

  const containerStyle: CSSProperties | undefined = useMemo(() => {
    if (unstyled) {
      return style;
    }
    return {
      ...arcaThemeStyleVariables(resolvedTheme),
      display: "flex",
      flexDirection: "column",
      gap: "var(--arca-block-gap, 10px)",
      padding: "var(--arca-document-padding, 16px 20px)",
      fontFamily: "var(--arca-font-sans)",
      fontSize: "var(--arca-body-font-size, 15px)",
      color: "var(--arca-text, inherit)",
      ...(style ?? {}),
    };
  }, [unstyled, resolvedTheme, style]);

  return createElement(
    "div",
    {
      ref: containerRef,
      "data-arca-document-view": "true",
      "data-arca-unstyled": unstyled ? "true" : undefined,
      "data-arca-editable": isEditable ? "true" : "false",
      className,
      style: containerStyle,
    },
    !activeDataSource || rootChildren.length === 0
      ? emptyState ??
          createElement(
            "div",
            {
              "data-arca-document-empty": "true",
              style: unstyled
                ? undefined
                : {
                    fontSize: "var(--arca-caption-font-size, 12px)",
                    color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                    padding: "8px 0",
                  },
            },
            "Empty document",
          )
      : rootChildren.map((blockId) =>
          createElement(ArcaBlockNode, {
            key: normalizeArcaHexId(blockId),
            blockId,
            dataSource: activeDataSource,
            registry: activeRegistry,
            theme: resolvedTheme,
            unstyled,
            localState: activeLocalState,
            actions: activeActions,
            isEditable,
            editorController: activeController,
            setFocusedTextId,
            onBlurText,
            ancestorIds: EMPTY_ANCESTORS,
          }),
        ),
  );
}

const EMPTY_ROOTS: readonly string[] = Object.freeze([]);
