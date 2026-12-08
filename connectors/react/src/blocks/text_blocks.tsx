import React, {
  createElement,
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";

import { Cbor } from "@arca9/collab/client";

import { reportArcaCommandError } from "./command_refusal";

import { getFootnoteOrdinal, parseArcaBlockStyle } from "./derivations";
import type { ArcaBlockRenderContext, ArcaBlockRendererRegistry } from "./registry";
import { ArcaBlockTextEditor } from "./rich_text";
import { arcaStyled, resolveThemeHeadingSize, sanitizeCssColor } from "./theme";
import {
  readBlockIntField,
  readBlockOwnedTextId,
  readBlockStringField,
  type ArcaListOrdinalEntry,
} from "./types";

const NOOP_SUBSCRIBE = (): (() => void) => () => {};
const GET_NULL_ORDINAL = (): ArcaListOrdinalEntry | null => null;

const VALID_LIST_TYPES = new Set(["bulleted", "numbered", "task"]);

export interface ArcaListItemFrameProps {
  readonly context: ArcaBlockRenderContext;
  readonly supportsListGutter?: boolean;
  readonly children?: ReactNode;
}

/**
 * Shared block-style & flat-list gutter wrapper (`ADR-0023` L1-L3, Decision 4).
 * Subscribes ONLY to `dataSource.subscribeListOrdinal(blockId)` when the block
 * carries a valid `list_type`, and strictly gates task checkbox writes on `context.isEditable`.
 */
export function ArcaListItemFrame({
  context,
  supportsListGutter = true,
  children,
}: ArcaListItemFrameProps): React.ReactElement {
  const { block, blockId, dataSource, isEditable, unstyled } = context;
  const blockStyle = parseArcaBlockStyle(block);
  const rawListType = supportsListGutter
    ? readBlockStringField(block, "list_type")
    : null;
  const hasListType = rawListType !== null && VALID_LIST_TYPES.has(rawListType);

  const subscribeOrdinal = useCallback(
    (listener: () => void) =>
      hasListType ? dataSource.subscribeListOrdinal(blockId, listener) : NOOP_SUBSCRIBE(),
    [dataSource, blockId, hasListType],
  );
  const getOrdinal = useCallback(
    () => (hasListType ? dataSource.getListOrdinal(blockId) : GET_NULL_ORDINAL()),
    [dataSource, blockId, hasListType],
  );
  const ordinalEntry = useSyncExternalStore(
    subscribeOrdinal,
    getOrdinal,
    getOrdinal,
  );

  const handleTaskToggle = useCallback(() => {
    if (!isEditable || !ordinalEntry || ordinalEntry.kind !== "task") {
      return;
    }
    const nextChecked = !(ordinalEntry.checked === true);
    void dataSource
      .setBlockField(blockId, "checked", null, Cbor.bool(nextChecked))
      .catch((error) => {
        reportArcaCommandError(context.actions, error);
      });
  }, [blockId, context.actions, dataSource, isEditable, ordinalEntry]);

  const frameStyle = arcaStyled(unstyled, {
    display: ordinalEntry ? "flex" : "block",
    alignItems: ordinalEntry ? "baseline" : undefined,
    gap: ordinalEntry ? "8px" : undefined,
    paddingInlineStart:
      blockStyle.indent > 0
        ? `calc(${blockStyle.indent} * var(--arca-indent-step, 24px))`
        : undefined,
    textAlign: blockStyle.textAlign ?? undefined,
    lineHeight: blockStyle.lineHeight ?? undefined,
    textIndent:
      !ordinalEntry && blockStyle.textIndent !== 0
        ? `${blockStyle.textIndent * 12}px`
        : undefined,
  });

  let gutter: ReactNode = null;
  if (ordinalEntry) {
    if (ordinalEntry.kind === "task") {
      const isChecked = ordinalEntry.checked === true;
      gutter = createElement("input", {
        type: "checkbox",
        checked: isChecked,
        disabled: !isEditable,
        "data-arca-task-checkbox": "true",
        "aria-label": isChecked
          ? isEditable
            ? "Completed task"
            : "Completed task (read-only)"
          : isEditable
            ? "Incomplete task"
            : "Incomplete task (read-only)",
        style: arcaStyled(unstyled, {
          margin: 0,
          flexShrink: 0,
          cursor: isEditable ? "pointer" : "default",
          accentColor: "var(--arca-accent, #2563eb)",
        }),
        onChange: handleTaskToggle,
      });
    } else {
      gutter = createElement(
        "span",
        {
          "data-arca-list-marker": ordinalEntry.marker,
          "data-arca-list-kind": ordinalEntry.kind,
          "aria-hidden": "true",
          style: arcaStyled(unstyled, {
            minWidth: "var(--arca-list-gutter, 24px)",
            textAlign: "end",
            flexShrink: 0,
            color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
            fontVariantNumeric:
              ordinalEntry.kind === "numbered" ? "tabular-nums" : undefined,
            userSelect: "none",
          }),
        },
        ordinalEntry.marker,
      );
    }
  }

  return createElement(
    "div",
    {
      "data-arca-block-id": blockId,
      "data-arca-block-type": block.typeId,
      "data-arca-list-kind": ordinalEntry?.kind,
      "data-arca-list-ordinal":
        ordinalEntry?.ordinal !== null && ordinalEntry?.ordinal !== undefined
          ? String(ordinalEntry.ordinal)
          : undefined,
      "data-arca-task-checked":
        ordinalEntry?.kind === "task"
          ? String(ordinalEntry.checked === true)
          : undefined,
      "data-arca-indent": blockStyle.indent > 0 ? String(blockStyle.indent) : undefined,
      "data-arca-text-align": blockStyle.textAlign ?? undefined,
      style: frameStyle,
    },
    gutter,
    createElement(
      "div",
      {
        "data-arca-list-content": ordinalEntry ? "true" : undefined,
        style: ordinalEntry
          ? arcaStyled(unstyled, {
              flex: "1 1 0%",
              minWidth: 0,
              opacity:
                ordinalEntry.kind === "task" && ordinalEntry.checked === true
                  ? 0.65
                  : undefined,
            })
          : undefined,
      },
      children,
    ),
  );
}

// MARK: - 1. core.paragraph@1

function ArcaParagraphBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const textId = readBlockOwnedTextId(context.block, "text");
  return createElement(
    ArcaListItemFrame,
    { context, supportsListGutter: true },
    createElement(
      "p",
      {
        "data-arca-paragraph": "true",
        style: arcaStyled(context.unstyled, {
          margin: 0,
          fontSize: "var(--arca-body-font-size, 15px)",
          lineHeight: 1.6,
        }),
      },
      createElement(ArcaBlockTextEditor, {
        textId,
        blockId: context.blockId,
        dataSource: context.dataSource,
        isEditable: context.isEditable,
        textPolicy: "rich",
        controller: context.editorController ?? null,
        localState: context.localState,
        actions: context.actions,
        unstyled: context.unstyled,
        placeholder: context.canEditInline ? "Type text…" : undefined,
        ariaLabel: "Paragraph",
        linkSchemes: context.linkSchemes,
        shortcuts: context.shortcuts,
        focusedTextId: context.focusedTextId,
        onFocusText: context.setFocusedTextId,
        onBlurText: context.onBlurText,
      }),
    ),
  );
}

