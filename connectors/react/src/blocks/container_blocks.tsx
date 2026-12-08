import React, {
  createElement,
  useCallback,
  useRef,
  useSyncExternalStore,
  type MouseEvent,
} from "react";

import type { ArcaBlockRenderContext, ArcaBlockRendererRegistry } from "./registry";
import { ArcaListItemFrame } from "./text_blocks";
import { arcaStyled, resolveCalloutTone } from "./theme";
import {
  getBlockSlotChildren,
  normalizeArcaHexId,
  readBlockFloatField,
  readBlockStringField,
  type ArcaBlockNodeSnapshot,
} from "./types";

// MARK: - Pure Overflow-Safe Column Weight Normalization

/** Parses a `core.column@1` `width` (`decimal_percent` string or numeric field). */
export function parseColumnDecimalPercent(
  block: ArcaBlockNodeSnapshot,
): number | null {
  const rawText = readBlockStringField(block, "width");
  if (rawText !== null) {
    const trimmed = rawText.trim();
    const numericPart = trimmed.endsWith("%") ? trimmed.slice(0, -1).trim() : trimmed;
    if (numericPart.length === 0) {
      return null;
    }
    const parsed = Number(numericPart);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
  }
  const numeric = readBlockFloatField(block, "width");
  return numeric !== null && Number.isFinite(numeric) && numeric > 0
    ? numeric
    : null;
}

/**
 * Finite/overflow-safe proportional column weight normalization.
 * Filters `Number.isFinite(w) && w > 0`, scales by `maxWeight` BEFORE summing
 * so huge finite weights like `1e308` never overflow to `Infinity`/`NaN`, and
 * falls back to equal `1 / count` fractions when no valid weights exist.
 */
export function normalizeColumnGroupWeights(
  rawWidths: readonly (number | null | undefined)[],
): readonly number[] {
  const count = rawWidths.length;
  if (count === 0) {
    return Object.freeze([]);
  }

  const valid: Array<number | null> = rawWidths.map((w) =>
    typeof w === "number" && Number.isFinite(w) && w > 0 ? w : null,
  );
  const specified = valid.filter((w): w is number => w !== null);

  if (specified.length === 0) {
    const equal = 1 / count;
    return Object.freeze(new Array<number>(count).fill(equal));
  }

  let maxSpecified = 0;
  for (const w of specified) {
    if (w > maxSpecified) {
      maxSpecified = w;
    }
  }
  if (!Number.isFinite(maxSpecified) || maxSpecified <= 0) {
    const equal = 1 / count;
    return Object.freeze(new Array<number>(count).fill(equal));
  }

  // Scale by maxSpecified BEFORE summing to prevent 1e308 + 1e308 -> Infinity!
  const scaledSpecified = valid.map((w) => (w !== null ? w / maxSpecified : null));
  const unspecifiedCount = count - specified.length;
  let fallbackScaled = 0;
  if (unspecifiedCount > 0) {
    let scaledSum = 0;
    for (const s of scaledSpecified) {
      if (s !== null) {
        scaledSum += s;
      }
    }
    const rawSumEstimate = scaledSum * maxSpecified;
    if (
      maxSpecified <= 100 &&
      Number.isFinite(rawSumEstimate) &&
      rawSumEstimate < 100
    ) {
      const remaining = Math.max(100 - rawSumEstimate, unspecifiedCount * 20);
      fallbackScaled = remaining / unspecifiedCount / maxSpecified;
    } else {
      fallbackScaled = Math.max(0.2, scaledSum / Math.max(1, specified.length));
    }
  }

  const filled = scaledSpecified.map((s) => (s !== null ? s : fallbackScaled));
  let total = 0;
  for (const v of filled) {
    total += v;
  }
  if (!Number.isFinite(total) || total <= 0) {
    const equal = 1 / count;
    return Object.freeze(new Array<number>(count).fill(equal));
  }
  return Object.freeze(filled.map((v) => v / total));
}

// MARK: - 1. core.blockquote@1

function ArcaBlockquoteBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  return createElement(
    ArcaListItemFrame,
    { context, supportsListGutter: true },
    createElement(
      "blockquote",
      {
        "data-arca-blockquote": "true",
        style: arcaStyled(context.unstyled, {
          margin: 0,
          padding: "8px 12px",
          borderInlineStart:
            "3px solid var(--arca-blockquote-accent, rgba(59, 130, 246, 0.65))",
          borderRadius: "var(--arca-radius-sm, 5px)",
          background:
            "var(--arca-blockquote-bg, rgba(128, 128, 128, 0.06))",
        }),
      },
      context.renderSlot("content"),
    ),
  );
}

// MARK: - 2. core.callout@1

function ArcaCalloutBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const variant = readBlockStringField(context.block, "variant");
  const bgCss = readBlockStringField(context.block, "background_color");
  const rawIcon = readBlockStringField(context.block, "icon")?.trim();
  const tone = resolveCalloutTone(variant, bgCss);
  const iconText = rawIcon && rawIcon.length > 0 ? rawIcon : tone.defaultIcon;

  return createElement(
    "aside",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      "data-arca-callout": "true",
      "data-arca-callout-variant": tone.variant,
      style: arcaStyled(context.unstyled, {
        display: "flex",
        alignItems: "flex-start",
        gap: "10px",
        padding: "12px",
        borderRadius: "var(--arca-radius, 8px)",
        border: `1px solid ${tone.border}`,
        background: tone.background,
      }),
    },
    createElement(
      "span",
      {
        "data-arca-callout-icon": "true",
        "aria-hidden": "true",
        style: arcaStyled(context.unstyled, {
          flexShrink: 0,
          lineHeight: 1.4,
          color: tone.accent,
        }),
      },
      iconText,
    ),
    createElement(
      "div",
      {
        style: arcaStyled(context.unstyled, { flex: "1 1 0%", minWidth: 0 }),
      },
      context.renderSlot("content"),
    ),
  );
}

// MARK: - 3. core.details@1 (Local-Only Ephemeral Disclosure State)

function ArcaDetailsBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { block, blockId, localState, unstyled } = context;

  const subscribeOpen = useCallback(
    (listener: () => void) => localState.subscribeDetailsOpen(blockId, listener),
    [localState, blockId],
  );
  const getOpen = useCallback(
    () => localState.isDetailsOpen(blockId, false),
    [localState, blockId],
  );
  const isOpen = useSyncExternalStore(subscribeOpen, getOpen, getOpen);

  const summaryChildren = getBlockSlotChildren(block, "summary");

  const handleToggleButton = useCallback(
    (event: MouseEvent<HTMLButtonElement>) => {
      event.preventDefault();
      event.stopPropagation();
      localState.toggleDetailsOpen(blockId, false);
    },
    [localState, blockId],
  );

  const handleSummaryClick = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      // Allow clicking or editing inside rich-text editors in summary without toggling disclosure.
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "TEXTAREA" ||
          target.isContentEditable ||
          target.closest?.('[data-arca-rich-editor="true"], [contenteditable="true"]'))
      ) {
        event.preventDefault();
        return;
      }
      event.preventDefault();
      localState.toggleDetailsOpen(blockId, false);
    },
    [localState, blockId],
  );

  const handleSummaryKeyUp = useCallback(
    (event: React.KeyboardEvent<HTMLElement>) => {
      // Prevent browser default Space/Enter summary toggle while typing inside summary editor.
      const target = event.target as HTMLElement | null;
      if (
        (event.key === " " || event.key === "Enter") &&
        target &&
        (target.isContentEditable ||
          target.closest?.('[data-arca-rich-editor="true"], [contenteditable="true"]'))
      ) {
        event.preventDefault();
      }
    },
    [],
  );

  return createElement(
    "details",
    {
      open: isOpen,
      "data-arca-block-id": blockId,
      "data-arca-block-type": block.typeId,
      "data-arca-details": "true",
      "data-arca-details-open": isOpen ? "true" : "false",
      style: arcaStyled(unstyled, {
        borderRadius: "var(--arca-radius, 8px)",
        border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
        background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
      }),
    },
    createElement(
      "summary",
      {
        "data-arca-details-summary": "true",
        onClick: handleSummaryClick,
        onKeyUp: handleSummaryKeyUp,
        style: arcaStyled(unstyled, {
          display: "flex",
          alignItems: "flex-start",
          gap: "8px",
          padding: "8px 10px",
          listStyle: "none",
          cursor: "pointer",
        }),
      },
      createElement(
        "button",
        {
          type: "button",
          "data-arca-details-toggle": "true",
          "aria-expanded": isOpen,
          "aria-label": isOpen ? "Collapse details" : "Expand details",
          onClick: handleToggleButton,
          style: arcaStyled(unstyled, {
            border: "none",
            background: "transparent",
            color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
            padding: "0 4px",
            cursor: "pointer",
            fontSize: "12px",
            lineHeight: 1.6,
            flexShrink: 0,
          }),
        },
        isOpen ? "▾" : "▸",
      ),
      createElement(
        "div",
        {
          style: arcaStyled(unstyled, { flex: "1 1 0%", minWidth: 0 }),
        },
        summaryChildren.length > 0
          ? context.renderSlot("summary")
          : createElement(
              "span",
              {
                style: arcaStyled(unstyled, { fontWeight: 500 }),
              },
              "Details",
            ),
      ),
    ),
    isOpen
      ? createElement(
          "div",
          {
            "data-arca-details-content": "true",
            style: arcaStyled(unstyled, {
              padding: "10px 12px 10px 30px",
              borderTop:
                "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
            }),
          },
          context.renderSlot("content"),
        )
      : null,
  );
}

