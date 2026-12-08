import React, {
  createElement,
  useCallback,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from "react";

import { registerOfficialContainerBlocks } from "./container_blocks";
import type { ArcaBlockDataSource, ArcaBlockLocalState } from "./data_source";
import type { ArcaEditorController } from "./editor_controller";
import { registerOfficialMediaBlocks } from "./media_blocks";
import { registerOfficialTableAndDataBlocks } from "./table_data_blocks";
import { registerOfficialTextBlocks } from "./text_blocks";
import {
  DEFAULT_ARCA_BLOCK_THEME,
  arcaStyled,
  type ArcaBlockTheme,
} from "./theme";
import {
  getBlockSlotChildren,
  getBlockSortedSlotNames,
  normalizeArcaHexId,
  readBlockPrimaryOwnedTextId,
  type ArcaBlockActions,
  type ArcaBlockNodeSnapshot,
  type ArcaEditorShortcutOptions,
} from "./types";

/**
 * Sorted list of all 24 official component definition `type_id`s in
 * `schemas/component-registry-official.json` (ADR-0023 decision 1).
 */
export const OFFICIAL_BLOCK_TYPE_IDS: readonly string[] = Object.freeze([
  "core.audio",
  "core.blockquote",
  "core.callout",
  "core.chart-view",
  "core.code-block",
  "core.column",
  "core.column-group",
  "core.dataset",
  "core.details",
  "core.equation",
  "core.excalidraw",
  "core.file",
  "core.footnote-definition",
  "core.heading",
  "core.horizontal-rule",
  "core.image",
  "core.media-embed",
  "core.paragraph",
  "core.table",
  "core.table-column",
  "core.table-row",
  "core.table-view",
  "core.toc",
  "core.video",
]);

/** Options for rendering a block's slot children via `context.renderSlot`. */
export interface ArcaBlockRenderSlotOptions {
  readonly className?: string;
  readonly style?: CSSProperties;
  readonly gap?: number | string;
  readonly emptyFallback?: ReactNode;
}

/**
 * Context delivered to every registered block renderer, providing read access to the
 * block snapshot, granular data source, renderer registry, theme, unstyled flag, local UI state,
 * host actions, and recursive slot/child rendering for both official and custom `131` blocks.
 */
export interface ArcaBlockRenderContext {
  readonly blockId: string;
  readonly block: ArcaBlockNodeSnapshot;
  readonly dataSource: ArcaBlockDataSource;
  readonly registry: ArcaBlockRendererRegistry;
  readonly theme: ArcaBlockTheme;
  readonly unstyled: boolean;
  readonly localState: ArcaBlockLocalState;
  readonly actions: ArcaBlockActions;
  readonly isEditable: boolean;
  readonly canEditInline: boolean;
  /** URL schemes allowed for rendered `core.link` marks; `undefined` means `DEFAULT_ARCA_LINK_SCHEMES`. */
  readonly linkSchemes?: readonly string[];
  /** Per-view input shortcut configuration (`markdown`, `horizontalRule`, `slashTrigger`, `mentionTrigger`). */
  readonly shortcuts?: ArcaEditorShortcutOptions;
  readonly editorController?: ArcaEditorController | null;
  readonly focusedTextId: string | null;
  readonly setFocusedTextId: (textId: string | null) => void;
  readonly onBlurText?: (textId: string) => void;
  readonly renderSlot: (
    slotName: string,
    options?: ArcaBlockRenderSlotOptions,
  ) => ReactNode;
  readonly renderBlock: (childId: string) => ReactNode;
}

/** React block renderer function invoked by `ArcaBlockRendererRegistry`. */
export type ArcaBlockRenderer = (context: ArcaBlockRenderContext) => ReactNode;

/** Lookup key describing one registered `(typeId, schemaVersion)` entry. */
export interface ArcaBlockRendererKey {
  readonly typeId: string;
  readonly schemaVersion: number | null;
}

export interface ArcaUnknownBlockFallbackProps {
  readonly context: ArcaBlockRenderContext;
}

function ArcaUnknownBlockFallbackText({
  textId,
  dataSource,
}: {
  readonly textId: string;
  readonly dataSource: ArcaBlockDataSource;
}): React.ReactElement | null {
  const normalizedTextId = normalizeArcaHexId(textId);
  const subscribeText = useCallback(
    (listener: () => void) => dataSource.subscribeText(normalizedTextId, listener),
    [dataSource, normalizedTextId],
  );
  const getText = useCallback(
    () => dataSource.getText(normalizedTextId),
    [dataSource, normalizedTextId],
  );
  const snap = useSyncExternalStore(subscribeText, getText, getText);
  const visible = snap?.visibleText ?? "";
  if (visible.length === 0) {
    return null;
  }
  return createElement("div", { "data-arca-fallback-text": "true" }, visible);
}

/**
 * Safe default fallback renderer for unregistered or future custom `131` block definitions.
 * Renders the type/version badge, primary owned text (subscribed live), and all slots recursively.
 */
export function ArcaUnknownBlockFallback({
  context,
}: ArcaUnknownBlockFallbackProps): React.ReactElement {
  const { block, dataSource, unstyled } = context;
  const primaryTextId = readBlockPrimaryOwnedTextId(block);
  const sortedSlots = getBlockSortedSlotNames(block);

  return createElement(
    "div",
    {
      "data-arca-block-fallback": "true",
      "data-arca-block-id": block.id,
      "data-arca-block-type": block.typeId,
      "data-arca-schema-version": String(block.schemaVersion),
      style: arcaStyled(unstyled, {
        display: "flex",
        flexDirection: "column",
        gap: "6px",
        padding: "8px 10px",
        borderRadius: "6px",
        border: "1px dashed var(--arca-border, rgba(128, 128, 128, 0.35))",
        background: "var(--arca-surface-subtle, rgba(128, 128, 128, 0.08))",
      }),
    },
    createElement(
      "div",
      {
        "data-arca-fallback-badge": "true",
        style: arcaStyled(unstyled, {
          fontFamily:
            "var(--arca-font-mono, ui-monospace, SFMono-Regular, monospace)",
          fontSize: "12px",
          opacity: 0.75,
        }),
      },
      `${block.typeId}@${block.schemaVersion}`,
    ),
    primaryTextId !== null
      ? createElement(ArcaUnknownBlockFallbackText, {
          textId: primaryTextId,
          dataSource,
        })
      : null,
    ...sortedSlots.map((slotName) =>
      createElement(
        React.Fragment,
        { key: slotName },
        context.renderSlot(slotName),
      ),
    ),
  );
}

function registryMapKey(typeId: string, schemaVersion: number | null): string {
  return schemaVersion === null ? `${typeId}@*` : `${typeId}@${schemaVersion}`;
}

export interface ArcaBlockRendererRegistryOptions {
  readonly fallbackRenderer?: ArcaBlockRenderer;
}

let cachedStandardRegistry: ArcaBlockRendererRegistry | null = null;

/**
 * Extensible React block renderer registry (`BK11`, `ADR-0023`).
 *
 * Resolution precedence:
 * 1. Exact `(typeId, schemaVersion)`
 * 2. Wildcard `(typeId, null)`
 * 3. `fallbackRenderer` (defaults to `ArcaUnknownBlockFallback`)
 */
export class ArcaBlockRendererRegistry {
  private readonly renderers = new Map<
    string,
    { readonly key: ArcaBlockRendererKey; readonly renderer: ArcaBlockRenderer }
  >();
  public fallbackRenderer: ArcaBlockRenderer;

  static readonly defaultFallbackRenderer: ArcaBlockRenderer = (context) =>
    createElement(ArcaUnknownBlockFallback, { context });

  /**
   * Standard pre-populated registry containing all 24 official catalog block
   * definitions from `schemas/component-registry-official.json`.
   * Clone via `.clone()` before registering app-specific overrides or custom `131` blocks.
   */
  static get standard(): ArcaBlockRendererRegistry {
    if (cachedStandardRegistry === null) {
      cachedStandardRegistry = createStandardArcaBlockRegistry();
    }
    return cachedStandardRegistry;
  }

  constructor(options?: ArcaBlockRendererRegistryOptions) {
    this.fallbackRenderer =
      options?.fallbackRenderer ?? ArcaBlockRendererRegistry.defaultFallbackRenderer;
  }

  register(
    typeId: string,
    renderer: ArcaBlockRenderer,
    schemaVersion: number | null = null,
  ): this {
    const key: ArcaBlockRendererKey = Object.freeze({ typeId, schemaVersion });
    this.renderers.set(registryMapKey(typeId, schemaVersion), { key, renderer });
    return this;
  }

  unregister(typeId: string, schemaVersion: number | null = null): boolean {
    return this.renderers.delete(registryMapKey(typeId, schemaVersion));
  }

  resolve(typeId: string, schemaVersion: number): ArcaBlockRenderer {
    const exact = this.renderers.get(registryMapKey(typeId, schemaVersion));
    if (exact) {
      return exact.renderer;
    }
    const wildcard = this.renderers.get(registryMapKey(typeId, null));
    if (wildcard) {
      return wildcard.renderer;
    }
    return this.fallbackRenderer;
  }

  hasRenderer(typeId: string, schemaVersion: number): boolean {
    return (
      this.renderers.has(registryMapKey(typeId, schemaVersion)) ||
      this.renderers.has(registryMapKey(typeId, null))
    );
  }

  hasExplicitRenderer(
    typeId: string,
    schemaVersion?: number | null,
  ): boolean {
    if (schemaVersion !== undefined && schemaVersion !== null) {
      return this.hasRenderer(typeId, schemaVersion);
    }
    for (const entry of this.renderers.values()) {
      if (entry.key.typeId === typeId) {
        return true;
      }
    }
    return false;
  }

  render(context: ArcaBlockRenderContext): ReactNode {
    return this.resolve(context.block.typeId, context.block.schemaVersion)(
      context,
    );
  }

  clone(): ArcaBlockRendererRegistry {
    const copy = new ArcaBlockRendererRegistry({
      fallbackRenderer: this.fallbackRenderer,
    });
    for (const [k, entry] of this.renderers) {
      copy.renderers.set(k, entry);
    }
    return copy;
  }

  registeredKeys(): readonly ArcaBlockRendererKey[] {
    return Object.freeze(
      Array.from(this.renderers.values(), (entry) => entry.key),
    );
  }
}

/** Creates a fresh `ArcaBlockRendererRegistry` populated with all 24 official block definitions (`@1`). */
export function createStandardArcaBlockRegistry(
  options?: ArcaBlockRendererRegistryOptions,
): ArcaBlockRendererRegistry {
  const registry = new ArcaBlockRendererRegistry(options);
  registerOfficialTextBlocks(registry);
  registerOfficialContainerBlocks(registry);
  registerOfficialMediaBlocks(registry);
  registerOfficialTableAndDataBlocks(registry);
  return registry;
}

export interface CreateArcaBlockRenderContextInput {
  readonly blockId: string;
  readonly block?: ArcaBlockNodeSnapshot;
  readonly dataSource: ArcaBlockDataSource;
  readonly registry: ArcaBlockRendererRegistry;
  readonly theme?: ArcaBlockTheme;
  readonly unstyled?: boolean;
  readonly localState: ArcaBlockLocalState;
  readonly actions: ArcaBlockActions;
  readonly isEditable: boolean;
  readonly editorController?: ArcaEditorController | null;
  readonly focusedTextId: string | null;
  readonly setFocusedTextId: (textId: string | null) => void;
  readonly onBlurText?: (textId: string) => void;
  readonly renderBlock?: (childId: string) => ReactNode;
  readonly linkSchemes?: readonly string[];
  readonly shortcuts?: ArcaEditorShortcutOptions;
  readonly visited?: ReadonlySet<string>;
  /**
   * The resolved read-only flag of THIS block. When omitted it is read from `dataSource.isBlockReadOnly`. `ArcaBlockNode`
   * passes the value it subscribed to so that a change re-renders the block.
   */
  readonly blockReadOnly?: boolean;
}

/**
 * Helper constructing a complete `ArcaBlockRenderContext` with cycle-safe recursive
 * `renderBlock` and `renderSlot` defaults.
 */
export function createArcaBlockRenderContext(
  input: CreateArcaBlockRenderContextInput,
): ArcaBlockRenderContext | null {
  const normalizedId = normalizeArcaHexId(input.blockId);
  const block = input.block ?? input.dataSource.getBlock(normalizedId);
  if (!block) {
    return null;
  }

  const theme = input.theme ?? DEFAULT_ARCA_BLOCK_THEME;
  const unstyled = input.unstyled ?? false;
  const visited = new Set<string>(input.visited);
  visited.add(normalizedId);
  const blockReadOnly =
    input.blockReadOnly ?? input.dataSource.isBlockReadOnly?.(normalizedId) ?? false;
  const isEditable = input.isEditable && !blockReadOnly;

  const renderBlock =
    input.renderBlock ??
    ((childId: string): ReactNode => {
      const normalizedChild = normalizeArcaHexId(childId);
      if (visited.has(normalizedChild)) {
        return null;
      }
      const childCtx = createArcaBlockRenderContext({
        ...input,
        blockId: normalizedChild,
        block: undefined,
        blockReadOnly: undefined,
        theme,
        unstyled,
        visited,
      });
      if (!childCtx) {
        return null;
      }
      return createElement(
        React.Fragment,
        { key: normalizedChild },
        input.registry.render(childCtx),
      );
    });

  const renderSlot = (
    slotName: string,
    options?: ArcaBlockRenderSlotOptions,
  ): ReactNode => {
    const childIds = getBlockSlotChildren(block, slotName);
    if (childIds.length === 0) {
      return options?.emptyFallback ?? null;
    }
    const slotStyle: CSSProperties | undefined = unstyled
      ? options?.style
      : {
          display: "flex",
          flexDirection: "column",
          gap: options?.gap ?? "var(--arca-slot-gap, 6px)",
          ...(options?.style ?? {}),
        };
    return createElement(
      "div",
      {
        "data-arca-slot": slotName,
        "data-arca-slot-parent": normalizedId,
        className: options?.className,
        style: slotStyle,
      },
      ...childIds.map((childId) =>
        createElement(
          React.Fragment,
          { key: normalizeArcaHexId(childId) },
          renderBlock(childId),
        ),
      ),
    );
  };

  return Object.freeze({
    blockId: normalizedId,
    block,
    dataSource: input.dataSource,
    registry: input.registry,
    theme,
    unstyled,
    localState: input.localState,
    actions: input.actions,
    isEditable,
    canEditInline: isEditable && input.dataSource.canEditInline,
    linkSchemes: input.linkSchemes,
    shortcuts: input.shortcuts,
    editorController: input.editorController ?? null,
    focusedTextId: input.focusedTextId,
    setFocusedTextId: input.setFocusedTextId,
    onBlurText: input.onBlurText,
    renderSlot,
    renderBlock,
  });
}
