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
import { createArcaDocumentSelectionClipboard } from "./document_selection_clipboard";
import { createArcaDocumentSelectionEditing } from "./document_selection_editing";
import { createArcaDocumentSelectionLayer } from "./document_selection_layer";
import { createArcaDocumentSelectionPresenter } from "./document_selection_paint";
import { installArcaDropListeners } from "./block_drag";
import {
  ArcaEditorController,
  type ArcaControllerViewBindings,
} from "./editor_controller";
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
import {
  normalizeArcaHexId,
  type ArcaBlockActions,
  type ArcaEditorShortcutOptions,
} from "./types";
import type { ArcaMentionTriggerOptions } from "./editor_controller";
import { ArcaPresenceLayer, type ArcaPresenceOptions, type ArcaViewPresence } from "./presence";

const EMPTY_ACTIONS: ArcaBlockActions = Object.freeze({});
const EMPTY_ANCESTORS: ReadonlySet<string> = new Set();
const NOOP_UNSUBSCRIBE = (): void => {};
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
  readonly linkSchemes?: readonly string[];
  readonly shortcuts?: ArcaEditorShortcutOptions;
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
  linkSchemes,
  shortcuts,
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

  const subscribeReadOnly = useCallback(
    (listener: () => void) =>
      dataSource.subscribeBlockReadOnly
        ? dataSource.subscribeBlockReadOnly(normalizedId, listener)
        : NOOP_UNSUBSCRIBE,
    [dataSource, normalizedId],
  );
  const getReadOnly = useCallback(
    () => dataSource.isBlockReadOnly?.(normalizedId) ?? false,
    [dataSource, normalizedId],
  );
  const blockReadOnly = useSyncExternalStore(subscribeReadOnly, getReadOnly, getReadOnly);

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
        linkSchemes,
        shortcuts,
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
      linkSchemes,
      shortcuts,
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
    linkSchemes,
    shortcuts,
    visited: ancestorIds,
    blockReadOnly,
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
  /** Caller-owned presence controller. Editable views publish their current text selection. */
  readonly presence?: ArcaViewPresence;
  readonly presenceOptions?: ArcaPresenceOptions;
  /** Scroll to this peer's moving caret without focusing or changing the local selection. */
  readonly followSessionIdHex?: string | null;
  readonly className?: string;
  readonly style?: CSSProperties;
  readonly emptyState?: ReactNode;
  /**
   * URL schemes allowed for rendered `core.link` marks and pasted links. Default
   * `["http", "https", "mailto", "tel"]`. `javascript`, `data` and `vbscript` are refused even if listed.
   */
  readonly linkSchemes?: readonly string[];
  readonly onFocusTextChange?: (textId: string | null) => void;
  /**
   * Options of the `@` mention trigger for every editor of this view: `boundaryChars` lists characters,
   * besides whitespace and the start of the text, that may precede `@` (default none); `appendSpace`
   * makes `insertMention` add one space after the atom in the same transaction and place the caret after it.
   */
  readonly mentionTrigger?: ArcaMentionTriggerOptions;
  /**
   * Per-view input shortcut configuration (`markdown`, `horizontalRule`, `slashTrigger`, `mentionTrigger`).
   * Every option defaults to `true` when omitted.
   */
  readonly shortcuts?: ArcaEditorShortcutOptions;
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
  presence,
  presenceOptions,
  followSessionIdHex,
  className,
  style,
  emptyState,
  onFocusTextChange,
  linkSchemes,
  mentionTrigger,
  shortcuts,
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

  const mentionBoundaryChars = mentionTrigger?.boundaryChars;
  const mentionAppendSpace = mentionTrigger?.appendSpace;
  useEffect(() => {
    activeController.setMentionTriggerOptions({
      boundaryChars: mentionBoundaryChars,
      appendSpace: mentionAppendSpace,
    });
    return () => {
      activeController.setMentionTriggerOptions(undefined);
    };
  }, [activeController, mentionBoundaryChars, mentionAppendSpace]);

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

  const actionsRef = useRef<ArcaBlockActions>(activeActions);
  actionsRef.current = activeActions;

  // Content-keyed so a host passing a new array literal each render does not re-render every block.
  const linkSchemesKey =
    linkSchemes === undefined ? null : linkSchemes.join("\u0000");
  const activeLinkSchemes = useMemo(() => linkSchemes, [linkSchemesKey]);
  const linkSchemesRef = useRef<readonly string[] | undefined>(activeLinkSchemes);
  linkSchemesRef.current = activeLinkSchemes;

  // Content-keyed so an inline shortcuts object literal does not re-render every block.
  const shortcutsKey =
    shortcuts === undefined
      ? null
      : [
          Array.isArray(shortcuts.markdown)
            ? `arr:${shortcuts.markdown.join(",")}`
            : String(shortcuts.markdown),
          String(shortcuts.horizontalRule),
          String(shortcuts.slashTrigger),
          String(shortcuts.mentionTrigger),
        ].join("\u0000");
  const activeShortcuts = useMemo(() => shortcuts, [shortcutsKey]);

  useEffect(() => {
    if (!activeDataSource) {
      return undefined;
    }
    const bindings: ArcaControllerViewBindings = {
      dataSource: activeDataSource,
      getActions: () => actionsRef.current,
    };
    activeController.setViewBindings(bindings);
    return () => {
      activeController.clearViewBindings(bindings);
    };
  }, [activeController, activeDataSource]);

  useEffect(() => {
    const container = containerRef.current;
    if (!isEditable || !activeDataSource || !container) {
      return undefined;
    }
    return installArcaDropListeners({
      container,
      dataSource: activeDataSource,
      getActions: () => actionsRef.current,
    });
  }, [activeDataSource, isEditable]);

  // Document selection input (mouse drag, Shift+click, Shift+arrows, Mod+A): inert until the pointer or
  // keyboard leaves one editor. Created only for editable views over a data source that can edit inline.
  useEffect(() => {
    const container = containerRef.current;
    if (
      !isEditable ||
      !activeDataSource ||
      !activeDataSource.canEditInline ||
      typeof activeDataSource.replaceDocumentRange !== "function" ||
      !container ||
      typeof document === "undefined"
    ) {
      return undefined;
    }
    const layer = createArcaDocumentSelectionLayer({
      container,
      controller: activeController,
      dataSource: activeDataSource,
    });
    const presenter = createArcaDocumentSelectionPresenter({
      container,
      controller: activeController,
      dataSource: activeDataSource,
      getActions: () => actionsRef.current,
    });
    const editing = createArcaDocumentSelectionEditing({
      container,
      controller: activeController,
      dataSource: activeDataSource,
      getActions: () => actionsRef.current,
    });
    const clipboard = createArcaDocumentSelectionClipboard({
      container,
      controller: activeController,
      dataSource: activeDataSource,
      getActions: () => actionsRef.current,
      commands: editing.commands,
      getLinkSchemes: () => linkSchemesRef.current,
    });
    return () => {
      clipboard.dispose();
      editing.dispose();
      presenter.dispose();
      layer.dispose();
    };
  }, [activeController, activeDataSource, isEditable]);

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

    let pointerInsideView = false;
    const handlePointerDown = (event: PointerEvent) => {
      pointerInsideView = event.target instanceof Node && container.contains(event.target);
    };
    const handleBackNavigationKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.key !== "Backspace" || event.metaKey || event.ctrlKey || event.altKey) {
        return;
      }
      const active = document.activeElement;
      if (active instanceof HTMLElement) {
        if (
          active.isContentEditable ||
          active.tagName === "TEXTAREA" ||
          active.tagName === "SELECT" ||
          (active.tagName === "INPUT" &&
            !["checkbox", "radio", "button", "submit", "reset"].includes((active as HTMLInputElement).type.toLowerCase()))
        ) {
          return;
        }
      }
      const anchor = document.getSelection()?.anchorNode ?? null;
      const insideView =
        pointerInsideView ||
        (active !== null && container.contains(active)) ||
        (anchor !== null && container.contains(anchor));
      if (insideView) {
        event.preventDefault();
      }
    };

    container.addEventListener("focusin", handleFocusIn);
    document.addEventListener("keydown", handleDocKeyDown);
    document.addEventListener("pointerdown", handlePointerDown, true);
    document.addEventListener("keydown", handleBackNavigationKey);
    return () => {
      container.removeEventListener("focusin", handleFocusIn);
      document.removeEventListener("keydown", handleDocKeyDown);
      document.removeEventListener("pointerdown", handlePointerDown, true);
      document.removeEventListener("keydown", handleBackNavigationKey);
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
      style: presence ? { position: "relative", ...containerStyle } : containerStyle,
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
            linkSchemes: activeLinkSchemes,
            shortcuts: activeShortcuts,
          }),
        ),
    presence && activeDataSource && createElement(ArcaPresenceLayer, {
      presence,
      editor: activeController,
      dataSource: activeDataSource,
      editable: isEditable,
      options: presenceOptions,
      followSessionIdHex,
    }),
  );
}

const EMPTY_ROOTS: readonly string[] = Object.freeze([]);
