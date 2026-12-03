import React, {
  createElement,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ChangeEvent,
  type CSSProperties,
  type MouseEvent,
  type ReactNode,
} from "react";

import type { CborValue, InlineView, MarkRangeView } from "@arca9/collab/client";

import type { ArcaBlockDataSource } from "./data_source";
import { getFootnoteOrdinal, validateRemoteMediaUrl } from "./derivations";
import { arcaStyled, sanitizeCssColor } from "./theme";
import {
  normalizeArcaHexId,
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
): ReactNode {
  switch (segment.inlineKind) {
    case "core.mention": {
      const refVal = segment.ref ?? segment.displayLabel;
      return createElement(
        "button",
        {
          key,
          type: "button",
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
        "time",
        {
          key,
          dateTime: segment.dateValue ?? undefined,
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
          }),
        },
        segment.displayLabel,
      );

    case "core.inline-equation":
      return createElement(
        "code",
        {
          key,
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
          }),
        },
        segment.displayLabel,
      );

    case "core.footnote-reference": {
      const identifier = segment.identifier ?? segment.displayLabel;
      return createElement(
        "button",
        {
          key,
          type: "button",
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
          "data-arca-inline": segment.rawKind,
          style: arcaStyled(unstyled, {
            fontFamily: "var(--arca-font-mono, ui-monospace, monospace)",
            fontSize: "0.85em",
            padding: "1px 5px",
            borderRadius: "4px",
            background: "var(--arca-surface-subtle, rgba(128, 128, 128, 0.12))",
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
  readonly dataSource: ArcaBlockDataSource;
  readonly isEditable: boolean;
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

/**
 * Multi-`textId` IME-safe collaborative inline text editor subscribing ONLY to
 * `dataSource.subscribeText(textId)`. Falls back cleanly to `ArcaRichTextView`
 * (with zero editable placeholder text) when read-only or non-inline-editable.
 */
export function ArcaBlockTextEditor({
  textId,
  dataSource,
  isEditable,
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

  const subscribeText = useCallback(
    (listener: () => void) =>
      normalizedTextId !== null
        ? dataSource.subscribeText(normalizedTextId, listener)
        : () => {},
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

  const committedText = textSnapshot?.visibleText ?? "";
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const actionsRef = useRef<ArcaBlockActions | undefined>(actions);
  actionsRef.current = actions;
  const isFocusedRef = useRef<boolean>(false);
  const isComposingRef = useRef<boolean>(false);
  const compositionBaselineRef = useRef<{
    baseText: string;
    start: number;
    end: number;
  } | null>(null);
  const suppressNextChangeValueRef = useRef<string | null>(null);
  const lastCommittedTextRef = useRef<string>(committedText);
  const savedSelectionRef = useRef<{ start: number; end: number } | null>(null);
  const isLocalEditPendingRef = useRef<boolean>(false);
  const [composingDraft, setComposingDraft] = useState<string | null>(null);

  const reportAsyncError = useCallback((error: unknown) => {
    actionsRef.current?.onError?.(error);
  }, []);

  const captureCurrentSelection = useCallback(() => {
    const el = textareaRef.current;
    if (!el) {
      return;
    }
    const start = el.selectionStart ?? el.value.length;
    const end = el.selectionEnd ?? start;
    savedSelectionRef.current = { start, end };
  }, []);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el || !canEdit || normalizedTextId === null) {
      return undefined;
    }

    const handleCompositionStart = (event: CompositionEvent) => {
      isComposingRef.current = true;
      suppressNextChangeValueRef.current = null;
      const liveCommitted = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const start = Math.min(
        liveCommitted.length,
        Math.max(0, el.selectionStart ?? liveCommitted.length),
      );
      const end = Math.min(
        liveCommitted.length,
        Math.max(start, el.selectionEnd ?? start),
      );
      compositionBaselineRef.current = {
        baseText: liveCommitted,
        start,
        end,
      };
      const preedit = event.data ?? "";
      setComposingDraft(
        liveCommitted.slice(0, start) + preedit + liveCommitted.slice(end),
      );
    };

    const handleCompositionUpdate = (event: CompositionEvent) => {
      isComposingRef.current = true;
      const baseline = compositionBaselineRef.current;
      const baseText =
        baseline?.baseText ??
        dataSource.getText(normalizedTextId)?.visibleText ??
        "";
      const start = baseline?.start ?? baseText.length;
      const end = baseline?.end ?? start;
      const preedit = event.data ?? "";
      const candidate =
        el.value !== baseText
          ? el.value
          : baseText.slice(0, start) + preedit + baseText.slice(end);
      setComposingDraft(candidate);
    };

    const handleCompositionEnd = (event: CompositionEvent) => {
      isComposingRef.current = false;
      const liveCommitted = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const baseline = compositionBaselineRef.current;
      compositionBaselineRef.current = null;
      const finalDomValue = el.value;
      setComposingDraft(null);

      // Guard against duplicate immediate React `onChange` firing right after `compositionend`
      // before an async thin-client refresh updates `liveCommitted`.
      suppressNextChangeValueRef.current = finalDomValue;
      queueMicrotask(() => {
        if (suppressNextChangeValueRef.current === finalDomValue) {
          suppressNextChangeValueRef.current = null;
        }
      });

      if (baseline !== null) {
        let composedText = "";
        if (typeof event.data === "string" && event.data.length > 0) {
          composedText = event.data;
        } else {
          const prefix = baseline.baseText.slice(0, baseline.start);
          const suffix = baseline.baseText.slice(baseline.end);
          if (
            finalDomValue.startsWith(prefix) &&
            finalDomValue.endsWith(suffix) &&
            finalDomValue.length >= prefix.length + suffix.length
          ) {
            composedText = finalDomValue.slice(
              prefix.length,
              finalDomValue.length - suffix.length,
            );
          } else {
            composedText =
              computeBlockUtf16ReplacementDiff(baseline.baseText, finalDomValue)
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
          const nextCaret = remapped.start + composedText.length;
          savedSelectionRef.current = { start: nextCaret, end: nextCaret };
          isLocalEditPendingRef.current = true;
          void dataSource
            .replaceTextUtf16Range(
              normalizedTextId,
              remapped.start,
              deleteLen,
              composedText,
            )
            .catch(reportAsyncError);
        }
        return;
      }

      const diff = computeBlockUtf16ReplacementDiff(liveCommitted, finalDomValue);
      if (diff !== null) {
        const nextCaret = diff.startUtf16 + diff.insertedText.length;
        savedSelectionRef.current = { start: nextCaret, end: nextCaret };
        isLocalEditPendingRef.current = true;
        void dataSource
          .replaceTextUtf16Range(
            normalizedTextId,
            diff.startUtf16,
            diff.deleteLenUtf16,
            diff.insertedText,
          )
          .catch(reportAsyncError);
      }
    };

    const handleNativeKeyDown = (event: globalThis.KeyboardEvent) => {
      if (isComposingRef.current) {
        return;
      }
      if (event.altKey) {
        return;
      }
      const lower = event.key.toLowerCase();
      const isUndo = (event.metaKey || event.ctrlKey) && !event.shiftKey && lower === "z";
      const isRedo =
        ((event.metaKey || event.ctrlKey) && event.shiftKey && lower === "z") ||
        (event.ctrlKey && !event.metaKey && !event.shiftKey && lower === "y");

      if (isUndo) {
        event.preventDefault();
        event.stopPropagation();
        if (dataSource.canUndo()) {
          void dataSource.undo().catch(reportAsyncError);
        }
      } else if (isRedo) {
        event.preventDefault();
        event.stopPropagation();
        if (dataSource.canRedo()) {
          void dataSource.redo().catch(reportAsyncError);
        }
      }
    };

    const handleNativeSelect = () => {
      captureCurrentSelection();
    };
    const handleDocumentSelectionChange = () => {
      if (typeof document !== "undefined" && document.activeElement === el) {
        captureCurrentSelection();
      }
    };

    el.addEventListener("compositionstart", handleCompositionStart);
    el.addEventListener("compositionupdate", handleCompositionUpdate);
    el.addEventListener("compositionend", handleCompositionEnd);
    el.addEventListener("keydown", handleNativeKeyDown);
    el.addEventListener("select", handleNativeSelect);
    if (typeof document !== "undefined") {
      document.addEventListener("selectionchange", handleDocumentSelectionChange);
    }
    return () => {
      el.removeEventListener("compositionstart", handleCompositionStart);
      el.removeEventListener("compositionupdate", handleCompositionUpdate);
      el.removeEventListener("compositionend", handleCompositionEnd);
      el.removeEventListener("keydown", handleNativeKeyDown);
      el.removeEventListener("select", handleNativeSelect);
      if (typeof document !== "undefined") {
        document.removeEventListener(
          "selectionchange",
          handleDocumentSelectionChange,
        );
      }
    };
  }, [canEdit, captureCurrentSelection, dataSource, normalizedTextId, reportAsyncError]);

  const displayedValue =
    composingDraft !== null ? composingDraft : committedText;

  // Preserve & remap caret/selection when committedText changes while focused (remote or local edits).
  useLayoutEffect(() => {
    const prevCommitted = lastCommittedTextRef.current;
    lastCommittedTextRef.current = committedText;
    if (!canEdit || isComposingRef.current || prevCommitted === committedText) {
      return;
    }
    const el = textareaRef.current;
    if (!el) {
      return;
    }
    const isActive =
      typeof document !== "undefined" && document.activeElement === el;
    if (!isActive && !isFocusedRef.current) {
      return;
    }
    if (isLocalEditPendingRef.current) {
      isLocalEditPendingRef.current = false;
      const saved = savedSelectionRef.current;
      if (saved) {
        const start = Math.max(0, Math.min(committedText.length, saved.start));
        const end = Math.max(start, Math.min(committedText.length, saved.end));
        savedSelectionRef.current = { start, end };
        el.setSelectionRange(start, end);
      }
      return;
    }
    const baseSel = savedSelectionRef.current ?? {
      start: el.selectionStart ?? prevCommitted.length,
      end: el.selectionEnd ?? prevCommitted.length,
    };
    const remapped = remapUtf16SelectionForTextChange(
      prevCommitted,
      committedText,
      baseSel.start,
      baseSel.end,
    );
    savedSelectionRef.current = { start: remapped.start, end: remapped.end };
    el.setSelectionRange(remapped.start, remapped.end);
  }, [committedText, canEdit]);

  // Auto-size height cleanly in styled mode without forcing parent re-renders.
  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el || unstyled || !canEdit) {
      return;
    }
    if (el.scrollHeight > 0) {
      el.style.height = "auto";
      el.style.height = `${el.scrollHeight}px`;
    }
  }, [displayedValue, unstyled, canEdit]);

  const handleChange = useCallback(
    (event: ChangeEvent<HTMLTextAreaElement>) => {
      if (normalizedTextId === null) {
        return;
      }
      const nextValue = event.currentTarget.value;
      const nativeEvent = event.nativeEvent as InputEvent | undefined;
      if (isComposingRef.current || nativeEvent?.isComposing) {
        setComposingDraft(nextValue);
        return;
      }
      if (
        suppressNextChangeValueRef.current !== null &&
        nextValue === suppressNextChangeValueRef.current
      ) {
        suppressNextChangeValueRef.current = null;
        return;
      }
      suppressNextChangeValueRef.current = null;
      const selStart = event.currentTarget.selectionStart ?? nextValue.length;
      const selEnd = event.currentTarget.selectionEnd ?? selStart;
      savedSelectionRef.current = { start: selStart, end: selEnd };

      const liveCommitted = dataSource.getText(normalizedTextId)?.visibleText ?? "";
      const diff = computeBlockUtf16ReplacementDiff(liveCommitted, nextValue);
      if (diff !== null) {
        isLocalEditPendingRef.current = true;
        void dataSource
          .replaceTextUtf16Range(
            normalizedTextId,
            diff.startUtf16,
            diff.deleteLenUtf16,
            diff.insertedText,
          )
          .catch(reportAsyncError);
      }
    },
    [dataSource, normalizedTextId, reportAsyncError],
  );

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

  const editorStyle = arcaStyled(unstyled, {
    width: "100%",
    boxSizing: "border-box",
    margin: 0,
    padding: "2px 0",
    border: "none",
    outline: "none",
    resize: "none",
    overflow: "hidden",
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

  return createElement("textarea", {
    ref: textareaRef,
    rows: 1,
    "data-arca-text-editor": "true",
    "data-arca-text-id": normalizedTextId,
    "data-arca-composing": composingDraft !== null ? "true" : "false",
    className,
    style: editorStyle,
    value: displayedValue,
    placeholder,
    "aria-label": ariaLabel,
    onChange: handleChange,
    onSelect: captureCurrentSelection,
    onKeyUp: captureCurrentSelection,
    onMouseUp: captureCurrentSelection,
    onFocus: () => {
      isFocusedRef.current = true;
      captureCurrentSelection();
      onFocusText?.(normalizedTextId);
    },
    onBlur: () => {
      const wasFocused = isFocusedRef.current;
      isFocusedRef.current = false;
      if (onBlurText) {
        onBlurText(normalizedTextId);
      } else if (wasFocused || focusedTextId === normalizedTextId) {
        onFocusText?.(null);
      }
    },
  });
}