// MARK: - 2. core.heading@1

function ArcaHeadingBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const rawLevel = readBlockIntField(context.block, "level") ?? 1;
  const level = Math.min(6, Math.max(1, rawLevel));
  const tagName = `h${level}` as "h1" | "h2" | "h3" | "h4" | "h5" | "h6";
  const textId = readBlockOwnedTextId(context.block, "text");
  const fontSize = resolveThemeHeadingSize(context.theme, level);

  return createElement(
    ArcaListItemFrame,
    { context, supportsListGutter: true },
    createElement(
      tagName,
      {
        id: `arca-heading-${context.blockId}`,
        "data-arca-heading-level": String(level),
        style: arcaStyled(context.unstyled, {
          margin: level <= 2 ? "10px 0 4px 0" : "6px 0 2px 0",
          fontSize,
          fontWeight: level <= 2 ? 700 : 600,
          lineHeight: 1.3,
          letterSpacing: level === 1 ? "-0.015em" : undefined,
        }),
      },
      createElement(ArcaBlockTextEditor, {
        textId,
        blockId: context.blockId,
        dataSource: context.dataSource,
        isEditable: context.isEditable,
        textPolicy: "rich",
        controller: context.editorController ?? null,
        localState: context.localState,
        actions: context.actions,
        unstyled: context.unstyled,
        placeholder: context.canEditInline ? `Heading ${level}` : undefined,
        ariaLabel: `Heading level ${level}`,
        linkSchemes: context.linkSchemes,
        shortcuts: context.shortcuts,
        focusedTextId: context.focusedTextId,
        onFocusText: context.setFocusedTextId,
        onBlurText: context.onBlurText,
      }),
    ),
  );
}

