import React, {
  createElement,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type MouseEvent,
  type ReactNode,
} from "react";

import {
  Cbor,
  mentionValue,
  type CborValue,
  type InlineView,
  type MarkBoundaryMode,
} from "@arca9/collab/client";

import {
  utf16OffsetToScalarIndex,
  type ArcaBlockDataSource,
  type ArcaBlockLocalState,
} from "./data_source";
import { getFootnoteOrdinal, validateRemoteMediaUrl } from "./derivations";
import {
  defaultArcaMarkBoundaryMode,
  isArcaMarkActiveAcrossRange,
  normalizeArcaMarkCborValue,
  normalizeArcaMarkKey,
  type ArcaBlockCreateSpec,
  type ArcaPendingMarkOp,
} from "./editor_commands";
import type {
  ArcaBlockPasteLocation,
  ArcaEditorController,
  ArcaEditorSelectionState,
  ArcaMentionTriggerEvent,
  ArcaSlashTriggerEvent,
} from "./editor_controller";
import {
  applyUtf16SelectionToDom,
  detectInlineTrigger,
  detectMarkdownBlockShortcut,
  extractCanonicalTextFromDom,
  parseRichHtmlPaste,
  readDomSelectionUtf16,
} from "./rich_text_dom";
import { arcaStyled, sanitizeCssColor } from "./theme";
import {
  normalizeArcaHexId,
  readBlockStringField,
  type ArcaBlockActions,
  type ArcaFootnoteIndex,
  type ArcaTextNodeSnapshot,
} from "./types";

const EMPTY_FOOTNOTE_INDEX: ArcaFootnoteIndex = Object.freeze({
  entries: Object.freeze([]),
  byIdentifier: new Map(),
});

const NOOP_SUBSCRIBE = (): (() => void) => () => {};
const GET_EMPTY_FOOTNOTES = (): ArcaFootnoteIndex => EMPTY_FOOTNOTE_INDEX;

export type ArcaNormalizedInlineKind =
  | "core.mention"
  | "core.date"
  | "core.inline-equation"
  | "core.footnote-reference";

/** Resolved formatting marks active on one contiguous Unicode-scalar text run. */
export interface ArcaResolvedTextMarks {
  readonly bold: boolean;
  readonly italic: boolean;
  readonly underline: boolean;
  readonly strikethrough: boolean;
  readonly code: boolean;
  readonly superscript: boolean;
  readonly subscript: boolean;
  readonly kbd: boolean;
  readonly highlight: boolean;
  readonly color: string | null;
  readonly background: string | null;
  readonly fontSize: string | null;
  readonly fontFamily: string | null;
  readonly linkUrl: string | null;
  readonly comment: string | boolean | null;
}

export type ArcaRichTextSegment =
  | {
      readonly kind: "text";
      readonly text: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly marks: ArcaResolvedTextMarks;
    }
  | {
      readonly kind: "inline";
      readonly index: number;
      readonly inlineKind: ArcaNormalizedInlineKind | null;
      readonly rawKind: string;
      readonly displayLabel: string;
      readonly value: CborValue;
      readonly marks: ArcaResolvedTextMarks;
      readonly ref: string | null;
      readonly label: string | null;
      readonly dateValue: string | null;
      readonly tex: string | null;
      readonly identifier: string | null;
      readonly ordinal: number | null;
    };

export interface ArcaUtf16ReplacementDiff {
  readonly startUtf16: number;
  readonly deleteLenUtf16: number;
  readonly insertedText: string;
}

/**
 * WASM-free surrogate-safe minimal single-span UTF-16 replacement diff transforming
 * `previous` into `next`.
 */
export function computeBlockUtf16ReplacementDiff(
  previous: string,
  next: string,
): ArcaUtf16ReplacementDiff | null {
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

function normalizeInlineKind(rawKind: string): ArcaNormalizedInlineKind | null {
  switch (rawKind) {
    case "core.mention":
    case "mention":
      return "core.mention";
    case "core.date":
    case "date":
      return "core.date";
    case "core.inline-equation":
    case "inline_equation":
    case "inline-equation":
      return "core.inline-equation";
    case "core.footnote-reference":
    case "footnote_ref":
    case "footnote-reference":
      return "core.footnote-reference";
    default:
      return null;
  }
}

function extractCborMapString(value: CborValue, key: string): string | null {
  if (value.kind !== "map") {
    return null;
  }
  for (const [k, v] of value.value) {
    if (k.kind === "text" && k.value === key && v.kind === "text") {
      return v.value;
    }
  }
  return null;
}

function extractLinkUrl(value: CborValue): string | null {
  let raw: string | null = null;
  if (value.kind === "text") {
    raw = value.value;
  } else if (value.kind === "map") {
    raw = extractCborMapString(value, "url") ?? extractCborMapString(value, "href");
  }
  return raw !== null ? validateRemoteMediaUrl(raw) : null;
}

const SAFE_FONT_SIZE_PATTERN =
  /^(\d+(?:\.\d+)?)(px|pt|em|rem|%)?$/i;

function formatClampedFontNumber(n: number): string {
  return String(Number(n.toFixed(4)));
}

function sanitizeFontSize(value: CborValue): string | null {
  if (value.kind === "uint" || value.kind === "nint") {
    const n = Number(value.value);
    if (!Number.isFinite(n) || n <= 0) {
      return null;
    }
    return `${formatClampedFontNumber(Math.min(144, Math.max(6, n)))}px`;
  }
  if (value.kind === "text") {
    const trimmed = value.value.trim();
    if (trimmed.length === 0 || /[\r\n]/.test(trimmed)) {
      return null;
    }
    const match = SAFE_FONT_SIZE_PATTERN.exec(trimmed);
    if (!match) {
      return null;
    }
    const n = Number(match[1]);
    if (!Number.isFinite(n) || n <= 0) {
      return null;
    }
    const unit = (match[2] ?? "px").toLowerCase();
    switch (unit) {
      case "px":
        return `${formatClampedFontNumber(Math.min(144, Math.max(6, n)))}px`;
      case "pt":
        return `${formatClampedFontNumber(Math.min(108, Math.max(4.5, n)))}pt`;
      case "em":
      case "rem":
        return `${formatClampedFontNumber(Math.min(9, Math.max(0.375, n)))}${unit}`;
      case "%":
        return `${formatClampedFontNumber(Math.min(900, Math.max(37.5, n)))}%`;
      default:
        return null;
    }
  }
  return null;
}

const SAFE_FONT_FAMILY_PATTERN = /^[a-zA-Z0-9, "'_-]{1,128}$/;

function sanitizeFontFamily(value: CborValue): string | null {
  if (value.kind !== "text") {
    return null;
  }
  const trimmed = value.value.trim();
  if (
    trimmed.length === 0 ||
    /[\r\n]/.test(trimmed) ||
    !SAFE_FONT_FAMILY_PATTERN.test(trimmed)
  ) {
    return null;
  }
  return trimmed;
}

function resolveMarksAtRange(
  activeMarks: ReadonlyArray<{
    readonly key: string;
    readonly start: number;
    readonly end: number;
    readonly value: CborValue;
  }>,
  segStart: number,
  segEnd: number,
): ArcaResolvedTextMarks {
  let bold = false;
  let italic = false;
  let underline = false;
  let strikethrough = false;
  let code = false;
  let superscript = false;
  let subscript = false;
  let kbd = false;
  let highlight = false;
  let color: string | null = null;
  let background: string | null = null;
  let fontSize: string | null = null;
  let fontFamily: string | null = null;
  let linkUrl: string | null = null;
  let comment: string | boolean | null = null;

  for (const mark of activeMarks) {
    if (mark.start > segStart || mark.end < segEnd) {
      continue;
    }
    const val = mark.value;
    switch (mark.key) {
      case "core.bold":
      case "bold":
        if (val.kind === "bool" && val.value) bold = true;
        break;
      case "core.italic":
      case "italic":
        if (val.kind === "bool" && val.value) italic = true;
        break;
      case "core.underline":
      case "underline":
        if (val.kind === "bool" && val.value) underline = true;
        break;
      case "core.strikethrough":
      case "strikethrough":
        if (val.kind === "bool" && val.value) strikethrough = true;
        break;
      case "core.code":
      case "code":
        if (val.kind === "bool" && val.value) code = true;
        break;
      case "core.superscript":
      case "superscript":
        if (val.kind === "bool" && val.value) superscript = true;
        break;
      case "core.subscript":
      case "subscript":
        if (val.kind === "bool" && val.value) subscript = true;
        break;
      case "core.kbd":
      case "kbd":
        if (val.kind === "bool" && val.value) kbd = true;
        break;
      case "core.highlight":
      case "highlight":
        if (val.kind === "bool" && val.value) {
          highlight = true;
        } else if (val.kind === "text") {
          highlight = true;
          const safe = sanitizeCssColor(val.value);
          if (safe) background = safe;
        }
        break;
      case "core.color":
      case "color":
        if (val.kind === "text") {
          color = sanitizeCssColor(val.value);
        }
        break;
      case "core.background-color":
      case "background":
      case "background_color":
      case "background-color":
        if (val.kind === "text") {
          background = sanitizeCssColor(val.value);
        }
        break;
      case "core.font-size":
      case "font_size":
      case "font-size":
        fontSize = sanitizeFontSize(val);
        break;
      case "core.font-family":
      case "font_family":
      case "font-family":
        fontFamily = sanitizeFontFamily(val);
        break;
      case "core.link":
      case "link":
        linkUrl = extractLinkUrl(val);
        break;
      case "core.comment":
      case "comment":
        if (val.kind === "text" && val.value.length > 0) {
          comment = val.value;
        } else if (val.kind === "bool" && val.value) {
          comment = true;
        }
        break;
      default:
        break;
    }
  }

  return Object.freeze({
    bold,
    italic,
    underline,
    strikethrough,
    code,
    superscript,
    subscript,
    kbd,
    highlight,
    color,
    background,
    fontSize,
    fontFamily,
    linkUrl,
    comment,
  });
}

/**
 * Splits an `ArcaTextNodeSnapshot` on exact Unicode scalar boundaries using
 * `Array.from(text.visibleText)` so surrogate-pair emoji never drift or tear
 * relative to mark ranges or `U+FFFC` inline void atoms.
 */
export function splitArcaRichTextSegments(
  text: ArcaTextNodeSnapshot,
  footnoteIndex: ArcaFootnoteIndex = EMPTY_FOOTNOTE_INDEX,
): readonly ArcaRichTextSegment[] {
  if (text.visibleText.length === 0) {
    return Object.freeze([]);
  }

  const scalars = Array.from(text.visibleText);
  const totalScalars = scalars.length;

  const activeMarks: Array<{
    readonly key: string;
    readonly start: number;
    readonly end: number;
    readonly value: CborValue;
  }> = [];
  const boundarySet = new Set<number>([0, totalScalars]);

  for (const mark of text.marks) {
    if (mark.value.kind === "bool" && mark.value.value === false) {
      continue;
    }
    if (!Number.isFinite(mark.start) || !Number.isFinite(mark.end)) {
      continue;
    }
    const clampedStart = Math.max(0, Math.min(totalScalars, Math.floor(mark.start)));
    const clampedEnd = Math.max(
      clampedStart,
      Math.min(totalScalars, Math.floor(mark.end)),
    );
    if (clampedEnd <= clampedStart) {
      continue;
    }
    activeMarks.push({
      key: mark.key,
      start: clampedStart,
      end: clampedEnd,
      value: mark.value,
    });
    boundarySet.add(clampedStart);
    boundarySet.add(clampedEnd);
  }

  const inlinesByScalar = new Map<number, InlineView>();
  for (const inline of text.inlines) {
    if (
      !Number.isSafeInteger(inline.index) ||
      inline.index < 0 ||
      inline.index >= totalScalars
    ) {
      continue;
    }
    if (scalars[inline.index] !== "\uFFFC") {
      continue;
    }
    inlinesByScalar.set(inline.index, inline);
    boundarySet.add(inline.index);
    boundarySet.add(inline.index + 1);
  }

  const sortedBoundaries = Array.from(boundarySet).sort((a, b) => a - b);
  const segments: ArcaRichTextSegment[] = [];

  for (let i = 0; i < sortedBoundaries.length - 1; i += 1) {
    const segStart = sortedBoundaries[i]!;
    const segEnd = sortedBoundaries[i + 1]!;
    if (segEnd <= segStart) {
      continue;
    }
    const marks = resolveMarksAtRange(activeMarks, segStart, segEnd);

    if (segEnd - segStart === 1) {
      const inline = inlinesByScalar.get(segStart);
      if (inline) {
        const inlineKind = normalizeInlineKind(inline.kind);
        let displayLabel = inline.kind;
        let ref: string | null = null;
        let label: string | null = null;
        let dateValue: string | null = null;
        let tex: string | null = null;
        let identifier: string | null = null;
        let ordinal: number | null = null;

        if (inlineKind === "core.mention") {
          ref = extractCborMapString(inline.value, "ref");
          label = extractCborMapString(inline.value, "label");
          const raw = label && label.length > 0 ? label : ref ?? "mention";
          displayLabel = raw.startsWith("@") ? raw : `@${raw}`;
        } else if (inlineKind === "core.date") {
          dateValue = extractCborMapString(inline.value, "value");
          displayLabel = dateValue ?? "date";
        } else if (inlineKind === "core.inline-equation") {
          tex = extractCborMapString(inline.value, "tex");
          displayLabel = tex && tex.length > 0 ? tex : "∑";
        } else if (inlineKind === "core.footnote-reference") {
          identifier = extractCborMapString(inline.value, "identifier");
          ordinal =
            identifier !== null
              ? getFootnoteOrdinal(footnoteIndex, identifier)
              : null;
          displayLabel =
            ordinal !== null
              ? `[${ordinal}]`
              : `[${identifier && identifier.length > 0 ? identifier : "fn"}]`;
        }

        segments.push(
          Object.freeze({
            kind: "inline",
            index: segStart,
            inlineKind,
            rawKind: inline.kind,
            displayLabel,
            value: inline.value,
            marks,
            ref,
            label,
            dateValue,
            tex,
            identifier,
            ordinal,
          }),
        );
        continue;
      }
    }

    const slice = scalars.slice(segStart, segEnd).join("");
    segments.push(
      Object.freeze({
        kind: "text",
        text: slice,
        startScalar: segStart,
        endScalar: segEnd,
        marks,
      }),
    );
  }

  return Object.freeze(segments);
}

function hasFootnoteReferenceInline(snapshot: ArcaTextNodeSnapshot | null): boolean {
  if (!snapshot || snapshot.inlines.length === 0) {
    return false;
  }
  for (const inline of snapshot.inlines) {
    if (normalizeInlineKind(inline.kind) === "core.footnote-reference") {
      return true;
    }
  }
  return false;
}

function renderMarkedTextSegment(
  segment: Extract<ArcaRichTextSegment, { readonly kind: "text" }>,
  key: string,
  actions: ArcaBlockActions | undefined,
  unstyled: boolean,
): ReactNode {
  const { marks } = segment;
  let node: ReactNode = segment.text;

  if (marks.code) {
    node = createElement(
      "code",
      {
        "data-arca-mark": "code",
        style: arcaStyled(unstyled, {
          fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          fontSize: "0.9em",
          padding: "0.1em 0.35em",
          borderRadius: "var(--arca-radius-sm, 4px)",
          background: "var(--arca-surface-subtle, rgba(128, 128, 128, 0.14))",
        }),
      },
      node,
    );
  }
  if (marks.kbd) {
    node = createElement(
      "kbd",
      {
        "data-arca-mark": "kbd",
        style: arcaStyled(unstyled, {
          fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
          fontSize: "0.85em",
          padding: "0.1em 0.4em",
          borderRadius: "var(--arca-radius-sm, 4px)",
          border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.35))",
          background: "var(--arca-surface, rgba(128, 128, 128, 0.08))",
        }),
      },
      node,
    );
  }
  if (marks.bold) {
    node = createElement("strong", null, node);
  }
  if (marks.italic) {
    node = createElement("em", null, node);
  }
  if (marks.underline) {
    node = createElement("u", null, node);
  }
  if (marks.strikethrough) {
    node = createElement("s", null, node);
  }
  if (marks.superscript) {
    node = createElement("sup", null, node);
  }
  if (marks.subscript) {
    node = createElement("sub", null, node);
  }
  if (marks.highlight) {
    node = createElement(
      "mark",
      {
        "data-arca-mark": "highlight",
        style: arcaStyled(unstyled, {
          backgroundColor: marks.background ?? "rgba(250, 204, 21, 0.35)",
          color: "inherit",
          borderRadius: "2px",
          padding: "0 2px",
        }),
      },
      node,
    );
  }

  const inlineStyle: CSSProperties = {};
  let hasInlineStyle = false;
  if (!unstyled) {
    if (marks.color) {
      inlineStyle.color = marks.color;
      hasInlineStyle = true;
    }
    if (marks.background && !marks.highlight) {
      inlineStyle.backgroundColor = marks.background;
      hasInlineStyle = true;
    }
    if (marks.fontSize) {
      inlineStyle.fontSize = marks.fontSize;
      hasInlineStyle = true;
    }
    if (marks.fontFamily) {
      inlineStyle.fontFamily = marks.fontFamily;
      hasInlineStyle = true;
    }
  }

  if (marks.comment !== null || hasInlineStyle) {
    const spanProps: Record<string, unknown> = {};
    if (marks.comment !== null) {
      spanProps["data-arca-mark-comment"] =
        typeof marks.comment === "string" ? marks.comment : "true";
      if (!unstyled && !inlineStyle.backgroundColor) {
        inlineStyle.borderBottom = "2px dotted var(--arca-accent, #2563eb)";
        hasInlineStyle = true;
      }
    }
    if (hasInlineStyle) {
      spanProps.style = inlineStyle;
    }
    node = createElement("span", spanProps, node);
  }

  if (marks.linkUrl !== null) {
    const safeHref = marks.linkUrl;
    node = createElement(
      "a",
      {
        href: safeHref,
        target: "_blank",
        rel: "noopener noreferrer",
        "data-arca-mark": "link",
        style: arcaStyled(unstyled, {
          color: "var(--arca-accent, #2563eb)",
          textDecoration: "underline",
        }),
        onClick: actions?.onActivateLink
          ? (event: MouseEvent<HTMLAnchorElement>) => {
              event.preventDefault();
              actions.onActivateLink?.(safeHref);
            }
          : undefined,
      },
      node,
    );
  }

  return createElement(React.Fragment, { key }, node);
}