// MARK: - 4 & 5. core.column-group@1 + core.column@1

function ArcaColumnGroupBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { dataSource } = context;
  const columnIds = getBlockSlotChildren(context.block, "columns");
  const columnIdsKey = columnIds.join(",");

  const snapshotCacheRef = useRef<{
    readonly idsKey: string;
    readonly refs: readonly (ArcaBlockNodeSnapshot | null)[];
  } | null>(null);

  const subscribeColumns = useCallback(
    (listener: () => void) => {
      const unsubs: Array<() => void> = [];
      for (const colId of columnIds) {
        unsubs.push(dataSource.subscribeBlock(colId, listener));
      }
      return () => {
        for (const unsub of unsubs) {
          unsub();
        }
      };
    },
    [dataSource, columnIdsKey],
  );

  const getColumnBlocksSnapshot = useCallback((): readonly (ArcaBlockNodeSnapshot | null)[] => {
    const nextRefs = columnIds.map((colId) => dataSource.getBlock(colId));
    const prev = snapshotCacheRef.current;
    if (
      prev !== null &&
      prev.idsKey === columnIdsKey &&
      prev.refs.length === nextRefs.length &&
      prev.refs.every((entry, idx) => Object.is(entry, nextRefs[idx]))
    ) {
      return prev.refs;
    }
    const frozen = Object.freeze(nextRefs);
    snapshotCacheRef.current = { idsKey: columnIdsKey, refs: frozen };
    return frozen;
  }, [dataSource, columnIdsKey]);

  const columnBlocks = useSyncExternalStore(
    subscribeColumns,
    getColumnBlocksSnapshot,
    getColumnBlocksSnapshot,
  );

  const rawWidths = columnBlocks.map((colBlock) =>
    colBlock ? parseColumnDecimalPercent(colBlock) : null,
  );
  const weights = normalizeColumnGroupWeights(rawWidths);

  return createElement(
    "div",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      "data-arca-column-group": "true",
      "data-arca-column-count": String(columnIds.length),
      "data-arca-column-weights": weights.map((w) => w.toFixed(4)).join(","),
      style: arcaStyled(context.unstyled, {
        display: "grid",
        gridTemplateColumns:
          weights.length > 0
            ? weights.map((w) => `minmax(0, ${w}fr)`).join(" ")
            : undefined,
        gap: "14px",
        alignItems: "start",
      }),
    },
    ...columnIds.map((colId) =>
      createElement(
        React.Fragment,
        { key: normalizeArcaHexId(colId) },
        context.renderBlock(colId),
      ),
    ),
  );
}

function ArcaColumnBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const width = parseColumnDecimalPercent(context.block);
  const createParagraphInColumn = useCallback(() => {
    if (!context.isEditable) return;
    void context.dataSource
      .createBlock(
        { kind: "paragraph", text: "" },
        { target: { kind: "slot", parentIdHex: context.blockId, slot: "content" } },
      )
      .then((res) => {
        if (res.textId) context.setFocusedTextId(res.textId);
      })
      .catch(() => undefined);
  }, [context]);

  return createElement(
    "div",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      "data-arca-column": "true",
      "data-arca-column-width": width !== null ? String(width) : undefined,
      style: arcaStyled(context.unstyled, {
        minWidth: 0,
      }),
    },
    context.renderSlot("content", {
      emptyFallback: context.isEditable
        ? createElement("div", {
            "data-arca-column-empty": "true",
            role: "button",
            tabIndex: 0,
            onClick: createParagraphInColumn,
            onKeyDown: (event: React.KeyboardEvent<HTMLDivElement>) => {
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                createParagraphInColumn();
              }
            },
            style: arcaStyled(context.unstyled, {
              minHeight: "1.5rem",
              cursor: "text",
            }),
          })
        : undefined,
    }),
  );
}

/** Registers all 5 official container block renderers (`@1`). */
export function registerOfficialContainerBlocks(
  registry: ArcaBlockRendererRegistry,
): void {
  registry.register(
    "core.blockquote",
    (context) => createElement(ArcaBlockquoteBlock, { context }),
    1,
  );
  registry.register(
    "core.callout",
    (context) => createElement(ArcaCalloutBlock, { context }),
    1,
  );
  registry.register(
    "core.details",
    (context) => createElement(ArcaDetailsBlock, { context }),
    1,
  );
  registry.register(
    "core.column-group",
    (context) => createElement(ArcaColumnGroupBlock, { context }),
    1,
  );
  registry.register(
    "core.column",
    (context) => createElement(ArcaColumnBlock, { context }),
    1,
  );
}