// MARK: - 3. core.code-block@1

function ArcaCodeBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const languageRaw = readBlockStringField(context.block, "language")?.trim();
  const language =
    languageRaw && languageRaw.length > 0 ? languageRaw : "plain text";
  const codeTextId = readBlockOwnedTextId(context.block, "code");
  const [copied, setCopied] = useState(false);
  const resetTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (resetTimerRef.current !== null) {
        clearTimeout(resetTimerRef.current);
        resetTimerRef.current = null;
      }
    };
  }, []);

  const handleCopy = useCallback(() => {
    const codeText =
      codeTextId !== null
        ? (context.dataSource.getText(codeTextId)?.visibleText ?? "")
        : "";
    try {
      if (
        typeof navigator !== "undefined" &&
        navigator.clipboard &&
        typeof navigator.clipboard.writeText === "function"
      ) {
        void navigator.clipboard.writeText(codeText).catch(() => {});
      }
    } catch {
      // Ignore clipboard permission errors in non-secure / headless environments.
    }
    setCopied(true);
    if (resetTimerRef.current !== null) {
      clearTimeout(resetTimerRef.current);
    }
    resetTimerRef.current = setTimeout(() => {
      resetTimerRef.current = null;
      setCopied(false);
    }, 1500);
  }, [codeTextId, context.dataSource]);

  return createElement(
    ArcaListItemFrame,
    { context, supportsListGutter: false },
    createElement(
      "figure",
      {
        "data-arca-code-block": "true",
        "data-arca-code-language": language,
        style: arcaStyled(context.unstyled, {
          margin: 0,
          borderRadius: "var(--arca-radius, 8px)",
          border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
          background: "var(--arca-code-bg, rgba(128, 128, 128, 0.08))",
          overflow: "hidden",
        }),
      },
      createElement(
        "div",
        {
          "data-arca-code-header": "true",
          style: arcaStyled(context.unstyled, {
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            padding: "6px 12px",
            borderBottom: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
            background: "var(--arca-code-header-bg, rgba(128, 128, 128, 0.12))",
            fontSize: "var(--arca-caption-font-size, 12px)",
          }),
        },
        createElement(
          "span",
          {
            "data-arca-code-language-badge": "true",
            style: arcaStyled(context.unstyled, {
              fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
              color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
            }),
          },
          language,
        ),
        createElement(
          "button",
          {
            type: "button",
            "data-arca-code-copy": "true",
            "aria-label": copied ? "Copied code" : "Copy code",
            style: arcaStyled(context.unstyled, {
              border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
              borderRadius: "var(--arca-radius-sm, 5px)",
              background: "transparent",
              color: "inherit",
              fontSize: "var(--arca-caption-font-size, 12px)",
              padding: "2px 8px",
              cursor: "pointer",
            }),
            onClick: handleCopy,
          },
          copied ? "Copied" : "Copy",
        ),
      ),
      createElement(
        "pre",
        {
          style: arcaStyled(context.unstyled, {
            margin: 0,
            padding: "12px",
            overflowX: "auto",
            fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
            fontSize: "var(--arca-code-font-size, 13px)",
            lineHeight: 1.5,
          }),
        },
        createElement(
          "code",
          null,
          createElement(ArcaBlockTextEditor, {
            textId: codeTextId,
            blockId: context.blockId,
            dataSource: context.dataSource,
            isEditable: context.isEditable,
            textPolicy: "plain",
            controller: context.editorController ?? null,
            localState: context.localState,
            actions: context.actions,
            unstyled: context.unstyled,
            monospace: true,
            placeholder: context.canEditInline ? "// Code…" : undefined,
            ariaLabel: `Code block (${language})`,
            shortcuts: context.shortcuts,
            focusedTextId: context.focusedTextId,
            onFocusText: context.setFocusedTextId,
            onBlurText: context.onBlurText,
          }),
        ),
      ),
    ),
  );
}

// MARK: - 4. core.equation@1

function ArcaEquationBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const texId = readBlockOwnedTextId(context.block, "tex");
  return createElement(
    "div",
    {
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      "data-arca-equation": "true",
      style: arcaStyled(context.unstyled, {
        display: "flex",
        flexDirection: "column",
        gap: "6px",
        padding: "12px",
        borderRadius: "var(--arca-radius, 8px)",
        border: "1px solid rgba(139, 92, 246, 0.28)",
        background: "var(--arca-equation-bg, rgba(139, 92, 246, 0.08))",
      }),
    },
    createElement(
      "span",
      {
        "data-arca-equation-badge": "true",
        style: arcaStyled(context.unstyled, {
          alignSelf: "flex-start",
          fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          fontSize: "11px",
          fontWeight: 600,
          color: "#6d28d9",
          padding: "1px 6px",
          borderRadius: "999px",
          background: "rgba(139, 92, 246, 0.14)",
        }),
      },
      "TeX",
    ),
    createElement(
      "div",
      {
        style: arcaStyled(context.unstyled, {
          fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          fontSize: "var(--arca-code-font-size, 13px)",
          textAlign: "center",
        }),
      },
      createElement(ArcaBlockTextEditor, {
        textId: texId,
        blockId: context.blockId,
        dataSource: context.dataSource,
        isEditable: context.isEditable,
        textPolicy: "plain",
        controller: context.editorController ?? null,
        localState: context.localState,
        actions: context.actions,
        unstyled: context.unstyled,
        monospace: true,
        placeholder: context.canEditInline ? "E = mc^2" : undefined,
        ariaLabel: "Block equation",
        shortcuts: context.shortcuts,
        focusedTextId: context.focusedTextId,
        onFocusText: context.setFocusedTextId,
        onBlurText: context.onBlurText,
      }),
    ),
  );
}

// MARK: - 5. core.horizontal-rule@1

function ArcaHorizontalRuleBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  return createElement("hr", {
    "data-arca-block-id": context.blockId,
    "data-arca-block-type": context.block.typeId,
    style: arcaStyled(context.unstyled, {
      border: "none",
      borderTop: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
      margin: "12px 0",
    }),
  });
}

// MARK: - 6. core.toc@1

function ArcaTocBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { dataSource, actions, unstyled } = context;
  const subscribeToc = useCallback(
    (listener: () => void) => dataSource.subscribeToc(listener),
    [dataSource],
  );
  const getTocEntries = useCallback(
    () => dataSource.getTocEntries(),
    [dataSource],
  );
  const entries = useSyncExternalStore(
    subscribeToc,
    getTocEntries,
    getTocEntries,
  );
  const safeColor = sanitizeCssColor(readBlockStringField(context.block, "color"));

  return createElement(
    "nav",
    {
      "aria-label": "Table of Contents",
      "data-arca-block-id": context.blockId,
      "data-arca-block-type": context.block.typeId,
      "data-arca-toc": "true",
      "data-arca-toc-color": safeColor ?? undefined,
      style: arcaStyled(unstyled, {
        padding: "12px",
        borderRadius: "var(--arca-radius, 8px)",
        border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
        background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
        color: safeColor ?? undefined,
      }),
    },
    createElement(
      "div",
      {
        "data-arca-toc-header": "true",
        style: arcaStyled(unstyled, {
          fontSize: "var(--arca-caption-font-size, 12px)",
          fontWeight: 600,
          textTransform: "uppercase",
          letterSpacing: "0.04em",
          color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
          marginBottom: "8px",
        }),
      },
      "Table of Contents",
    ),
    entries.length === 0
      ? createElement(
          "div",
          {
            "data-arca-toc-empty": "true",
            style: arcaStyled(unstyled, {
              fontSize: "var(--arca-caption-font-size, 12px)",
              color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
            }),
          },
          "Add headings to populate the outline.",
        )
      : createElement(
          "ol",
          {
            style: arcaStyled(unstyled, {
              listStyle: "none",
              margin: 0,
              padding: 0,
              display: "flex",
              flexDirection: "column",
              gap: "4px",
            }),
          },
          ...entries.map((entry) =>
            createElement(
              "li",
              {
                key: entry.componentId,
                style: arcaStyled(unstyled, {
                  paddingInlineStart: `${Math.max(0, entry.level - 1) * 14}px`,
                }),
              },
              createElement(
                "button",
                {
                  type: "button",
                  "data-arca-toc-target": entry.componentId,
                  "data-arca-toc-level": String(entry.level),
                  style: arcaStyled(unstyled, {
                    display: "flex",
                    alignItems: "baseline",
                    gap: "6px",
                    width: "100%",
                    textAlign: "start",
                    border: "none",
                    background: "transparent",
                    color: "inherit",
                    padding: "2px 0",
                    cursor: "pointer",
                    font: "inherit",
                    fontSize: "var(--arca-body-font-size, 15px)",
                  }),
                  onClick: () => {
                    actions.onSelectHeading?.(entry.componentId);
                  },
                },
                createElement(
                  "span",
                  {
                    style: arcaStyled(unstyled, {
                      fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
                      fontSize: "11px",
                      color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                    }),
                  },
                  `H${entry.level}`,
                ),
                createElement(
                  "span",
                  null,
                  entry.title.length > 0 ? entry.title : "Untitled Heading",
                ),
              ),
            ),
          ),
        ),
  );
}