function renderInlineAtomSegment(
  segment: Extract<ArcaRichTextSegment, { readonly kind: "inline" }>,
  key: string,
  actions: ArcaBlockActions | undefined,
  unstyled: boolean,
  editableMode = false,
): ReactNode {
  const editableProps = editableMode
    ? {
        contentEditable: false as const,
        suppressContentEditableWarning: true,
        "data-arca-inline-atom": "true",
        "data-arca-inline-scalar": String(segment.index),
        onMouseDown: (event: MouseEvent<HTMLElement>) => {
          event.preventDefault();
        },
      }
    : {
        "data-arca-inline-atom": "true",
        "data-arca-inline-scalar": String(segment.index),
      };

  switch (segment.inlineKind) {
    case "core.mention": {
      const refVal = segment.ref ?? segment.displayLabel;
      const tag = editableMode ? "span" : "button";
      return createElement(
        tag,
        {
          key,
          ...(editableMode ? { role: "button", tabIndex: -1 } : { type: "button" }),
          ...editableProps,
          "data-arca-inline": "core.mention",
          "data-arca-mention-ref": refVal,
          style: arcaStyled(unstyled, {
            display: "inline-flex",
            alignItems: "center",
            padding: "1px 6px",
            margin: "0 2px",
            borderRadius: "var(--arca-radius-sm, 5px)",
            border: "1px solid rgba(37, 99, 235, 0.32)",
            background: "rgba(37, 99, 235, 0.12)",
            color: "var(--arca-accent, #2563eb)",
            font: "inherit",
            fontSize: "0.9em",
            fontWeight: 500,
            cursor: "pointer",
            userSelect: "none",
          }),
          onClick: () => {
            actions?.onActivateMention?.(refVal, segment.label);
          },
        },
        segment.displayLabel,
      );
    }

    case "core.date":
      return createElement(
        editableMode ? "span" : "time",
        {
          key,
          ...(editableMode ? {} : { dateTime: segment.dateValue ?? undefined }),
          ...editableProps,
          "data-arca-inline": "core.date",
          style: arcaStyled(unstyled, {
            display: "inline-flex",
            alignItems: "center",
            padding: "1px 6px",
            margin: "0 2px",
            borderRadius: "var(--arca-radius-sm, 5px)",
            border: "1px solid rgba(13, 148, 136, 0.32)",
            background: "rgba(13, 148, 136, 0.12)",
            color: "#0f766e",
            fontSize: "0.9em",
            userSelect: "none",
          }),
        },
        segment.displayLabel,
      );

    case "core.inline-equation":
      return createElement(
        editableMode ? "span" : "code",
        {
          key,
          ...editableProps,
          "data-arca-inline": "core.inline-equation",
          style: arcaStyled(unstyled, {
            display: "inline-flex",
            alignItems: "center",
            padding: "1px 6px",
            margin: "0 2px",
            borderRadius: "var(--arca-radius-sm, 5px)",
            border: "1px solid rgba(124, 58, 237, 0.32)",
            background: "rgba(124, 58, 237, 0.10)",
            color: "#6d28d9",
            fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
            fontSize: "0.9em",
            userSelect: "none",
          }),
        },
        segment.displayLabel,
      );

    case "core.footnote-reference": {
      const identifier = segment.identifier ?? segment.displayLabel;
      const tag = editableMode ? "span" : "button";
      return createElement(
        tag,
        {
          key,
          ...(editableMode ? { role: "button", tabIndex: -1 } : { type: "button" }),
          ...editableProps,
          "data-arca-inline": "core.footnote-reference",
          "data-arca-footnote-id": identifier,
          style: arcaStyled(unstyled, {
            display: "inline-flex",
            alignItems: "center",
            padding: "0 4px",
            margin: "0 1px",
            borderRadius: "4px",
            border: "1px solid rgba(217, 119, 6, 0.36)",
            background: "rgba(217, 119, 6, 0.12)",
            color: "#b45309",
            fontSize: "0.78em",
            fontWeight: 600,
            verticalAlign: "super",
            cursor: "pointer",
            userSelect: "none",
          }),
          onClick: () => {
            actions?.onActivateFootnote?.(identifier);
          },
        },
        segment.displayLabel,
      );
    }

    default:
      return createElement(
        "span",
        {
          key,
          ...editableProps,
          "data-arca-inline": segment.rawKind,
          style: arcaStyled(unstyled, {
            fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
            fontSize: "0.85em",
            padding: "1px 5px",
            borderRadius: "4px",
            background: "var(--arca-surface-subtle, rgba(128, 128, 128, 0.12))",
            userSelect: "none",
          }),
        },
        segment.displayLabel,
      );
  }
}

export interface ArcaRichTextViewProps {
  readonly textId: string;
  readonly dataSource: ArcaBlockDataSource;
  readonly actions?: ArcaBlockActions;
  readonly unstyled?: boolean;
  readonly className?: string;
  readonly style?: CSSProperties;
}

/**
 * Granular rich-text renderer subscribing ONLY to `dataSource.subscribeText(textId)`
 * (and `subscribeFootnotes` ONLY when this text contains a footnote reference atom).
 */
export function ArcaRichTextView({
  textId,
  dataSource,
  actions,
  unstyled = false,
  className,
  style,
}: ArcaRichTextViewProps): React.ReactElement {
  const normalizedTextId = normalizeArcaHexId(textId);

  const subscribeText = useCallback(
    (listener: () => void) => dataSource.subscribeText(normalizedTextId, listener),
    [dataSource, normalizedTextId],
  );
  const getTextSnapshot = useCallback(
    () => dataSource.getText(normalizedTextId),
    [dataSource, normalizedTextId],
  );
  const textSnapshot = useSyncExternalStore(
    subscribeText,
    getTextSnapshot,
    getTextSnapshot,
  );

  const needsFootnotes = hasFootnoteReferenceInline(textSnapshot);
  const subscribeFootnotes = useCallback(
    (listener: () => void) =>
      needsFootnotes ? dataSource.subscribeFootnotes(listener) : NOOP_SUBSCRIBE(),
    [dataSource, needsFootnotes],
  );
  const getFootnotes = useCallback(
    () =>
      needsFootnotes ? dataSource.getFootnoteIndex() : GET_EMPTY_FOOTNOTES(),
    [dataSource, needsFootnotes],
  );
  const footnoteIndex = useSyncExternalStore(
    subscribeFootnotes,
    getFootnotes,
    getFootnotes,
  );

  const segments = textSnapshot
    ? splitArcaRichTextSegments(textSnapshot, footnoteIndex)
    : [];

  const resolvedStyle = unstyled
    ? undefined
    : style
      ? { whiteSpace: "pre-wrap" as const, ...style }
      : { whiteSpace: "pre-wrap" as const };

  return createElement(
    "span",
    {
      "data-arca-rich-text": "true",
      "data-arca-text-id": normalizedTextId,
      className,
      style: resolvedStyle,
    },
    ...segments.map((segment, index) =>
      segment.kind === "text"
        ? renderMarkedTextSegment(
            segment,
            `t-${segment.startScalar}-${index}`,
            actions,
            unstyled,
          )
        : renderInlineAtomSegment(
            segment,
            `i-${segment.index}-${index}`,
            actions,
            unstyled,
          ),
    ),
  );
}

/**
 * Remaps a UTF-16 selection range `[selStart, selEnd]` from `prevText` to `nextText`
 * across a single contiguous remote replacement diff so the user's caret stays anchored
 * to surrounding text instead of jumping to the end of the textarea.
 */
export function remapUtf16SelectionForTextChange(
  prevText: string,
  nextText: string,
  selStart: number,
  selEnd: number,
): { readonly start: number; readonly end: number } {
  const clamp = (value: number, max: number): number =>
    Math.max(0, Math.min(max, Number.isFinite(value) ? Math.trunc(value) : 0));

  const start0 = clamp(selStart, prevText.length);
  const end0 = clamp(selEnd, prevText.length);
  const orderedStart = Math.min(start0, end0);
  const orderedEnd = Math.max(start0, end0);

  const diff = computeBlockUtf16ReplacementDiff(prevText, nextText);
  if (diff === null) {
    return {
      start: clamp(orderedStart, nextText.length),
      end: clamp(orderedEnd, nextText.length),
    };
  }

  const diffStart = diff.startUtf16;
  const diffOldEnd = diffStart + diff.deleteLenUtf16;
  const insertedLen = diff.insertedText.length;
  const delta = insertedLen - diff.deleteLenUtf16;

  const mapOffset = (pos: number): number => {
    if (pos < diffStart) {
      return pos;
    }
    if (pos >= diffOldEnd) {
      return pos + delta;
    }
    return diffStart + insertedLen;
  };

  const nextStart = clamp(mapOffset(orderedStart), nextText.length);
  const nextEnd = clamp(mapOffset(orderedEnd), nextText.length);
  return {
    start: Math.min(nextStart, nextEnd),
    end: Math.max(nextStart, nextEnd),
  };
}

export interface ArcaBlockTextEditorProps {
  readonly textId: string | null;
  readonly blockId?: string | null;
  readonly dataSource: ArcaBlockDataSource;
  readonly isEditable: boolean;
  readonly textPolicy?: "rich" | "plain";
  readonly isCaption?: boolean;
  readonly controller?: ArcaEditorController | null;
  readonly localState?: ArcaBlockLocalState | null;
  readonly actions?: ArcaBlockActions;
  readonly unstyled?: boolean;
  readonly placeholder?: string;
  readonly ariaLabel?: string;
  readonly className?: string;
  readonly style?: CSSProperties;
  readonly monospace?: boolean;
  readonly onFocusText?: (textId: string | null) => void;
  readonly onBlurText?: (textId: string) => void;
  readonly focusedTextId?: string | null;
}

const EMPTY_RESOLVED_MARKS: ArcaResolvedTextMarks = Object.freeze({
  bold: false,
  italic: false,
  underline: false,
  strikethrough: false,
  code: false,
  superscript: false,
  subscript: false,
  kbd: false,
  highlight: false,
  color: null,
  background: null,
  fontSize: null,
  fontFamily: null,
  linkUrl: null,
  comment: null,
});

function resolveActiveMarksForSelection(
  snapshot: ArcaTextNodeSnapshot | null,
  startScalar: number,
  endScalar: number,
  pendingMarks: ReadonlyMap<string, CborValue | null>,
): ArcaResolvedTextMarks {
  const marks = snapshot?.marks ?? [];
  const totalScalars = snapshot ? Array.from(snapshot.visibleText).length : 0;

  let base: ArcaResolvedTextMarks = EMPTY_RESOLVED_MARKS;
  if (endScalar > startScalar && totalScalars > 0) {
    const clampedStart = Math.max(0, Math.min(totalScalars, startScalar));
    const clampedEnd = Math.max(clampedStart, Math.min(totalScalars, endScalar));
    const covering = marks.filter(
      (m) =>
        !(m.value.kind === "bool" && !m.value.value) &&
        m.start < clampedEnd &&
        m.end > clampedStart,
    );
    const firstRange = resolveMarksAtRange(covering, clampedStart, clampedStart + 1);
    base = Object.freeze({
      bold: isArcaMarkActiveAcrossRange(marks, clampedStart, clampedEnd, "core.bold"),
      italic: isArcaMarkActiveAcrossRange(marks, clampedStart, clampedEnd, "core.italic"),
      underline: isArcaMarkActiveAcrossRange(marks, clampedStart, clampedEnd, "core.underline"),
      strikethrough: isArcaMarkActiveAcrossRange(
        marks,
        clampedStart,
        clampedEnd,
        "core.strikethrough",
      ),
      code: isArcaMarkActiveAcrossRange(marks, clampedStart, clampedEnd, "core.code"),
      superscript: isArcaMarkActiveAcrossRange(
        marks,
        clampedStart,
        clampedEnd,
        "core.superscript",
      ),
      subscript: isArcaMarkActiveAcrossRange(
        marks,
        clampedStart,
        clampedEnd,
        "core.subscript",
      ),
      kbd: isArcaMarkActiveAcrossRange(marks, clampedStart, clampedEnd, "core.kbd"),
      highlight: isArcaMarkActiveAcrossRange(
        marks,
        clampedStart,
        clampedEnd,
        "core.highlight",
      ),
      color: firstRange.color,
      background: firstRange.background,
      fontSize: firstRange.fontSize,
      fontFamily: firstRange.fontFamily,
      linkUrl: firstRange.linkUrl,
      comment: firstRange.comment,
    });
  } else if (totalScalars > 0) {
    const probe = startScalar > 0 ? Math.min(totalScalars - 1, startScalar - 1) : -1;
    if (probe >= 0) {
      const activeAtCaret = marks.filter((m) => {
        if (m.value.kind === "bool" && !m.value.value) return false;
        const k = normalizeArcaMarkKey(m.key);
        if (
          k === "core.link" ||
          k === "core.code" ||
          k === "core.kbd" ||
          k === "core.subscript" ||
          k === "core.superscript"
        ) {
          // Fixed marks stay active only strictly inside the mark range
          return m.start <= probe && m.end > startScalar;
        }
        return m.start <= probe && m.end >= startScalar;
      });
      base = resolveMarksAtRange(activeAtCaret, probe, probe + 1);
    }
  }

  if (pendingMarks.size === 0) {
    return base;
  }

  let {
    bold,
    italic,
    underline,
    strikethrough,
    code,
    superscript,
    subscript,
    kbd,
    highlight,
    color,
    background,
    fontSize,
    fontFamily,
    linkUrl,
    comment,
  } = base;

  for (const [rawKey, val] of pendingMarks) {
    const key = normalizeArcaMarkKey(rawKey);
    const isOn = val !== null && !(val.kind === "bool" && !val.value);
    switch (key) {
      case "core.bold":
        bold = isOn;
        break;
      case "core.italic":
        italic = isOn;
        break;
      case "core.underline":
        underline = isOn;
        break;
      case "core.strikethrough":
        strikethrough = isOn;
        break;
      case "core.code":
        code = isOn;
        break;
      case "core.superscript":
        superscript = isOn;
        break;
      case "core.subscript":
        subscript = isOn;
        break;
      case "core.kbd":
        kbd = isOn;
        break;
      case "core.highlight":
        highlight = isOn;
        break;
      case "core.color":
        color = val && val.kind === "text" ? sanitizeCssColor(val.value) : null;
        break;
      case "core.background-color":
        background = val && val.kind === "text" ? sanitizeCssColor(val.value) : null;
        break;
      case "core.font-size":
        fontSize = val ? sanitizeFontSize(val) : null;
        break;
      case "core.font-family":
        fontFamily = val ? sanitizeFontFamily(val) : null;
        break;
      case "core.link":
        linkUrl = val ? extractLinkUrl(val) : null;
        break;
      default:
        break;
    }
  }

  return Object.freeze({
    bold,
    italic,
    underline,
    strikethrough,
    code,
    superscript,
    subscript,
    kbd,
    highlight,
    color,
    background,
    fontSize,
    fontFamily,
    linkUrl,
    comment,
  });
}

function getMarkBoolean(marks: ArcaResolvedTextMarks, canonicalKey: string): boolean {
  switch (canonicalKey) {
    case "core.bold":
      return marks.bold;
    case "core.italic":
      return marks.italic;
    case "core.underline":
      return marks.underline;
    case "core.strikethrough":
      return marks.strikethrough;
    case "core.code":
      return marks.code;
    case "core.superscript":
      return marks.superscript;
    case "core.subscript":
      return marks.subscript;
    case "core.kbd":
      return marks.kbd;
    case "core.highlight":
      return marks.highlight;
    case "core.link":
      return marks.linkUrl !== null;
    default:
      return false;
  }
}