// MARK: - 7. core.footnote-definition@1

function ArcaFootnoteDefinitionBlock({
  context,
}: {
  readonly context: ArcaBlockRenderContext;
}): React.ReactElement {
  const { block, blockId, dataSource, unstyled } = context;
  const identifier = readBlockStringField(block, "identifier") ?? "";
  const subscribeFootnotes = useCallback(
    (listener: () => void) => dataSource.subscribeFootnotes(listener),
    [dataSource],
  );
  const getFootnoteIndex = useCallback(
    () => dataSource.getFootnoteIndex(),
    [dataSource],
  );
  const footnoteIndex = useSyncExternalStore(
    subscribeFootnotes,
    getFootnoteIndex,
    getFootnoteIndex,
  );
  const ordinal = identifier.length > 0 ? getFootnoteOrdinal(footnoteIndex, identifier) : null;
  const badgeText =
    ordinal !== null
      ? `[${ordinal}]`
      : `[${identifier.length > 0 ? identifier : "fn"}]`;

  return createElement(
    "aside",
    {
      id: identifier.length > 0 ? `arca-footnote-${identifier}` : undefined,
      "data-arca-block-id": blockId,
      "data-arca-block-type": block.typeId,
      "data-arca-footnote-identifier": identifier || undefined,
      "data-arca-footnote-ordinal": ordinal !== null ? String(ordinal) : undefined,
      style: arcaStyled(unstyled, {
        display: "flex",
        alignItems: "flex-start",
        gap: "10px",
        padding: "6px 10px",
        borderRadius: "var(--arca-radius-sm, 5px)",
        background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
      }),
    },
    createElement(
      "span",
      {
        "data-arca-footnote-badge": "true",
        style: arcaStyled(unstyled, {
          fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          fontSize: "var(--arca-caption-font-size, 12px)",
          fontWeight: 600,
          color: "#b45309",
          padding: "2px 6px",
          borderRadius: "4px",
          background: "rgba(217, 119, 6, 0.14)",
          flexShrink: 0,
        }),
      },
      badgeText,
    ),
    createElement(
      "div",
      {
        style: arcaStyled(unstyled, { flex: "1 1 0%", minWidth: 0 }),
      },
      context.renderSlot("content"),
    ),
  );
}

/** Registers all 7 official text & document-structure block renderers (`@1`). */
export function registerOfficialTextBlocks(
  registry: ArcaBlockRendererRegistry,
): void {
  registry.register(
    "core.paragraph",
    (context) => createElement(ArcaParagraphBlock, { context }),
    1,
  );
  registry.register(
    "core.heading",
    (context) => createElement(ArcaHeadingBlock, { context }),
    1,
  );
  registry.register(
    "core.code-block",
    (context) => createElement(ArcaCodeBlock, { context }),
    1,
  );
  registry.register(
    "core.equation",
    (context) => createElement(ArcaEquationBlock, { context }),
    1,
  );
  registry.register(
    "core.horizontal-rule",
    (context) => createElement(ArcaHorizontalRuleBlock, { context }),
    1,
  );
  registry.register(
    "core.toc",
    (context) => createElement(ArcaTocBlock, { context }),
    1,
  );
  registry.register(
    "core.footnote-definition",
    (context) => createElement(ArcaFootnoteDefinitionBlock, { context }),
    1,
  );
}