function stepBackwardOneScalarUtf16(text: string, offset: number): number {
  if (offset <= 0) return 0;
  if (
    offset >= 2 &&
    text.charCodeAt(offset - 1) >= 0xdc00 &&
    text.charCodeAt(offset - 1) <= 0xdfff &&
    text.charCodeAt(offset - 2) >= 0xd800 &&
    text.charCodeAt(offset - 2) <= 0xdbff
  ) {
    return offset - 2;
  }
  return offset - 1;
}

function stepForwardOneScalarUtf16(text: string, offset: number): number {
  if (offset >= text.length) return text.length;
  if (
    offset + 1 < text.length &&
    text.charCodeAt(offset) >= 0xd800 &&
    text.charCodeAt(offset) <= 0xdbff &&
    text.charCodeAt(offset + 1) >= 0xdc00 &&
    text.charCodeAt(offset + 1) <= 0xdfff
  ) {
    return offset + 2;
  }
  return offset + 1;
}

function findPrevWordBoundaryUtf16(text: string, offset: number): number {
  let idx = Math.max(0, Math.min(text.length, offset));
  while (idx > 0 && /\s/.test(text[idx - 1]!)) {
    idx -= 1;
  }
  while (idx > 0 && !/\s/.test(text[idx - 1]!)) {
    idx -= 1;
  }
  return idx;
}

function findNextWordBoundaryUtf16(text: string, offset: number): number {
  let idx = Math.max(0, Math.min(text.length, offset));
  while (idx < text.length && /\s/.test(text[idx]!)) {
    idx += 1;
  }
  while (idx < text.length && !/\s/.test(text[idx]!)) {
    idx += 1;
  }
  return idx;
}

/**
 * Headless `contenteditable` collaborative rich-text editor subscribing ONLY to
 * `dataSource.subscribeText(textId)` (and footnotes only when footnote inline atoms exist).
 * Renders all 14 canonical marks + 4 inline void atoms with ZERO `<textarea>` elements.
 */
export function ArcaBlockTextEditor({
  textId,
  blockId = null,
  dataSource,
  isEditable,
  textPolicy = "rich",
  isCaption = false,
  controller = null,
  localState = null,
  actions,
  unstyled = false,
  placeholder,
  ariaLabel,
  className,
  style,
  monospace = false,
  onFocusText,
  onBlurText,
  focusedTextId,
}: ArcaBlockTextEditorProps): React.ReactElement | null {
  const canEdit = isEditable && dataSource.canEditInline;
  const normalizedTextId = textId !== null ? normalizeArcaHexId(textId) : null;
  const normalizedBlockId = blockId !== null ? normalizeArcaHexId(blockId) : null;

  const subscribeText = useCallback(
    (listener: () => void) =>
      normalizedTextId !== null
        ? dataSource.subscribeText(normalizedTextId, listener)
        : NOOP_SUBSCRIBE(),
    [dataSource, normalizedTextId],
  );
  const getTextSnapshot = useCallback(
    () =>
      normalizedTextId !== null ? dataSource.getText(normalizedTextId) : null,
    [dataSource, normalizedTextId],
  );
  const textSnapshot = useSyncExternalStore(
    subscribeText,
    getTextSnapshot,
    getTextSnapshot,
  );

  const needsFootnotes = hasFootnoteReferenceInline(textSnapshot);
  const subscribeFootnotes = useCallback(
    (listener: () => void) =>
      needsFootnotes ? dataSource.subscribeFootnotes(listener) : NOOP_SUBSCRIBE(),
    [dataSource, needsFootnotes],
  );
  const getFootnotes = useCallback(
    () =>
      needsFootnotes ? dataSource.getFootnoteIndex() : GET_EMPTY_FOOTNOTES(),
    [dataSource, needsFootnotes],
  );
  const footnoteIndex = useSyncExternalStore(
    subscribeFootnotes,
    getFootnotes,
    getFootnotes,
  );

  const committedText = textSnapshot?.visibleText ?? "";
  const editorRef = useRef<HTMLSpanElement | null>(null);
  const contentRef = useRef<HTMLSpanElement | null>(null);
  const actionsRef = useRef<ArcaBlockActions | undefined>(actions);
  actionsRef.current = actions;
  const controllerRef = useRef<ArcaEditorController | null>(controller);
  controllerRef.current = controller;
  const localStateRef = useRef<ArcaBlockLocalState | null>(localState);
  localStateRef.current = localState;

  const isFocusedRef = useRef<boolean>(false);
  const isComposingRef = useRef<boolean>(false);
  const frozenSnapshotRef = useRef<ArcaTextNodeSnapshot | null>(null);
  const compositionBaselineRef = useRef<{
    baseText: string;
    start: number;
    end: number;
  } | null>(null);
  const lastCommittedTextRef = useRef<string>(committedText);
  const savedSelectionRef = useRef<{ start: number; end: number } | null>(null);
  const isLocalEditPendingRef = useRef<boolean>(false);
  const pendingLocalOpsCountRef = useRef<number>(0);
  const optimisticTextRef = useRef<string | null>(null);
  const pendingMarksRef = useRef<Map<string, CborValue | null>>(new Map());
  const activeSlashTriggerRef = useRef<boolean>(false);
  const dismissedSlashStartRef = useRef<number | null>(null);
  const activeMentionTriggerRef = useRef<boolean>(false);
  const dismissedMentionStartRef = useRef<number | null>(null);
  const [isComposingState, setIsComposingState] = useState(false);
  const [domResetKey, setDomResetKey] = useState(0);

  const reportAsyncError = useCallback((error: unknown) => {
    actionsRef.current?.onError?.(error);
  }, []);

  const emitSlashTrigger = useCallback((next: ArcaSlashTriggerEvent | null) => {
    if (next === null && !activeSlashTriggerRef.current) {
      return;
    }
    activeSlashTriggerRef.current = next !== null;
    controllerRef.current?.setSlashTrigger(next);
    actionsRef.current?.onSlashTrigger?.(next);
  }, []);

  const emitMentionTrigger = useCallback((next: ArcaMentionTriggerEvent | null) => {
    if (next === null && !activeMentionTriggerRef.current) {
      return;
    }
    activeMentionTriggerRef.current = next !== null;
    controllerRef.current?.setMentionTrigger(next);
    actionsRef.current?.onMentionTrigger?.(next);
  }, []);

  const dismissLocalTriggers = useCallback(() => {
    dismissedSlashStartRef.current = null;
    dismissedMentionStartRef.current = null;
    emitSlashTrigger(null);
    emitMentionTrigger(null);
  }, [emitMentionTrigger, emitSlashTrigger]);

  const readCurrentUtf16Selection = useCallback((): {
    readonly start: number;
    readonly end: number;
    readonly boundingRect: ArcaEditorSelectionState["boundingRect"];
  } => {
    if (
      pendingLocalOpsCountRef.current > 0 &&
      savedSelectionRef.current !== null
    ) {
      return {
        start: savedSelectionRef.current.start,
        end: savedSelectionRef.current.end,
        boundingRect: null,
      };
    }
    const el = editorRef.current;
    const liveLen =
      normalizedTextId !== null
        ? (dataSource.getText(normalizedTextId)?.visibleText.length ?? 0)
        : 0;
    if (el) {
      const domSel = readDomSelectionUtf16(el);
      if (domSel !== null) {
        const start = Math.max(0, Math.min(liveLen, domSel.startUtf16));
        const end = Math.max(start, Math.min(liveLen, domSel.endUtf16));
        savedSelectionRef.current = { start, end };
        return { start, end, boundingRect: domSel.boundingRect };
      }
    }
    const saved = savedSelectionRef.current;
    const start = Math.max(0, Math.min(liveLen, saved?.start ?? liveLen));
    const end = Math.max(start, Math.min(liveLen, saved?.end ?? start));
    return { start, end, boundingRect: null };
  }, [dataSource, normalizedTextId]);

  const emitSelectionSnapshot = useCallback(
    (
      overrideStart?: number,
      overrideEnd?: number,
      overrideRect?: ArcaEditorSelectionState["boundingRect"],
    ) => {
      if (normalizedTextId === null || !isFocusedRef.current) {
        return;
      }
      const snap = dataSource.getText(normalizedTextId);
      const liveText = snap?.visibleText ?? "";
      const current =
        overrideStart !== undefined && overrideEnd !== undefined
          ? {
              start: Math.max(0, Math.min(liveText.length, overrideStart)),
              end: Math.max(0, Math.min(liveText.length, overrideEnd)),
              boundingRect: overrideRect ?? null,
            }
          : readCurrentUtf16Selection();
      const startUtf16 = Math.min(current.start, current.end);
      const endUtf16 = Math.max(current.start, current.end);
      const startScalar = utf16OffsetToScalarIndex(liveText, startUtf16);
      const endScalar = utf16OffsetToScalarIndex(liveText, endUtf16);
      const activeMarks = resolveActiveMarksForSelection(
        snap,
        startScalar,
        endScalar,
        pendingMarksRef.current,
      );
      const state: ArcaEditorSelectionState = Object.freeze({
        blockId: normalizedBlockId,
        textId: normalizedTextId,
        startUtf16,
        endUtf16,
        startScalar,
        endScalar,
        isCollapsed: startUtf16 === endUtf16,
        activeMarks,
        activeLinkHref: activeMarks.linkUrl,
        boundingRect: current.boundingRect,
      });
      controllerRef.current?.setSelection(state);
      actionsRef.current?.onSelectionChange?.(state);
    },
    [dataSource, normalizedBlockId, normalizedTextId, readCurrentUtf16Selection],
  );

  const evaluateTriggers = useCallback(
    (
      nextText: string,
      caretUtf16: number,
      boundingRect: ArcaEditorSelectionState["boundingRect"],
    ) => {
      if (normalizedTextId === null || textPolicy !== "rich") {
        return;
      }

      // 1. Slash `/` trigger (non-caption rich blocks)
      const slashMatch =
        normalizedBlockId !== null && !isCaption
          ? detectInlineTrigger(nextText, caretUtf16, "/")
          : null;
      if (
        slashMatch !== null &&
        dismissedSlashStartRef.current !== slashMatch.triggerStartUtf16
      ) {
        dismissedSlashStartRef.current = null;
        const bid = normalizedBlockId!;
        const tid = normalizedTextId;
        const evt: ArcaSlashTriggerEvent = Object.freeze({
          blockId: bid,
          textId: tid,
          query: slashMatch.query,
          triggerStartUtf16: slashMatch.triggerStartUtf16,
          triggerEndUtf16: slashMatch.triggerEndUtf16,
          boundingRect,
          dismiss: () => {
            dismissedSlashStartRef.current = slashMatch.triggerStartUtf16;
            emitSlashTrigger(null);
          },
          replaceTriggerWithBlock: async (spec: ArcaBlockCreateSpec) => {
            dismissedSlashStartRef.current = null;
            emitSlashTrigger(null);
            const live = dataSource.getText(tid)?.visibleText ?? "";
            const tStart = Math.max(0, Math.min(live.length, slashMatch.triggerStartUtf16));
            const tEnd = Math.max(tStart, Math.min(live.length, slashMatch.triggerEndUtf16));
            if (tStart === 0 && tEnd === live.length) {
              if (tEnd > 0) {
                await dataSource.replaceTextUtf16Range(tid, 0, tEnd, "");
              }
              const conv = await dataSource.convertBlock(bid, spec);
              if (spec.kind === "details") {
                localStateRef.current?.setDetailsOpen(conv.blockId, true);
              }
              if (conv.textId) {
                controllerRef.current?.requestFocus(conv.textId, 0);
              }
              return conv;
            }
            if (tEnd > tStart) {
              await dataSource.replaceTextUtf16Range(tid, tStart, tEnd - tStart, "");
            }
            const created = await dataSource.createBlock(spec, { afterBlockId: bid });
            if (spec.kind === "details") {
              localStateRef.current?.setDetailsOpen(created.blockId, true);
            }
            if (created.textId) {
              controllerRef.current?.requestFocus(created.textId, 0);
            }
            return created;
          },
        });
        emitSlashTrigger(evt);
      } else {
        if (slashMatch === null) {
          dismissedSlashStartRef.current = null;
        }
        emitSlashTrigger(null);
      }

      // 2. Mention `@` trigger
      const mentionMatch = detectInlineTrigger(nextText, caretUtf16, "@");
      if (
        mentionMatch !== null &&
        dismissedMentionStartRef.current !== mentionMatch.triggerStartUtf16
      ) {
        dismissedMentionStartRef.current = null;
        const tid = normalizedTextId;
        const evt: ArcaMentionTriggerEvent = Object.freeze({
          blockId: normalizedBlockId,
          textId: tid,
          query: mentionMatch.query,
          triggerStartUtf16: mentionMatch.triggerStartUtf16,
          triggerEndUtf16: mentionMatch.triggerEndUtf16,
          boundingRect,
          dismiss: () => {
            dismissedMentionStartRef.current = mentionMatch.triggerStartUtf16;
            emitMentionTrigger(null);
          },
          insertMention: async (ref: string, label?: string) => {
            dismissedMentionStartRef.current = null;
            emitMentionTrigger(null);
            const live = dataSource.getText(tid)?.visibleText ?? "";
            const tStart = Math.max(0, Math.min(live.length, mentionMatch.triggerStartUtf16));
            const tEnd = Math.max(tStart, Math.min(live.length, mentionMatch.triggerEndUtf16));
            const startScalar = utf16OffsetToScalarIndex(live, tStart);
            const endScalar = utf16OffsetToScalarIndex(live, tEnd);
            const nextCaret = tStart + 1;
            savedSelectionRef.current = { start: nextCaret, end: nextCaret };
            isLocalEditPendingRef.current = true;
            await dataSource.insertTextInline(
              tid,
              startScalar,
              "core.mention",
              mentionValue(ref, label),
              endScalar,
            );
            const el = editorRef.current;
            if (el) {
              el.focus();
              applyUtf16SelectionToDom(el, nextCaret, nextCaret);
            }
            emitSelectionSnapshot(nextCaret, nextCaret);
          },
        });
        emitMentionTrigger(evt);
      } else {
        if (mentionMatch === null) {
          dismissedMentionStartRef.current = null;
        }
        emitMentionTrigger(null);
      }
    },
    [
      dataSource,
      emitMentionTrigger,
      emitSelectionSnapshot,
      emitSlashTrigger,
      isCaption,
      normalizedBlockId,
      normalizedTextId,
      textPolicy,
    ],
  );

  const commitTextReplacement = useCallback(
    (
      startUtf16: number,
      deleteLenUtf16: number,
      insertedText: string,
      extraMarks?: readonly ArcaPendingMarkOp[],
    ) => {
      if (normalizedTextId === null) {
        return;
      }
      const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const baseText =
        pendingLocalOpsCountRef.current > 0 && optimisticTextRef.current !== null
          ? optimisticTextRef.current
          : liveText;
      const clampedStart = Math.max(0, Math.min(baseText.length, startUtf16));
      const clampedDel = Math.max(
        0,
        Math.min(baseText.length - clampedStart, deleteLenUtf16),
      );
      const nextText =
        baseText.slice(0, clampedStart) +
        insertedText +
        baseText.slice(clampedStart + clampedDel);
      const nextCaret = clampedStart + insertedText.length;

      const markOps: ArcaPendingMarkOp[] = [];
      if (insertedText.length > 0 && textPolicy === "rich") {
        if (pendingMarksRef.current.size > 0) {
          for (const [key, val] of Array.from(pendingMarksRef.current.entries())) {
            const boundaryMode = defaultArcaMarkBoundaryMode(key);
            markOps.push({
              key,
              value: val,
              boundaryMode,
            });
            // Positive Expanding marks propagate automatically via CRDT boundary semantics;
            // keep Fixed marks (e.g. core.code) and explicit null clear overrides active
            // across consecutive keystrokes until caret moves, blurs, or mark is toggled off.
            if (val !== null && boundaryMode === "Expanding") {
              pendingMarksRef.current.delete(key);
            }
          }
        }
        if (extraMarks && extraMarks.length > 0) {
          markOps.push(...extraMarks);
        }
      }

      savedSelectionRef.current = { start: nextCaret, end: nextCaret };
      optimisticTextRef.current = nextText;
      isLocalEditPendingRef.current = true;
      pendingLocalOpsCountRef.current += 1;

      const promise =
        markOps.length > 0
          ? dataSource.replaceTextUtf16RangeWithMarks(
              normalizedTextId,
              clampedStart,
              clampedDel,
              insertedText,
              markOps,
            )
          : dataSource.replaceTextUtf16Range(
              normalizedTextId,
              clampedStart,
              clampedDel,
              insertedText,
            );

      void promise
        .catch(reportAsyncError)
        .finally(() => {
          pendingLocalOpsCountRef.current = Math.max(
            0,
            pendingLocalOpsCountRef.current - 1,
          );
          if (pendingLocalOpsCountRef.current === 0) {
            optimisticTextRef.current = null;
            const currentCommitted =
              dataSource.getText(normalizedTextId)?.visibleText ?? "";
            if (lastCommittedTextRef.current === currentCommitted) {
              isLocalEditPendingRef.current = false;
            }
          }
        });

      const rect = editorRef.current
        ? readDomSelectionUtf16(editorRef.current)?.boundingRect ?? null
        : null;
      evaluateTriggers(nextText, nextCaret, rect);
      emitSelectionSnapshot(nextCaret, nextCaret, rect);
    },
    [
      dataSource,
      emitSelectionSnapshot,
      evaluateTriggers,
      normalizedTextId,
      reportAsyncError,
      textPolicy,
    ],
  );

  const toggleMarkImpl = useCallback(
    async (
      key: string,
      value?: CborValue | boolean | string | null,
      boundaryMode?: MarkBoundaryMode,
    ): Promise<boolean> => {
      if (normalizedTextId === null || textPolicy !== "rich") {
        return false;
      }
      const canonicalKey = normalizeArcaMarkKey(key);
      const snap = dataSource.getText(normalizedTextId);
      const liveText = snap?.visibleText ?? "";
      const sel = readCurrentUtf16Selection();
      const startScalar = utf16OffsetToScalarIndex(liveText, sel.start);
      const endScalar = utf16OffsetToScalarIndex(liveText, sel.end);

      if (endScalar > startScalar) {
        const result = await dataSource.toggleTextMark(
          normalizedTextId,
          startScalar,
          endScalar,
          canonicalKey,
          value ?? undefined,
          boundaryMode,
        );
        const el = editorRef.current;
        if (el) {
          applyUtf16SelectionToDom(el, sel.start, sel.end);
        }
        emitSelectionSnapshot(sel.start, sel.end, sel.boundingRect);
        return result;
      }

      // Collapsed caret -> toggle pendingMarks
      const currentMarks = resolveActiveMarksForSelection(
        snap,
        startScalar,
        startScalar,
        pendingMarksRef.current,
      );
      const currentlyActive = getMarkBoolean(currentMarks, canonicalKey);
      if (currentlyActive) {
        pendingMarksRef.current.set(canonicalKey, null);
      } else {
        pendingMarksRef.current.set(
          canonicalKey,
          normalizeArcaMarkCborValue(canonicalKey, value ?? true),
        );
      }
      emitSelectionSnapshot(sel.start, sel.start, sel.boundingRect);
      return !currentlyActive;
    },
    [
      dataSource,
      emitSelectionSnapshot,
      normalizedTextId,
      readCurrentUtf16Selection,
      textPolicy,
    ],
  );

  const setMarkImpl = useCallback(
    async (
      key: string,
      value: CborValue | boolean | string,
      boundaryMode?: MarkBoundaryMode,
    ): Promise<void> => {
      if (normalizedTextId === null || textPolicy !== "rich") {
        return;
      }
      const canonicalKey = normalizeArcaMarkKey(key);
      const snap = dataSource.getText(normalizedTextId);
      const liveText = snap?.visibleText ?? "";
      const sel = readCurrentUtf16Selection();
      const startScalar = utf16OffsetToScalarIndex(liveText, sel.start);
      const endScalar = utf16OffsetToScalarIndex(liveText, sel.end);
      if (endScalar > startScalar) {
        await dataSource.setTextMark(
          normalizedTextId,
          startScalar,
          endScalar,
          canonicalKey,
          value,
          boundaryMode,
        );
        if (editorRef.current) {
          applyUtf16SelectionToDom(editorRef.current, sel.start, sel.end);
        }
      } else {
        pendingMarksRef.current.set(
          canonicalKey,
          normalizeArcaMarkCborValue(canonicalKey, value),
        );
      }
      emitSelectionSnapshot(sel.start, sel.end, sel.boundingRect);
    },
    [
      dataSource,
      emitSelectionSnapshot,
      normalizedTextId,
      readCurrentUtf16Selection,
      textPolicy,
    ],
  );

  const clearMarkImpl = useCallback(
    async (key: string, boundaryMode?: MarkBoundaryMode): Promise<void> => {
      if (normalizedTextId === null || textPolicy !== "rich") {
        return;
      }
      const canonicalKey = normalizeArcaMarkKey(key);
      const snap = dataSource.getText(normalizedTextId);
      const liveText = snap?.visibleText ?? "";
      const sel = readCurrentUtf16Selection();
      const startScalar = utf16OffsetToScalarIndex(liveText, sel.start);
      const endScalar = utf16OffsetToScalarIndex(liveText, sel.end);
      if (endScalar > startScalar) {
        await dataSource.clearTextMark(
          normalizedTextId,
          startScalar,
          endScalar,
          canonicalKey,
          boundaryMode,
        );
        if (editorRef.current) {
          applyUtf16SelectionToDom(editorRef.current, sel.start, sel.end);
        }
      } else {
        pendingMarksRef.current.set(canonicalKey, null);
      }
      emitSelectionSnapshot(sel.start, sel.end, sel.boundingRect);
    },
    [
      dataSource,
      emitSelectionSnapshot,
      normalizedTextId,
      readCurrentUtf16Selection,
      textPolicy,
    ],
  );

  const focusAtOffset = useCallback(
    (offset: number | "start" | "end") => {
      const el = editorRef.current;
      if (!el || normalizedTextId === null) {
        return;
      }
      const len = dataSource.getText(normalizedTextId)?.visibleText.length ?? 0;
      const target =
        offset === "start"
          ? 0
          : offset === "end"
            ? len
            : Math.max(0, Math.min(len, Math.trunc(offset)));
      el.focus();
      savedSelectionRef.current = { start: target, end: target };
      applyUtf16SelectionToDom(el, target, target);
      emitSelectionSnapshot(target, target);
    },
    [dataSource, emitSelectionSnapshot, normalizedTextId],
  );

  // Register imperative handle with ArcaEditorController (0 re-renders!)
  useEffect(() => {
    if (!canEdit || !controller || normalizedTextId === null) {
      return undefined;
    }
    return controller.registerEditor({
      textId: normalizedTextId,
      blockId: normalizedBlockId,
      getElement: () => editorRef.current,
      focusAt: focusAtOffset,
      toggleMark: toggleMarkImpl,
      setMark: setMarkImpl,
      clearMark: clearMarkImpl,
      dismissTriggers: dismissLocalTriggers,
    });
  }, [
    canEdit,
    clearMarkImpl,
    controller,
    dismissLocalTriggers,
    focusAtOffset,
    normalizedBlockId,
    normalizedTextId,
    setMarkImpl,
    toggleMarkImpl,
  ]);

  // Consume pending focus requests immediately on mount
  useLayoutEffect(() => {
    if (!canEdit || !controller || normalizedTextId === null) {
      return;
    }
    const pending = controller.consumePendingFocus(normalizedTextId);
    if (pending !== null) {
      focusAtOffset(pending.offset);
    }
  }, [canEdit, controller, focusAtOffset, normalizedTextId]);

  const handleEnterSplit = useCallback(
    async (exitCodeBlock: boolean) => {
      if (normalizedTextId === null) {
        return;
      }
      const sel = readCurrentUtf16Selection();
      const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";

      if (normalizedBlockId === null || isCaption) {
        commitTextReplacement(sel.start, sel.end - sel.start, "\n");
        return;
      }

      // Check `---` horizontal rule shortcut on Enter
      if (
        !exitCodeBlock &&
        sel.start === sel.end &&
        textPolicy === "rich" &&
        liveText === "---"
      ) {
        const block = dataSource.getBlock(normalizedBlockId);
        if (block?.typeId === "core.paragraph" && !readBlockStringField(block, "list_type")) {
          dismissLocalTriggers();
          await dataSource.replaceTextUtf16Range(normalizedTextId, 0, 3, "");
          const hr = await dataSource.convertBlock(normalizedBlockId, {
            kind: "horizontal-rule",
          });
          const nextPara = await dataSource.createBlock(
            { kind: "paragraph" },
            { afterBlockId: hr.blockId },
          );
          if (nextPara.textId) {
            controllerRef.current?.requestFocus(nextPara.textId, 0);
          }
          return;
        }
      }

      dismissLocalTriggers();
      if (sel.end > sel.start) {
        await dataSource.replaceTextUtf16Range(
          normalizedTextId,
          sel.start,
          sel.end - sel.start,
          "",
        );
      }
      const splitRes = await dataSource.splitBlock(normalizedBlockId, sel.start, {
        exitCodeBlock,
      });
      if (splitRes.focusTextId) {
        if (normalizeArcaHexId(splitRes.focusTextId) === normalizedTextId) {
          focusAtOffset(splitRes.focusUtf16Offset);
        } else {
          controllerRef.current?.requestFocus(
            splitRes.focusTextId,
            splitRes.focusUtf16Offset,
          );
        }
      }
    },
    [
      commitTextReplacement,
      dataSource,
      dismissLocalTriggers,
      focusAtOffset,
      isCaption,
      normalizedBlockId,
      normalizedTextId,
      readCurrentUtf16Selection,
      textPolicy,
    ],
  );

  const handleBackspaceAtStart = useCallback(async () => {
    if (normalizedTextId === null || normalizedBlockId === null || isCaption) {
      return;
    }
    const block = dataSource.getBlock(normalizedBlockId);
    if (!block) {
      return;
    }
    const indent =
      block.fields.get("indent")?.kind === "value" &&
      (block.fields.get("indent") as { isSet: boolean }).isSet
        ? Number(
            (
              block.fields.get("indent") as {
                isSet: true;
                value: { kind: "uint" | "nint"; value: bigint };
              }
            ).value.value,
          )
        : 0;
    const listType = readBlockStringField(block, "list_type");
    const isFieldOnlyTransform = indent > 0 || listType !== null;

    if (!isFieldOnlyTransform) {
      if (actionsRef.current?.onBeforeBlockDelete?.(normalizedBlockId) === false) {
        return;
      }
    }

    dismissLocalTriggers();
    const merged = await dataSource.mergeWithPreviousBlock(normalizedBlockId);
    if (merged.action !== "noop") {
      if (merged.targetTextId) {
        if (normalizeArcaHexId(merged.targetTextId) === normalizedTextId) {
          focusAtOffset(merged.joinUtf16Offset);
        } else {
          controllerRef.current?.requestFocus(
            merged.targetTextId,
            merged.joinUtf16Offset,
          );
        }
      }
      return;
    }

    // Empty block with no mergeable previous text block -> delete if permitted
    const visible = dataSource.getText(normalizedTextId)?.visibleText ?? "";
    if (visible.length === 0) {
      if (actionsRef.current?.onBeforeBlockDelete?.(normalizedBlockId) === false) {
        return;
      }
      const delRes = await dataSource.deleteBlock(normalizedBlockId);
      if (delRes.deleted && delRes.focusTextId) {
        controllerRef.current?.requestFocus(delRes.focusTextId, "end");
      }
    }
  }, [
    dataSource,
    dismissLocalTriggers,
    focusAtOffset,
    isCaption,
    normalizedBlockId,
    normalizedTextId,
  ]);

  // Native DOM event listeners for beforeinput, composition, input fallback, keydown, paste, selectionchange
  useEffect(() => {
    const el = editorRef.current;
    if (!el || !canEdit || normalizedTextId === null) {
      return undefined;
    }

    const handleCompositionStart = () => {
      isComposingRef.current = true;
      setIsComposingState(true);
      const snap = dataSource.getText(normalizedTextId);
      frozenSnapshotRef.current = snap;
      const liveCommitted = snap?.visibleText ?? "";
      const sel = readCurrentUtf16Selection();
      compositionBaselineRef.current = {
        baseText: liveCommitted,
        start: sel.start,
        end: sel.end,
      };
    };

    const handleCompositionUpdate = () => {
      isComposingRef.current = true;
    };

    const prepareSafeDomReset = () => {
      const contentEl = contentRef.current;
      if (contentEl && contentEl.parentNode !== el) {
        // Guard React's removeChild if an OS IME or browser extension replaced el's children
        while (el.firstChild) {
          el.removeChild(el.firstChild);
        }
        el.appendChild(contentEl);
      }
      setDomResetKey((k) => k + 1);
    };

    const handleCompositionEnd = (event: CompositionEvent) => {
      isComposingRef.current = false;
      setIsComposingState(false);
      const liveCommitted = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const baseline = compositionBaselineRef.current;
      compositionBaselineRef.current = null;
      frozenSnapshotRef.current = null;
      const domCanonical = extractCanonicalTextFromDom(el);

      // Force clean React reconciliation of inner content node after OS IME mutation
      prepareSafeDomReset();

      if (baseline !== null) {
        let composedText = "";
        if (typeof event.data === "string" && event.data.length > 0) {
          composedText = event.data;
        } else {
          const prefix = baseline.baseText.slice(0, baseline.start);
          const suffix = baseline.baseText.slice(baseline.end);
          if (
            domCanonical.startsWith(prefix) &&
            domCanonical.endsWith(suffix) &&
            domCanonical.length >= prefix.length + suffix.length
          ) {
            composedText = domCanonical.slice(
              prefix.length,
              domCanonical.length - suffix.length,
            );
          } else {
            composedText =
              computeBlockUtf16ReplacementDiff(baseline.baseText, domCanonical)
                ?.insertedText ?? "";
          }
        }

        const remapped = remapUtf16SelectionForTextChange(
          baseline.baseText,
          liveCommitted,
          baseline.start,
          baseline.end,
        );
        const deleteLen = Math.max(0, remapped.end - remapped.start);
        if (deleteLen > 0 || composedText.length > 0) {
          commitTextReplacement(remapped.start, deleteLen, composedText);
        }
        return;
      }

      if (typeof event.data === "string" && event.data.length > 0) {
        const sel = readCurrentUtf16Selection();
        commitTextReplacement(sel.start, sel.end - sel.start, event.data);
        return;
      }

      const diff = computeBlockUtf16ReplacementDiff(liveCommitted, domCanonical);
      if (diff !== null) {
        commitTextReplacement(diff.startUtf16, diff.deleteLenUtf16, diff.insertedText);
      }
    };

    const handleBeforeInput = (rawEvent: Event) => {
      const event = rawEvent as InputEvent;
      if (isComposingRef.current || event.isComposing) {
        return;
      }
      const inputType = event.inputType;
      if (!inputType) {
        return;
      }
      const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const sel = readCurrentUtf16Selection();

      switch (inputType) {
        case "insertText":
        case "insertReplacementText": {
          const data = event.data ?? "";
          event.preventDefault();

          // Markdown autoformat on Space at start of plain paragraph
          if (
            data === " " &&
            sel.start === sel.end &&
            normalizedBlockId !== null &&
            !isCaption &&
            textPolicy === "rich"
          ) {
            const block = dataSource.getBlock(normalizedBlockId);
            if (
              block?.typeId === "core.paragraph" &&
              !readBlockStringField(block, "list_type")
            ) {
              const shortcut = detectMarkdownBlockShortcut(liveText, sel.start);
              if (shortcut !== null) {
                dismissLocalTriggers();
                void (async () => {
                  await dataSource.replaceTextUtf16Range(
                    normalizedTextId,
                    0,
                    shortcut.prefixLengthUtf16,
                    "",
                  );
                  const conv = await dataSource.convertBlock(
                    normalizedBlockId,
                    shortcut.spec,
                  );
                  if (shortcut.createTrailingParagraph) {
                    const nextPara = await dataSource.createBlock(
                      { kind: "paragraph" },
                      { afterBlockId: conv.blockId },
                    );
                    if (nextPara.textId) {
                      controllerRef.current?.requestFocus(nextPara.textId, 0);
                    }
                  } else if (conv.textId) {
                    if (normalizeArcaHexId(conv.textId) === normalizedTextId) {
                      focusAtOffset(0);
                    } else {
                      controllerRef.current?.requestFocus(conv.textId, 0);
                    }
                  }
                })().catch(reportAsyncError);
                return;
              }
            }
          }

          commitTextReplacement(sel.start, sel.end - sel.start, data);
          return;
        }

        case "insertLineBreak":
          event.preventDefault();
          commitTextReplacement(sel.start, sel.end - sel.start, "\n");
          return;

        case "insertParagraph":
          event.preventDefault();
          void handleEnterSplit(false).catch(reportAsyncError);
          return;

        case "deleteContentBackward": {
          event.preventDefault();
          if (sel.end > sel.start) {
            commitTextReplacement(sel.start, sel.end - sel.start, "");
            return;
          }
          if (sel.start === 0) {
            void handleBackspaceAtStart().catch(reportAsyncError);
            return;
          }
          const delStart = stepBackwardOneScalarUtf16(liveText, sel.start);
          commitTextReplacement(delStart, sel.start - delStart, "");
          return;
        }

        case "deleteContentForward": {
          event.preventDefault();
          if (sel.end > sel.start) {
            commitTextReplacement(sel.start, sel.end - sel.start, "");
            return;
          }
          if (sel.start < liveText.length) {
            const delEnd = stepForwardOneScalarUtf16(liveText, sel.start);
            commitTextReplacement(sel.start, delEnd - sel.start, "");
          }
          return;
        }

        case "deleteWordBackward": {
          event.preventDefault();
          if (sel.end > sel.start) {
            commitTextReplacement(sel.start, sel.end - sel.start, "");
            return;
          }
          const wordStart = findPrevWordBoundaryUtf16(liveText, sel.start);
          commitTextReplacement(wordStart, sel.start - wordStart, "");
          return;
        }

        case "deleteWordForward": {
          event.preventDefault();
          if (sel.end > sel.start) {
            commitTextReplacement(sel.start, sel.end - sel.start, "");
            return;
          }
          const wordEnd = findNextWordBoundaryUtf16(liveText, sel.start);
          commitTextReplacement(sel.start, wordEnd - sel.start, "");
          return;
        }

        case "deleteByCut":
          event.preventDefault();
          if (sel.end > sel.start) {
            commitTextReplacement(sel.start, sel.end - sel.start, "");
          }
          return;

        case "formatBold":
          event.preventDefault();
          void toggleMarkImpl("core.bold").catch(reportAsyncError);
          return;
        case "formatItalic":
          event.preventDefault();
          void toggleMarkImpl("core.italic").catch(reportAsyncError);
          return;
        case "formatUnderline":
          event.preventDefault();
          void toggleMarkImpl("core.underline").catch(reportAsyncError);
          return;
        case "formatStrikeThrough":
          event.preventDefault();
          void toggleMarkImpl("core.strikethrough").catch(reportAsyncError);
          return;
        case "historyUndo":
          event.preventDefault();
          if (dataSource.canUndo()) {
            void dataSource.undo().catch(reportAsyncError);
          }
          return;
        case "historyRedo":
          event.preventDefault();
          if (dataSource.canRedo()) {
            void dataSource.redo().catch(reportAsyncError);
          }
          return;
        default:
          return;
      }
    };

    const handleInputFallback = () => {
      if (isComposingRef.current) {
        return;
      }
      const liveCommitted = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const domCanonical = extractCanonicalTextFromDom(el);
      const diff = computeBlockUtf16ReplacementDiff(liveCommitted, domCanonical);
      if (diff !== null) {
        prepareSafeDomReset();
        commitTextReplacement(diff.startUtf16, diff.deleteLenUtf16, diff.insertedText);
      }
    };

    const handleNativeKeyDown = (event: globalThis.KeyboardEvent) => {
      if (isComposingRef.current || event.isComposing) {
        return;
      }

      const lower = event.key.toLowerCase();
      const mod = event.metaKey || event.ctrlKey;

      // Alt+ArrowUp / Alt+ArrowDown -> move block within slot
      if (event.altKey && !mod && normalizedBlockId !== null && !isCaption) {
        if (event.key === "ArrowUp" || event.key === "ArrowDown") {
          event.preventDefault();
          event.stopPropagation();
          const sel = readCurrentUtf16Selection();
          void dataSource
            .moveBlockByDelta(normalizedBlockId, event.key === "ArrowUp" ? -1 : 1)
            .then((moved) => {
              if (moved) {
                focusAtOffset(sel.start);
              }
            })
            .catch(reportAsyncError);
          return;
        }
        return;
      }

      // Undo / Redo (Cmd+Y on macOS is explicitly NOT intercepted, preserving M4 contract)
      const isUndo = mod && !event.shiftKey && lower === "z";
      const isRedo =
        (mod && event.shiftKey && lower === "z") ||
        (event.ctrlKey && !event.metaKey && !event.shiftKey && lower === "y");

      const findUndoFocusFallback = () => {
        const ordered = controllerRef.current?.getOrderedMountedEditors();
        if (!ordered || ordered.length <= 1) {
          return null;
        }
        const idx = ordered.findIndex(
          (h) => normalizeArcaHexId(h.textId) === normalizedTextId,
        );
        if (idx < 0) {
          return null;
        }
        return ordered[idx - 1] ?? ordered[idx + 1] ?? null;
      };

      const restoreFocusIfUnmounted = (
        fallback: ReturnType<typeof findUndoFocusFallback>,
      ) => {
        queueMicrotask(() => {
          if (
            (!editorRef.current || !editorRef.current.isConnected) &&
            fallback &&
            fallback.getElement()?.isConnected
          ) {
            fallback.focusAt("end");
          }
        });
      };

      if (isUndo) {
        event.preventDefault();
        event.stopPropagation();
        if (dataSource.canUndo()) {
          const fallback = findUndoFocusFallback();
          void dataSource
            .undo()
            .then(() => restoreFocusIfUnmounted(fallback))
            .catch(reportAsyncError);
        }
        return;
      }
      if (isRedo) {
        event.preventDefault();
        event.stopPropagation();
        if (dataSource.canRedo()) {
          const fallback = findUndoFocusFallback();
          void dataSource
            .redo()
            .then(() => restoreFocusIfUnmounted(fallback))
            .catch(reportAsyncError);
        }
        return;
      }

      // Rich-text mark shortcuts
      if (mod && textPolicy === "rich") {
        if (!event.shiftKey && lower === "b") {
          event.preventDefault();
          void toggleMarkImpl("core.bold").catch(reportAsyncError);
          return;
        }
        if (!event.shiftKey && lower === "i") {
          event.preventDefault();
          void toggleMarkImpl("core.italic").catch(reportAsyncError);
          return;
        }
        if (!event.shiftKey && lower === "u") {
          event.preventDefault();
          void toggleMarkImpl("core.underline").catch(reportAsyncError);
          return;
        }
        if (!event.shiftKey && (lower === "e" || event.key === "`")) {
          event.preventDefault();
          void toggleMarkImpl("core.code").catch(reportAsyncError);
          return;
        }
        if (event.shiftKey && (lower === "s" || lower === "x")) {
          event.preventDefault();
          void toggleMarkImpl("core.strikethrough").catch(reportAsyncError);
          return;
        }
      }

      if (event.key === "Escape") {
        if (activeSlashTriggerRef.current || activeMentionTriggerRef.current) {
          event.preventDefault();
          dismissLocalTriggers();
        }
        return;
      }

      if (event.key === "Enter") {
        if (event.shiftKey) {
          event.preventDefault();
          const sel = readCurrentUtf16Selection();
          commitTextReplacement(sel.start, sel.end - sel.start, "\n");
          return;
        }
        event.preventDefault();
        void handleEnterSplit(mod).catch(reportAsyncError);
        return;
      }

      if (event.key === "Backspace" && !mod) {
        const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";
        const sel = readCurrentUtf16Selection();
        if (sel.start === sel.end && sel.start === 0) {
          event.preventDefault();
          void handleBackspaceAtStart().catch(reportAsyncError);
          return;
        }
        if (
          sel.start === sel.end &&
          sel.start > 0 &&
          liveText[sel.start - 1] === "\uFFFC"
        ) {
          event.preventDefault();
          commitTextReplacement(sel.start - 1, 1, "");
          return;
        }
        return;
      }

      if (event.key === "Delete" && !mod) {
        const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";
        const sel = readCurrentUtf16Selection();
        if (
          sel.start === sel.end &&
          sel.start < liveText.length &&
          liveText[sel.start] === "\uFFFC"
        ) {
          event.preventDefault();
          commitTextReplacement(sel.start, 1, "");
          return;
        }
        return;
      }

      if (event.key === "Tab" && !mod) {
        if (textPolicy === "plain") {
          event.preventDefault();
          const sel = readCurrentUtf16Selection();
          commitTextReplacement(sel.start, sel.end - sel.start, "  ");
          return;
        }
        if (normalizedBlockId !== null && !isCaption) {
          const block = dataSource.getBlock(normalizedBlockId);
          if (
            block &&
            (block.typeId === "core.paragraph" ||
              block.typeId === "core.heading" ||
              block.typeId === "core.blockquote")
          ) {
            event.preventDefault();
            const sel = readCurrentUtf16Selection();
            void dataSource
              .indentBlock(normalizedBlockId, event.shiftKey ? -1 : 1)
              .then(() => {
                focusAtOffset(sel.start);
              })
              .catch(reportAsyncError);
            return;
          }
        }
      }

      // Cross-block arrow navigation at start/end boundaries
      if (
        !mod &&
        !event.shiftKey &&
        controllerRef.current &&
        (event.key === "ArrowLeft" ||
          event.key === "ArrowRight" ||
          event.key === "ArrowUp" ||
          event.key === "ArrowDown")
      ) {
        const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";
        const sel = readCurrentUtf16Selection();
        if (sel.start === sel.end) {
          if (event.key === "ArrowLeft" && sel.start === 0) {
            if (controllerRef.current.focusAdjacentEditor(normalizedTextId, -1, "end")) {
              event.preventDefault();
            }
            return;
          }
          if (event.key === "ArrowRight" && sel.start >= liveText.length) {
            if (controllerRef.current.focusAdjacentEditor(normalizedTextId, 1, "start")) {
              event.preventDefault();
            }
            return;
          }
          if (event.key === "ArrowUp") {
            const hasNewlineBefore = liveText.slice(0, sel.start).includes("\n");
            let onFirstLine = sel.start === 0 || !hasNewlineBefore;
            if (!onFirstLine && sel.boundingRect) {
              const hostRect = el.getBoundingClientRect();
              if (sel.boundingRect.top - hostRect.top < 12) {
                onFirstLine = true;
              }
            }
            if (onFirstLine && controllerRef.current.focusAdjacentEditor(normalizedTextId, -1, "end")) {
              event.preventDefault();
            }
            return;
          }
          if (event.key === "ArrowDown") {
            const hasNewlineAfter = liveText.slice(sel.start).includes("\n");
            let onLastLine = sel.start >= liveText.length || !hasNewlineAfter;
            if (!onLastLine && sel.boundingRect) {
              const hostRect = el.getBoundingClientRect();
              if (hostRect.bottom - sel.boundingRect.bottom < 12) {
                onLastLine = true;
              }
            }
            if (onLastLine && controllerRef.current.focusAdjacentEditor(normalizedTextId, 1, "start")) {
              event.preventDefault();
            }
            return;
          }
        }
      }
    };

    const handlePaste = (rawEvent: Event) => {
      const event = rawEvent as ClipboardEvent;
      const clipboard = event.clipboardData;
      if (!clipboard) {
        return;
      }
      event.preventDefault();

      const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const sel = readCurrentUtf16Selection();
      const startScalar = utf16OffsetToScalarIndex(liveText, sel.start);
      const endScalar = utf16OffsetToScalarIndex(liveText, sel.end);
      const pasteCtx: ArcaBlockPasteLocation = Object.freeze({
        blockId: normalizedBlockId,
        textId: normalizedTextId,
        startUtf16: sel.start,
        endUtf16: sel.end,
        startScalar,
        endScalar,
      });

      const files: File[] = [];
      if (clipboard.files && clipboard.files.length > 0) {
        for (let i = 0; i < clipboard.files.length; i += 1) {
          const f = clipboard.files[i];
          if (f) files.push(f);
        }
      } else if (clipboard.items && clipboard.items.length > 0) {
        for (let i = 0; i < clipboard.items.length; i += 1) {
          const item = clipboard.items[i];
          if (item && item.kind === "file") {
            const f = item.getAsFile();
            if (f) files.push(f);
          }
        }
      }

      const plainText = clipboard.getData?.("text/plain") ?? "";
      const htmlText = clipboard.getData?.("text/html") ?? "";

      void (async () => {
        // 1. Files -> host hook
        if (files.length > 0 && actionsRef.current?.onPasteFiles) {
          const handled = await actionsRef.current.onPasteFiles(files, pasteCtx);
          if (handled) {
            return;
          }
        }

        // 2. Single URL -> host hook, then auto-link over non-collapsed selection
        const trimmedPlain = plainText.trim();
        const safeUrl =
          trimmedPlain.length > 0 && !/\s/.test(trimmedPlain)
            ? validateRemoteMediaUrl(trimmedPlain)
            : null;
        if (safeUrl !== null) {
          if (actionsRef.current?.onPasteUrl) {
            const handled = await actionsRef.current.onPasteUrl(safeUrl, pasteCtx);
            if (handled) {
              return;
            }
          }
          if (endScalar > startScalar && textPolicy === "rich") {
            await dataSource.setTextMark(
              normalizedTextId,
              startScalar,
              endScalar,
              "core.link",
              Cbor.map([[Cbor.text("url"), Cbor.text(safeUrl)]]),
              "Fixed",
            );
            if (editorRef.current) {
              applyUtf16SelectionToDom(editorRef.current, sel.start, sel.end);
            }
            emitSelectionSnapshot(sel.start, sel.end, sel.boundingRect);
            return;
          }
        }

        // 3. Rich HTML paste (for rich text blocks)
        if (textPolicy === "rich" && htmlText.trim().length > 0) {
          const parsedBlocks = parseRichHtmlPaste(htmlText);
          if (parsedBlocks.length === 1) {
            const first = parsedBlocks[0]!;
            commitTextReplacement(
              sel.start,
              sel.end - sel.start,
              first.text,
              first.marks,
            );
            return;
          }
          if (parsedBlocks.length > 1 && normalizedBlockId !== null && !isCaption) {
            const first = parsedBlocks[0]!;
            await dataSource.replaceTextUtf16RangeWithMarks(
              normalizedTextId,
              sel.start,
              sel.end - sel.start,
              first.text,
              first.marks,
            );
            let prevId = normalizedBlockId;
            let lastTextId: string | null = normalizedTextId;
            let lastTextLen = first.text.length;
            for (let i = 1; i < parsedBlocks.length; i += 1) {
              const blk = parsedBlocks[i]!;
              const spec: ArcaBlockCreateSpec =
                blk.kind === "heading"
                  ? { kind: "heading", level: blk.headingLevel ?? 2 }
                  : blk.kind === "bulleted-list"
                    ? { kind: "bulleted-list" }
                    : blk.kind === "numbered-list"
                      ? { kind: "numbered-list" }
                      : blk.kind === "blockquote"
                        ? { kind: "blockquote" }
                        : blk.kind === "code-block"
                          ? { kind: "code-block", code: blk.text }
                          : { kind: "paragraph" };
              const created = await dataSource.createBlock(spec, {
                afterBlockId: prevId,
              });
              prevId = created.blockId;
              if (created.textId && blk.kind !== "code-block" && blk.text.length > 0) {
                await dataSource.replaceTextUtf16RangeWithMarks(
                  created.textId,
                  0,
                  0,
                  blk.text,
                  blk.marks,
                );
              }
              lastTextId = created.textId;
              lastTextLen = blk.text.length;
            }
            if (lastTextId) {
              controllerRef.current?.requestFocus(lastTextId, lastTextLen);
            }
            return;
          }
        }

        // 4. Plain text fallback
        if (plainText.length > 0) {
          const normalized = plainText.replace(/\r\n?/g, "\n");
          commitTextReplacement(sel.start, sel.end - sel.start, normalized);
        }
      })().catch(reportAsyncError);
    };

    const handleSelectionChange = () => {
      if (isComposingRef.current) {
        return;
      }
      if (typeof document === "undefined") {
        return;
      }
      const domSel = readDomSelectionUtf16(el);
      if (domSel === null) {
        return;
      }
      if (!isFocusedRef.current && document.activeElement !== el) {
        return;
      }
      const prev = savedSelectionRef.current;
      if (
        prev &&
        (prev.start !== domSel.startUtf16 || prev.end !== domSel.endUtf16)
      ) {
        pendingMarksRef.current.clear();
      }
      savedSelectionRef.current = {
        start: domSel.startUtf16,
        end: domSel.endUtf16,
      };
      emitSelectionSnapshot(
        domSel.startUtf16,
        domSel.endUtf16,
        domSel.boundingRect,
      );
      if (domSel.isCollapsed) {
        const liveText = dataSource.getText(normalizedTextId)?.visibleText ?? "";
        evaluateTriggers(liveText, domSel.startUtf16, domSel.boundingRect);
      } else {
        emitSlashTrigger(null);
        emitMentionTrigger(null);
      }
    };

    el.addEventListener("compositionstart", handleCompositionStart);
    el.addEventListener("compositionupdate", handleCompositionUpdate);
    el.addEventListener("compositionend", handleCompositionEnd);
    el.addEventListener("beforeinput", handleBeforeInput);
    el.addEventListener("input", handleInputFallback);
    el.addEventListener("keydown", handleNativeKeyDown);
    el.addEventListener("paste", handlePaste);
    if (typeof document !== "undefined") {
      document.addEventListener("selectionchange", handleSelectionChange);
    }
    return () => {
      el.removeEventListener("compositionstart", handleCompositionStart);
      el.removeEventListener("compositionupdate", handleCompositionUpdate);
      el.removeEventListener("compositionend", handleCompositionEnd);
      el.removeEventListener("beforeinput", handleBeforeInput);
      el.removeEventListener("input", handleInputFallback);
      el.removeEventListener("keydown", handleNativeKeyDown);
      el.removeEventListener("paste", handlePaste);
      if (typeof document !== "undefined") {
        document.removeEventListener("selectionchange", handleSelectionChange);
      }
    };
  }, [
    canEdit,
    commitTextReplacement,
    dataSource,
    dismissLocalTriggers,
    emitMentionTrigger,
    emitSelectionSnapshot,
    emitSlashTrigger,
    evaluateTriggers,
    focusAtOffset,
    handleBackspaceAtStart,
    handleEnterSplit,
    isCaption,
    normalizedBlockId,
    normalizedTextId,
    readCurrentUtf16Selection,
    reportAsyncError,
    textPolicy,
    toggleMarkImpl,
  ]);

  // Deterministically restore / remap selection on local & concurrent remote text or mark changes
  useLayoutEffect(() => {
    const prevCommitted = lastCommittedTextRef.current;
    lastCommittedTextRef.current = committedText;
    if (!canEdit || isComposingRef.current) {
      return;
    }
    const el = editorRef.current;
    if (!el) {
      return;
    }
    const isActive =
      typeof document !== "undefined" && document.activeElement === el;
    if (!isActive && !isFocusedRef.current) {
      return;
    }

    if (isLocalEditPendingRef.current) {
      const settled =
        pendingLocalOpsCountRef.current === 0 ||
        (optimisticTextRef.current !== null &&
          committedText === optimisticTextRef.current);
      if (settled) {
        isLocalEditPendingRef.current = false;
        optimisticTextRef.current = null;
      }
      const saved = savedSelectionRef.current;
      if (saved) {
        const start = Math.max(0, Math.min(committedText.length, saved.start));
        const end = Math.max(start, Math.min(committedText.length, saved.end));
        if (settled) {
          savedSelectionRef.current = { start, end };
        }
        applyUtf16SelectionToDom(el, start, end);
      }
      return;
    }

    if (prevCommitted !== committedText) {
      const baseSel = savedSelectionRef.current ?? {
        start: prevCommitted.length,
        end: prevCommitted.length,
      };
      const remapped = remapUtf16SelectionForTextChange(
        prevCommitted,
        committedText,
        baseSel.start,
        baseSel.end,
      );
      savedSelectionRef.current = { start: remapped.start, end: remapped.end };
      applyUtf16SelectionToDom(el, remapped.start, remapped.end);
      return;
    }

    // Re-apply selection after mark/inline DOM structure update or domResetKey remount
    const saved = savedSelectionRef.current;
    if (saved) {
      const start = Math.max(0, Math.min(committedText.length, saved.start));
      const end = Math.max(start, Math.min(committedText.length, saved.end));
      applyUtf16SelectionToDom(el, start, end);
    }
  }, [committedText, textSnapshot, domResetKey, canEdit]);

  if (normalizedTextId === null) {
    return null;
  }

  if (!canEdit) {
    return createElement(ArcaRichTextView, {
      textId: normalizedTextId,
      dataSource,
      actions,
      unstyled,
      className,
      style,
    });
  }

  // Freeze rendered snapshot during active OS IME composition so candidate UI stays undisturbed
  const renderedSnapshot =
    isComposingRef.current && frozenSnapshotRef.current !== null
      ? frozenSnapshotRef.current
      : textSnapshot;

  const segments = renderedSnapshot
    ? splitArcaRichTextSegments(renderedSnapshot, footnoteIndex)
    : [];
  const isEmpty = !renderedSnapshot || renderedSnapshot.visibleText.length === 0;
  const endsWithNewline =
    renderedSnapshot !== null && renderedSnapshot.visibleText.endsWith("\n");

  const editorStyle = arcaStyled(unstyled, {
    display: "block",
    width: "100%",
    minHeight: "1.2em",
    boxSizing: "border-box",
    margin: 0,
    padding: "2px 0",
    border: "none",
    outline: "none",
    whiteSpace: "pre-wrap",
    wordBreak: "break-word",
    background: "transparent",
    color: "inherit",
    font: "inherit",
    fontFamily: monospace
      ? "var(--arca-font-mono, ui-monospace, monospace)"
      : "inherit",
    lineHeight: "inherit",
    textAlign: "inherit",
    ...(style ?? {}),
  });

  const contentChildren: ReactNode[] = isEmpty
    ? [createElement("br", { key: "empty", "data-arca-empty-sentinel": "true" })]
    : [
        ...segments.map((segment, index) =>
          segment.kind === "text"
            ? renderMarkedTextSegment(
                segment,
                `t-${segment.startScalar}-${index}`,
                actions,
                unstyled,
              )
            : renderInlineAtomSegment(
                segment,
                `i-${segment.index}-${index}`,
                actions,
                unstyled,
                true,
              ),
        ),
        ...(endsWithNewline
          ? [
              createElement("br", {
                key: "trailing-br",
                "data-arca-trailing-break": "true",
              }),
            ]
          : []),
      ];

  return createElement(
    "span",
    {
      ref: editorRef,
      contentEditable: true,
      suppressContentEditableWarning: true,
      role: "textbox",
      "aria-multiline": "true",
      "aria-label": ariaLabel,
      "aria-placeholder": placeholder,
      "data-arca-text-editor": "true",
      "data-arca-rich-editor": "true",
      "data-arca-text-id": normalizedTextId,
      "data-arca-block-id": normalizedBlockId ?? undefined,
      "data-arca-empty": isEmpty ? "true" : "false",
      "data-arca-placeholder": isEmpty && placeholder ? placeholder : undefined,
      "data-arca-composing": isComposingState ? "true" : "false",
      spellCheck: textPolicy === "rich",
      className,
      style: editorStyle,
      onFocus: () => {
        isFocusedRef.current = true;
        const sel = readCurrentUtf16Selection();
        savedSelectionRef.current = { start: sel.start, end: sel.end };
        onFocusText?.(normalizedTextId);
        emitSelectionSnapshot(sel.start, sel.end, sel.boundingRect);
      },
      onBlur: () => {
        const wasFocused = isFocusedRef.current;
        isFocusedRef.current = false;
        pendingMarksRef.current.clear();
        if (onBlurText) {
          onBlurText(normalizedTextId);
        } else if (wasFocused || focusedTextId === normalizedTextId) {
          onFocusText?.(null);
        }
      },
    },
    createElement(
      "span",
      {
        ref: contentRef,
        key: domResetKey,
        "data-arca-rich-content": "true",
      },
      ...contentChildren,
    ),
  );
}

/** Explicit alias for the headless `contenteditable` collaborative rich-text editor. */
export const ArcaRichTextEditor = ArcaBlockTextEditor;
