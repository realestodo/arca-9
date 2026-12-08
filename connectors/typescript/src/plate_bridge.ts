import { Cbor, encodeCborValue, type CborValue } from "./cbor_codec";
import {
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  type MarkBoundaryMode,
} from "./core_types";
import {
  blockNeighbors,
  dateValue,
  footnoteReferenceValue,
  inlineEquationValue,
  mentionValue,
  resolveDefinition,
  type HostStepCommand,
  type InlineKind,
  type PlacementTarget,
  type RegistryKey,
} from "./host_command";
import type {
  ComponentView,
  FieldView,
  InlineView,
  TextView,
} from "./read_surface";
import type { ArcaThinClient, ArcaThinCommandOptions } from "./thin_client";

export type PlateJsonPrimitive = string | number | boolean | null;
export type PlateJsonValue =
  | PlateJsonPrimitive
  | readonly PlateJsonValue[]
  | { readonly [key: string]: PlateJsonValue | undefined };

export interface PlateTextLeaf {
  readonly text: string;
  readonly bold?: boolean;
  readonly italic?: boolean;
  readonly underline?: boolean;
  readonly strikethrough?: boolean;
  readonly code?: boolean;
  readonly kbd?: boolean;
  readonly subscript?: boolean;
  readonly superscript?: boolean;
  readonly highlight?: boolean | string;
  readonly color?: string;
  readonly backgroundColor?: string;
  readonly fontSize?: string | number;
  readonly fontFamily?: string;
  readonly [key: string]: PlateJsonValue | undefined;
}

export interface PlateElement {
  readonly type: string;
  readonly id?: string;
  readonly children: readonly PlateDescendant[];
  readonly [key: string]: PlateJsonValue | readonly PlateDescendant[] | undefined;
}

export type PlateDescendant = PlateElement | PlateTextLeaf;

export type PlateListExportFormat = "indent" | "classic";

export interface CustomPlateBlockImportPlan {
  readonly typeId: string;
  readonly schemaVersion?: number;
  readonly initialFields?: ReadonlyArray<readonly [string, CborValue]>;
  readonly ownedTextField?: {
    readonly field: string;
    readonly policy: "rich" | "plain";
    readonly inlineNodes: readonly PlateDescendant[];
  } | null;
  readonly slotChildren?: Readonly<Record<string, readonly PlateElement[]>>;
}

export interface CustomPlateBlockAdapter {
  readonly plateType: string;
  readonly arcaTypeId: string;
  readonly schemaVersion?: number;
  /** Optional manifest JSON object (format 1) appended via operation 131 when absent from registryKeys. */
  readonly manifest?: Readonly<Record<string, PlateJsonValue>>;
  readonly toArca: (element: PlateElement) => CustomPlateBlockImportPlan;
  readonly fromArca: (context: {
    readonly component: ComponentView;
    readonly readOwnedText: (field: string) => TextView | null;
    readonly exportSlotChildren: (slot: string) => PlateElement[];
  }) => PlateElement;
}

export interface PlateImportOptions {
  readonly target?: PlacementTarget;
  readonly maxStepsPerTransaction?: number;
  readonly undoable?: boolean;
  readonly undoGroup?: string | null;
  readonly customBlocks?: readonly CustomPlateBlockAdapter[];
}

export interface PlateImportResult {
  readonly rootComponentIdsHex: readonly string[];
  readonly transactionCount: number;
  readonly stateHashHex: string | null;
}

export interface PlateExportOptions {
  readonly target?: PlacementTarget;
  readonly listFormat?: PlateListExportFormat;
  readonly customBlocks?: readonly CustomPlateBlockAdapter[];
}

const plate_DEFAULT_MAX_STEPS_PER_TX = 128;

const plate_BLOCK_STYLE_ARCA_TYPES = new Set<string>([
  "core.paragraph",
  "core.heading",
  "core.blockquote",
  "core.code-block",
  "core.details",
  "core.image",
  "core.video",
  "core.audio",
  "core.file",
  "core.media-embed",
]);

const plate_LIST_CAPABLE_ARCA_TYPES = new Set<string>([
  "core.paragraph",
  "core.heading",
  "core.blockquote",
]);

const plate_MEDIA_ARCA_TYPES = new Set<string>([
  "core.image",
  "core.video",
  "core.audio",
  "core.file",
  "core.media-embed",
]);

const plate_TEXT_ALIGN_VALUES = new Set<string>([
  "start",
  "left",
  "center",
  "right",
  "end",
  "justify",
]);

const plate_MEDIA_ALIGN_VALUES = new Set<string>(["left", "center", "right"]);

const plate_MEDIA_EMBED_SOURCE_KINDS = new Set<string>([
  "allowlisted_snippet",
  "iframe",
  "url",
]);

const plate_UTF8_ENCODER = new TextEncoder();
const plate_ASCII_TOKEN_RE = /^[\x21-\x7e]{1,64}$/;

const plate_INLINE_ELEMENT_TYPES = new Set<string>([
  "a",
  "link",
  "mention",
  "date",
  "inline_equation",
  "footnote_ref",
]);

const plate_CLASSIC_LIST_ALLOWED_ITEM_BLOCKS = new Set<string>([
  "lic",
  "p",
  "paragraph",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "heading",
  "blockquote",
]);

const plate_CONTAINER_ELEMENT_TYPES = new Set<string>([
  "blockquote",
  "callout",
  "toggle",
  "details",
  "column_group",
  "column-group",
  "column",
  "table",
  "tr",
  "table_row",
  "td",
  "th",
  "footnote_definition",
  "footnote",
]);

const plate_LIST_PROP_KEYS = new Set<string>([
  "listType",
  "listStyleType",
  "listStyle",
  "listId",
  "listStart",
  "listRestart",
  "listLevels",
  "checked",
]);

function plate_invalidArgument(message: string): never {
  throw createArcaError("InvalidArgument", message);
}

function plate_utf8ByteLength(value: string): number {
  return plate_UTF8_ENCODER.encode(value).byteLength;
}

function plate_assertMaxUtf8Bytes(
  value: string,
  maxBytes: number,
  label: string,
): string {
  const byteLen = plate_utf8ByteLength(value);
  if (byteLen > maxBytes) {
    plate_invalidArgument(
      `${label} exceeds maximum of ${maxBytes} UTF-8 bytes (got ${byteLen})`,
    );
  }
  return value;
}

function plate_assertPrintableAscii(
  value: string,
  maxBytes: number,
  label: string,
): string {
  if (
    value.length < 1 ||
    value.length > maxBytes ||
    !/^[\x20-\x7e]+$/.test(value)
  ) {
    plate_invalidArgument(
      `${label} must be 1..${maxBytes} printable ASCII characters`,
    );
  }
  return value;
}

function plate_assertAsciiToken(value: string, label: string): string {
  if (!plate_ASCII_TOKEN_RE.test(value)) {
    plate_invalidArgument(
      `${label} must match ascii_token (1..64 printable non-whitespace ASCII characters)`,
    );
  }
  return value;
}

function plate_isIgnorableEmptyTextLeaf(node: PlateDescendant): boolean {
  return (
    typeof node === "object" &&
    node !== null &&
    !plate_isElement(node) &&
    typeof node.text === "string" &&
    node.text === ""
  );
}

function plate_isElement(node: PlateDescendant): node is PlateElement {
  return (
    typeof node === "object" &&
    node !== null &&
    typeof (node as { readonly type?: unknown }).type === "string" &&
    Array.isArray((node as { readonly children?: unknown }).children)
  );
}

function plate_isFlowBlockElement(node: PlateDescendant): node is PlateElement {
  return plate_isElement(node) && !plate_INLINE_ELEMENT_TYPES.has(node.type);
}

function plate_scalarLength(text: string): number {
  return Array.from(text).length;
}

function plate_clampInt(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, Math.trunc(value)));
}

function plate_formatFiniteNumberPlain(num: number): string {
  if (!Number.isFinite(num)) {
    plate_invalidArgument(`Numeric value must be finite, got ${String(num)}`);
  }
  if (Object.is(num, -0) || num === 0) {
    return "0";
  }
  const direct = num.toString();
  if (!/[eE]/.test(direct)) {
    return direct;
  }
  const sci = /^(-?)(\d+)(?:\.(\d+))?[eE]([+-]?\d+)$/.exec(direct);
  if (!sci) {
    plate_invalidArgument(`Unable to expand scientific notation number: ${direct}`);
  }
  const sign = sci[1] ?? "";
  const intDigits = sci[2] ?? "0";
  const fracDigits = sci[3] ?? "";
  const exponent = Number.parseInt(sci[4] ?? "0", 10);
  const digits = `${intDigits}${fracDigits}`;
  const decimalPos = intDigits.length + exponent;
  if (decimalPos <= 0) {
    return `${sign}0.${"0".repeat(-decimalPos)}${digits}`;
  }
  if (decimalPos >= digits.length) {
    return `${sign}${digits}${"0".repeat(decimalPos - digits.length)}`;
  }
  const fracPart = digits.slice(decimalPos).replace(/0+$/, "");
  return fracPart.length > 0
    ? `${sign}${digits.slice(0, decimalPos)}.${fracPart}`
    : `${sign}${digits.slice(0, decimalPos)}`;
}

function plate_exportCanonicalDecimal(canonicalStr: string): number | string {
  const num = Number(canonicalStr);
  if (
    Number.isFinite(num) &&
    !Object.is(num, -0) &&
    plate_formatFiniteNumberPlain(num) === canonicalStr
  ) {
    return num;
  }
  return canonicalStr;
}

function plate_normalizeDecimalString(
  raw: unknown,
  options: {
    readonly allowZero: boolean;
    readonly allowNegative: boolean;
    readonly stripPx: boolean;
    readonly label: string;
  },
): string {
  let str: string;
  if (typeof raw === "number") {
    str = plate_formatFiniteNumberPlain(raw);
  } else if (typeof raw === "string") {
    str = raw.trim();
    if (options.stripPx && str.toLowerCase().endsWith("px")) {
      str = str.slice(0, -2).trim();
    }
  } else {
    plate_invalidArgument(`${options.label} must be a number or decimal string`);
  }

  const match = /^(-?)(?:(\d+)(?:\.(\d*))?|\.(\d+))$/.exec(str);
  if (!match) {
    plate_invalidArgument(
      `${options.label} is not a valid decimal value: ${String(raw)}`,
    );
  }
  const isNegative = match[1] === "-";
  const rawInt = match[2] ?? "0";
  const rawFrac = match[3] ?? match[4] ?? "";
  const intPart = rawInt.replace(/^0+(?=\d)/, "") || "0";
  const fracPart = rawFrac.replace(/0+$/, "");

  if (intPart === "0" && fracPart.length === 0) {
    if (!options.allowZero) {
      plate_invalidArgument(`${options.label} must be a positive non-zero decimal`);
    }
    return "0";
  }
  if (isNegative && !options.allowNegative) {
    plate_invalidArgument(`${options.label} must be non-negative`);
  }
  return `${isNegative ? "-" : ""}${intPart}${
    fracPart.length > 0 ? `.${fracPart}` : ""
  }`;
}

function plate_normalizeDecimalPercent(raw: unknown, label: string): string {
  let inner: unknown = raw;
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (!trimmed.endsWith("%")) {
      plate_invalidArgument(`${label} must end with '%', got ${raw}`);
    }
    inner = trimmed.slice(0, -1).trim();
  }
  const normalized = plate_normalizeDecimalString(inner, {
    allowZero: true,
    allowNegative: false,
    stripPx: false,
    label,
  });
  return `${normalized}%`;
}

/**
 * Deterministically converts a JSON manifest or structured field value into canonical `CborValue`.
 * Non-integer numbers are rejected per ADR-0023 decision 4 (canonical values forbid floats).
 */
export function manifestJsonToCborValue(
  json: PlateJsonValue | Uint8Array,
): CborValue {
  if (json === null) {
    return Cbor.null();
  }
  if (json instanceof Uint8Array) {
    return Cbor.bytes(json);
  }
  switch (typeof json) {
    case "boolean":
      return Cbor.bool(json);
    case "string":
      return Cbor.text(json);
    case "number": {
      if (!Number.isSafeInteger(json)) {
        plate_invalidArgument(
          `Non-integer number ${String(
            json,
          )} is forbidden in canonical CBOR; encode fractional numbers as ADR-0023 canonical decimal strings`,
        );
      }
      return Cbor.int(json);
    }
    case "object": {
      if (Array.isArray(json)) {
        return Cbor.array(
          json.map((item) => manifestJsonToCborValue(item as PlateJsonValue)),
        );
      }
      const entries: Array<readonly [CborValue, CborValue]> = [];
      for (const [key, val] of Object.entries(json)) {
        if (val === undefined) {
          continue;
        }
        entries.push([
          Cbor.text(key),
          manifestJsonToCborValue(val as PlateJsonValue),
        ]);
      }
      return Cbor.map(entries);
    }
    default:
      plate_invalidArgument(`Unsupported JSON value type: ${typeof json}`);
  }
}

function plate_excalidrawJsonToCborValue(
  json: PlateJsonValue | Uint8Array,
): CborValue {
  if (json === null) {
    return Cbor.null();
  }
  if (json instanceof Uint8Array) {
    return Cbor.bytes(json);
  }
  switch (typeof json) {
    case "boolean":
      return Cbor.bool(json);
    case "string":
      return Cbor.text(json);
    case "number": {
      if (!Number.isFinite(json)) {
        plate_invalidArgument(`Excalidraw number must be finite: ${String(json)}`);
      }
      if (Number.isSafeInteger(json)) {
        return Cbor.int(json);
      }
      return Cbor.text(
        plate_normalizeDecimalString(json, {
          allowZero: true,
          allowNegative: true,
          stripPx: false,
          label: "excalidraw decimal",
        }),
      );
    }
    case "object": {
      if (Array.isArray(json)) {
        return Cbor.array(
          json.map((item) =>
            plate_excalidrawJsonToCborValue(item as PlateJsonValue),
          ),
        );
      }
      const entries: Array<readonly [CborValue, CborValue]> = [];
      for (const [key, val] of Object.entries(json)) {
        if (val === undefined) {
          continue;
        }
        entries.push([
          Cbor.text(key),
          plate_excalidrawJsonToCborValue(val as PlateJsonValue),
        ]);
      }
      return Cbor.map(entries);
    }
    default:
      plate_invalidArgument(`Unsupported Excalidraw value type: ${typeof json}`);
  }
}

function plate_cborToJsonValue(value: CborValue): PlateJsonValue {
  switch (value.kind) {
    case "null":
      return null;
    case "bool":
      return value.value;
    case "text":
      return value.value;
    case "uint":
    case "nint": {
      const asNum = Number(value.value);
      if (!Number.isSafeInteger(asNum)) {
        return value.value.toString();
      }
      return asNum;
    }
    case "bytes":
      return bytesToLowerHex(value.value);
    case "array":
      return value.value.map(plate_cborToJsonValue);
    case "map": {
      const out: Record<string, PlateJsonValue> = {};
      for (const [k, v] of value.value) {
        const keyStr =
          k.kind === "text" ? k.value : bytesToLowerHex(encodeCborValue(k));
        out[keyStr] = plate_cborToJsonValue(v);
      }
      return out;
    }
  }
}

function plate_copyElementProps(
  source: PlateElement,
  omitKeys: ReadonlySet<string>,
): Record<string, PlateJsonValue> {
  const out: Record<string, PlateJsonValue> = {};
  for (const [key, val] of Object.entries(source)) {
    if (
      key === "type" ||
      key === "children" ||
      omitKeys.has(key) ||
      val === undefined
    ) {
      continue;
    }
    out[key] = val as PlateJsonValue;
  }
  return out;
}

function plate_flattenListElement(
  listElement: PlateElement,
  depth: number,
  out: PlateElement[],
): void {
  const clampedIndent = plate_clampInt(depth, 1, 16);
  const isOrdered = listElement.type === "ol";
  const rawStart =
    typeof listElement.start === "number" && Number.isSafeInteger(listElement.start)
      ? listElement.start
      : typeof listElement.listStart === "number" &&
          Number.isSafeInteger(listElement.listStart)
        ? listElement.listStart
        : undefined;
  const inheritedStyle =
    typeof listElement.listStyleType === "string" &&
    listElement.listStyleType.length > 0
      ? listElement.listStyleType
      : undefined;

  let firstDirectItem = true;

  for (const rawChild of listElement.children) {
    if (!plate_isElement(rawChild)) {
      if (rawChild.text.length > 0) {
        const listType = isOrdered ? "numbered" : "bulleted";
        const listStyleType =
          inheritedStyle ?? (isOrdered ? "decimal" : "disc");
        out.push({
          type: "p",
          listType,
          listStyleType,
          indent: clampedIndent,
          ...(isOrdered && firstDirectItem && rawStart !== undefined
            ? { listStart: rawStart }
            : {}),
          children: [rawChild],
        });
        firstDirectItem = false;
      }
      continue;
    }

    if (rawChild.type === "ul" || rawChild.type === "ol") {
      plate_flattenListElement(rawChild, depth + 1, out);
      continue;
    }

    if (
      rawChild.type !== "li" &&
      rawChild.type !== "action_item" &&
      rawChild.type !== "todo_li"
    ) {
      if (!plate_CLASSIC_LIST_ALLOWED_ITEM_BLOCKS.has(rawChild.type)) {
        plate_invalidArgument(
          `Unsupported flow block '${rawChild.type}' directly inside '${listElement.type}' list`,
        );
      }
    }

    const liElement = rawChild;
    const hasChecked =
      typeof liElement.checked === "boolean" ||
      liElement.type === "action_item" ||
      liElement.type === "todo_li" ||
      liElement.listType === "task" ||
      liElement.listStyleType === "todo";
    const itemListType: "bulleted" | "numbered" | "task" = hasChecked
      ? "task"
      : isOrdered
        ? "numbered"
        : "bulleted";
    const itemListStyleType =
      typeof liElement.listStyleType === "string" &&
      liElement.listStyleType.length > 0
        ? liElement.listStyleType
        : hasChecked
          ? "todo"
          : inheritedStyle ?? (isOrdered ? "decimal" : "disc");

    const itemStart =
      typeof liElement.listStart === "number" &&
      Number.isSafeInteger(liElement.listStart)
        ? liElement.listStart
        : isOrdered && firstDirectItem && rawStart !== undefined
          ? rawStart
          : undefined;

    let emittedPrimaryForLi = false;
    const inlineBuffer: PlateDescendant[] = [];

    const flushInlineBuffer = (): void => {
      if (inlineBuffer.length === 0) {
        return;
      }
      const nonEmpty =
        inlineBuffer.length > 1 ||
        !plate_isElement(inlineBuffer[0]!) ||
        true;
      if (nonEmpty) {
        const liExtra = plate_copyElementProps(
          liElement,
          new Set(["checked", "start", "listStart", "listType", "listStyleType", "indent"]),
        );
        out.push({
          ...liExtra,
          type: "p",
          listType: itemListType,
          listStyleType: itemListStyleType,
          indent: clampedIndent,
          ...( !emittedPrimaryForLi && itemStart !== undefined
            ? { listStart: itemStart }
            : {}),
          ...(hasChecked ? { checked: Boolean(liElement.checked) } : {}),
          children: [...inlineBuffer],
        });
        emittedPrimaryForLi = true;
        firstDirectItem = false;
      }
      inlineBuffer.length = 0;
    };

    for (const liChild of liElement.children) {
      if (!plate_isFlowBlockElement(liChild)) {
        inlineBuffer.push(liChild);
        continue;
      }

      flushInlineBuffer();

      if (liChild.type === "ul" || liChild.type === "ol") {
        if (!emittedPrimaryForLi) {
          out.push({
            type: "p",
            listType: itemListType,
            listStyleType: itemListStyleType,
            indent: clampedIndent,
            ...(itemStart !== undefined ? { listStart: itemStart } : {}),
            ...(hasChecked ? { checked: Boolean(liElement.checked) } : {}),
            children: [{ text: "" }],
          });
          emittedPrimaryForLi = true;
          firstDirectItem = false;
        }
        plate_flattenListElement(liChild, depth + 1, out);
        continue;
      }

      if (liChild.type === "action_item" || liChild.type === "todo_li") {
        out.push({
          ...plate_copyElementProps(liChild, new Set(["indent"])),
          type: "p",
          listType: "task",
          listStyleType: "todo",
          indent: plate_clampInt(depth + 1, 1, 16),
          checked: Boolean(liChild.checked),
          children: liChild.children,
        });
        continue;
      }

      if (!plate_CLASSIC_LIST_ALLOWED_ITEM_BLOCKS.has(liChild.type)) {
        plate_invalidArgument(
          `Classic list item cannot flatten unsupported child block '${liChild.type}' (ADR-0023 decision 3)`,
        );
      }

      const targetType =
        liChild.type === "lic" || liChild.type === "paragraph"
          ? "p"
          : liChild.type;
      const mergedProps = {
        ...plate_copyElementProps(
          liElement,
          new Set(["checked", "start", "listStart", "listType", "listStyleType", "indent"]),
        ),
        ...plate_copyElementProps(
          liChild,
          new Set(["checked", "listStart", "listType", "listStyleType", "indent"]),
        ),
      };
      out.push({
        ...mergedProps,
        type: targetType,
        listType: itemListType,
        listStyleType: itemListStyleType,
        indent: clampedIndent,
        ...(!emittedPrimaryForLi && itemStart !== undefined
          ? { listStart: itemStart }
          : {}),
        ...(hasChecked ? { checked: Boolean(liElement.checked) } : {}),
        children: liChild.children,
      });
      emittedPrimaryForLi = true;
      firstDirectItem = false;
    }

    flushInlineBuffer();

    if (!emittedPrimaryForLi) {
      out.push({
        type: "p",
        listType: itemListType,
        listStyleType: itemListStyleType,
        indent: clampedIndent,
        ...(itemStart !== undefined ? { listStart: itemStart } : {}),
        ...(hasChecked ? { checked: Boolean(liElement.checked) } : {}),
        children: [{ text: "" }],
      });
      firstDirectItem = false;
    }
  }
}

/**
 * Pure structural transform converting `@platejs/list-classic` nested `ul` / `ol` -> `li` -> `lic`
 * and `action_item` / `todo_li` elements into flat Plate v53 indent-list blocks.
 */
export function flattenClassicPlateLists(
  nodes: readonly PlateElement[],
): PlateElement[] {
  const out: PlateElement[] = [];
  for (const node of nodes) {
    if (node.type === "ul" || node.type === "ol") {
      plate_flattenListElement(node, 1, out);
      continue;
    }
    if (node.type === "action_item" || node.type === "todo_li") {
      const explicitIndent =
        typeof node.indent === "number" && Number.isSafeInteger(node.indent)
          ? plate_clampInt(node.indent, 0, 16)
          : 1;
      const extra = plate_copyElementProps(
        node,
        new Set(["checked", "indent", "listType", "listStyleType"]),
      );
      out.push({
        ...extra,
        type: "p",
        listType: "task",
        listStyleType: "todo",
        indent: explicitIndent,
        checked: Boolean(node.checked),
        children: node.children,
      });
      continue;
    }
    if (
      plate_CONTAINER_ELEMENT_TYPES.has(node.type) &&
      node.children.length > 0 &&
      node.children.every(plate_isElement)
    ) {
      out.push({
        ...node,
        children: flattenClassicPlateLists(node.children as readonly PlateElement[]),
      });
      continue;
    }
    out.push(node);
  }
  return out;
}

interface plate_MutableClassicLi {
  readonly checked?: boolean;
  readonly children: PlateElement[];
}

interface plate_OpenClassicList {
  readonly wrapperType: "ul" | "ol";
  readonly indent: number;
  readonly start?: number;
  readonly customListStyleType?: string;
  readonly items: plate_MutableClassicLi[];
}

function plate_extractFlatListInfo(node: PlateElement): {
  readonly listType: "bulleted" | "numbered" | "task";
  readonly wrapperType: "ul" | "ol";
  readonly indent: number;
  readonly checked?: boolean;
  readonly listStart?: number;
  readonly customListStyleType?: string;
} | null {
  const rawListType =
    typeof node.listType === "string" ? node.listType : undefined;
  const rawStyleType =
    typeof node.listStyleType === "string"
      ? node.listStyleType
      : typeof node.listStyle === "string"
        ? node.listStyle
        : undefined;

  let listType: "bulleted" | "numbered" | "task" | null = null;
  let customStyle: string | undefined;

  if (
    rawListType === "bulleted" ||
    rawListType === "numbered" ||
    rawListType === "task"
  ) {
    listType = rawListType;
    if (
      rawStyleType !== undefined &&
      rawStyleType !== "disc" &&
      rawStyleType !== "decimal" &&
      rawStyleType !== "todo"
    ) {
      customStyle = rawStyleType;
    }
  } else if (rawStyleType !== undefined && rawStyleType.length > 0) {
    if (rawStyleType === "disc") {
      listType = "bulleted";
    } else if (rawStyleType === "circle" || rawStyleType === "square") {
      listType = "bulleted";
      customStyle = rawStyleType;
    } else if (rawStyleType === "todo") {
      listType = "task";
    } else if (rawStyleType === "decimal") {
      listType = "numbered";
    } else {
      listType = "numbered";
      customStyle = rawStyleType;
    }
  }

  if (listType === null) {
    return null;
  }

  const indent =
    typeof node.indent === "number" && Number.isSafeInteger(node.indent)
      ? plate_clampInt(node.indent, 0, 16)
      : 1;
  const listStart =
    typeof node.listStart === "number" && Number.isSafeInteger(node.listStart)
      ? node.listStart
      : undefined;
  const checked =
    listType === "task"
      ? typeof node.checked === "boolean"
        ? node.checked
        : false
      : undefined;

  return {
    listType,
    wrapperType: listType === "numbered" ? "ol" : "ul",
    indent,
    ...(checked !== undefined ? { checked } : {}),
    ...(listStart !== undefined ? { listStart } : {}),
    ...(customStyle !== undefined ? { customListStyleType: customStyle } : {}),
  };
}

function plate_finalizeOpenList(open: plate_OpenClassicList): PlateElement {
  return {
    type: open.wrapperType,
    ...(open.wrapperType === "ol" && open.start !== undefined
      ? { start: open.start }
      : {}),
    ...(open.customListStyleType !== undefined
      ? { listStyleType: open.customListStyleType }
      : {}),
    children: open.items.map((item) => ({
      type: "li",
      ...(item.checked !== undefined ? { checked: item.checked } : {}),
      children: item.children,
    })),
  };
}

/**
 * Inverse pure structural transform converting contiguous runs of flat Plate v53 indent-list blocks
 * back into nested `@platejs/list-classic` `ul` / `ol` -> `li` -> `lic` trees.
 */
export function nestClassicPlateLists(
  nodes: readonly PlateElement[],
): PlateElement[] {
  const out: PlateElement[] = [];
  const stack: plate_OpenClassicList[] = [];

  const popOne = (): void => {
    const popped = stack.pop()!;
    const built = plate_finalizeOpenList(popped);
    if (stack.length > 0) {
      const parent = stack[stack.length - 1]!;
      const lastItem = parent.items[parent.items.length - 1]!;
      lastItem.children.push(built);
    } else {
      out.push(built);
    }
  };

  const flushAll = (): void => {
    while (stack.length > 0) {
      popOne();
    }
  };

  for (const node of nodes) {
    const info = plate_extractFlatListInfo(node);
    if (!info) {
      flushAll();
      if (
        plate_CONTAINER_ELEMENT_TYPES.has(node.type) &&
        node.children.length > 0 &&
        node.children.every(plate_isElement)
      ) {
        out.push({
          ...node,
          children: nestClassicPlateLists(
            node.children as readonly PlateElement[],
          ),
        });
      } else {
        out.push(node);
      }
      continue;
    }

    while (stack.length > 0 && stack[stack.length - 1]!.indent > info.indent) {
      popOne();
    }

    if (stack.length > 0 && stack[stack.length - 1]!.indent === info.indent) {
      const currentTop = stack[stack.length - 1]!;
      const startsNewOrderedRun =
        info.wrapperType === "ol" && info.listStart !== undefined;
      if (
        currentTop.wrapperType !== info.wrapperType ||
        currentTop.customListStyleType !== info.customListStyleType ||
        startsNewOrderedRun
      ) {
        popOne();
      }
    }

    if (stack.length === 0 || stack[stack.length - 1]!.indent < info.indent) {
      const currentIndent =
        stack.length === 0 ? 0 : stack[stack.length - 1]!.indent;
      for (let d = currentIndent + 1; d < info.indent; d += 1) {
        stack.push({
          wrapperType: info.wrapperType,
          indent: d,
          items: [
            {
              children: [{ type: "lic", children: [{ text: "" }] }],
            },
          ],
        });
      }
      stack.push({
        wrapperType: info.wrapperType,
        indent: info.indent,
        ...(info.wrapperType === "ol" && info.listStart !== undefined
          ? { start: info.listStart }
          : {}),
        ...(info.customListStyleType !== undefined
          ? { customListStyleType: info.customListStyleType }
          : {}),
        items: [],
      });
    }

    const strippedProps = plate_copyElementProps(
      node,
      new Set([...plate_LIST_PROP_KEYS, "indent"]),
    );
    const contentTag =
      node.type === "p" || node.type === "paragraph" ? "lic" : node.type;
    const contentElement: PlateElement = {
      ...strippedProps,
      type: contentTag,
      children: node.children,
    };

    stack[stack.length - 1]!.items.push({
      ...(info.checked !== undefined ? { checked: info.checked } : {}),
      children: [contentElement],
    });
  }

  flushAll();
  return out;
}

// ---------------------------------------------------------------------------------------------
// Rich & Plain Text Planning and Export
// ---------------------------------------------------------------------------------------------

interface plate_MarkSpec {
  readonly key: string;
  readonly value: CborValue;
  readonly boundaryMode: MarkBoundaryMode;
  readonly encodedHex: string;
}

interface plate_PlannedMarkSpan {
  readonly startScalar: number;
  readonly endScalar: number;
  readonly key: string;
  readonly value: CborValue;
  readonly boundaryMode: MarkBoundaryMode;
  readonly encodedHex: string;
}

type plate_TextContentStep =
  | {
      readonly kind: "text";
      readonly scalarIndex: number;
      readonly text: string;
    }
  | {
      readonly kind: "inline";
      readonly scalarIndex: number;
      readonly inlineKind: InlineKind;
      readonly value: CborValue;
    };

interface plate_PlannedTextPayload {
  readonly policy: "rich" | "plain";
  readonly contentSteps: readonly plate_TextContentStep[];
  readonly markSpans: readonly plate_PlannedMarkSpan[];
}

function plate_makeMarkSpec(
  key: string,
  value: CborValue,
  boundaryMode: MarkBoundaryMode,
): plate_MarkSpec {
  return {
    key,
    value,
    boundaryMode,
    encodedHex: bytesToLowerHex(encodeCborValue(value)),
  };
}

function plate_extractNodeLeafMarks(
  node: Readonly<Record<string, unknown>>,
): plate_MarkSpec[] {
  const specs: plate_MarkSpec[] = [];
  if (node.bold === true) {
    specs.push(plate_makeMarkSpec("core.bold", Cbor.bool(true), "Expanding"));
  }
  if (node.italic === true) {
    specs.push(plate_makeMarkSpec("core.italic", Cbor.bool(true), "Expanding"));
  }
  if (node.underline === true) {
    specs.push(
      plate_makeMarkSpec("core.underline", Cbor.bool(true), "Expanding"),
    );
  }
  if (node.strikethrough === true) {
    specs.push(
      plate_makeMarkSpec("core.strikethrough", Cbor.bool(true), "Expanding"),
    );
  }
  if (node.code === true) {
    specs.push(plate_makeMarkSpec("core.code", Cbor.bool(true), "Expanding"));
  }
  if (node.kbd === true) {
    specs.push(plate_makeMarkSpec("core.kbd", Cbor.bool(true), "Expanding"));
  }
  if (node.subscript === true) {
    specs.push(
      plate_makeMarkSpec("core.subscript", Cbor.bool(true), "Expanding"),
    );
  }
  if (node.superscript === true) {
    specs.push(
      plate_makeMarkSpec("core.superscript", Cbor.bool(true), "Expanding"),
    );
  }
  if (
    node.highlight === true ||
    (typeof node.highlight === "string" && node.highlight.length > 0)
  ) {
    specs.push(
      plate_makeMarkSpec("core.highlight", Cbor.bool(true), "Expanding"),
    );
  }
  if (typeof node.color === "string" && node.color.length > 0) {
    specs.push(
      plate_makeMarkSpec(
        "core.color",
        Cbor.text(plate_assertPrintableAscii(node.color, 64, "mark core.color")),
        "Expanding",
      ),
    );
  }
  if (
    typeof node.backgroundColor === "string" &&
    node.backgroundColor.length > 0
  ) {
    specs.push(
      plate_makeMarkSpec(
        "core.background-color",
        Cbor.text(
          plate_assertPrintableAscii(
            node.backgroundColor,
            64,
            "mark core.background-color",
          ),
        ),
        "Expanding",
      ),
    );
  }
  if (
    (typeof node.fontSize === "string" && node.fontSize.length > 0) ||
    (typeof node.fontSize === "number" && Number.isFinite(node.fontSize))
  ) {
    specs.push(
      plate_makeMarkSpec(
        "core.font-size",
        Cbor.text(
          plate_assertPrintableAscii(
            String(node.fontSize),
            32,
            "mark core.font-size",
          ),
        ),
        "Expanding",
      ),
    );
  }
  if (typeof node.fontFamily === "string" && node.fontFamily.length > 0) {
    specs.push(
      plate_makeMarkSpec(
        "core.font-family",
        Cbor.text(
          plate_assertPrintableAscii(
            node.fontFamily,
            256,
            "mark core.font-family",
          ),
        ),
        "Expanding",
      ),
    );
  }
  return specs;
}

function plate_mergeMarkSpecs(
  inherited: readonly plate_MarkSpec[],
  own: readonly plate_MarkSpec[],
): plate_MarkSpec[] {
  if (own.length === 0) {
    return [...inherited];
  }
  const byKey = new Map<string, plate_MarkSpec>();
  for (const m of inherited) {
    byKey.set(m.key, m);
  }
  for (const m of own) {
    byKey.set(m.key, m);
  }
  return [...byKey.values()];
}

function plate_extractPlainText(nodes: readonly PlateDescendant[]): string {
  let out = "";
  for (const node of nodes) {
    if (!plate_isElement(node)) {
      out += node.text;
    } else {
      out += plate_extractPlainText(node.children);
    }
  }
  return out;
}

function plate_planPlainText(text: string): plate_PlannedTextPayload {
  if (text.length === 0) {
    return { policy: "plain", contentSteps: [], markSpans: [] };
  }
  return {
    policy: "plain",
    contentSteps: [{ kind: "text", scalarIndex: 0, text }],
    markSpans: [],
  };
}

function plate_planRichText(
  nodes: readonly PlateDescendant[],
): plate_PlannedTextPayload {
  let scalarCursor = 0;
  const contentSteps: Array<
    | { kind: "text"; scalarIndex: number; text: string }
    | {
        kind: "inline";
        scalarIndex: number;
        inlineKind: InlineKind;
        value: CborValue;
      }
  > = [];
  const markSpans: Array<{
    startScalar: number;
    endScalar: number;
    key: string;
    value: CborValue;
    boundaryMode: MarkBoundaryMode;
    encodedHex: string;
  }> = [];

  const recordMarks = (
    startScalar: number,
    endScalar: number,
    marks: readonly plate_MarkSpec[],
  ): void => {
    if (startScalar >= endScalar) {
      return;
    }
    for (const m of marks) {
      let merged = false;
      for (let idx = markSpans.length - 1; idx >= 0; idx -= 1) {
        const prev = markSpans[idx]!;
        if (prev.key !== m.key) {
          continue;
        }
        if (
          prev.endScalar === startScalar &&
          prev.encodedHex === m.encodedHex &&
          prev.boundaryMode === m.boundaryMode
        ) {
          prev.endScalar = endScalar;
          merged = true;
        }
        break;
      }
      if (!merged) {
        markSpans.push({
          startScalar,
          endScalar,
          key: m.key,
          value: m.value,
          boundaryMode: m.boundaryMode,
          encodedHex: m.encodedHex,
        });
      }
    }
  };

  const emitText = (text: string, activeMarks: readonly plate_MarkSpec[]): void => {
    if (text.length === 0) {
      return;
    }
    const lenScalars = plate_scalarLength(text);
    const startScalar = scalarCursor;
    const endScalar = startScalar + lenScalars;
    const lastStep = contentSteps[contentSteps.length - 1];
    if (lastStep && lastStep.kind === "text") {
      lastStep.text += text;
    } else {
      contentSteps.push({ kind: "text", scalarIndex: startScalar, text });
    }
    recordMarks(startScalar, endScalar, activeMarks);
    scalarCursor = endScalar;
  };

  const emitInline = (
    inlineKind: InlineKind,
    value: CborValue,
    activeMarks: readonly plate_MarkSpec[],
  ): void => {
    const startScalar = scalarCursor;
    const endScalar = startScalar + 1;
    contentSteps.push({
      kind: "inline",
      scalarIndex: startScalar,
      inlineKind,
      value,
    });
    recordMarks(startScalar, endScalar, activeMarks);
    scalarCursor = endScalar;
  };

  const visitNodes = (
    items: readonly PlateDescendant[],
    inheritedMarks: readonly plate_MarkSpec[],
  ): void => {
    for (const item of items) {
      if (!plate_isElement(item)) {
        const ownMarks = plate_extractNodeLeafMarks(
          item as unknown as Readonly<Record<string, unknown>>,
        );
        emitText(item.text, plate_mergeMarkSpecs(inheritedMarks, ownMarks));
        continue;
      }

      const ownLeafMarks = plate_extractNodeLeafMarks(
        item as unknown as Readonly<Record<string, unknown>>,
      );

      if (item.type === "a" || item.type === "link") {
        const url = typeof item.url === "string" ? item.url : "";
        if (url.length === 0) {
          plate_invalidArgument("Inline link element requires a non-empty 'url'");
        }
        plate_assertMaxUtf8Bytes(url, 2048, "link.url");
        const target =
          typeof item.target === "string" && item.target.length > 0
            ? plate_assertMaxUtf8Bytes(item.target, 64, "link.target")
            : undefined;
        const linkCbor = Cbor.map([
          [Cbor.text("url"), Cbor.text(url)],
          ...(target !== undefined
            ? ([[Cbor.text("target"), Cbor.text(target)]] as const)
            : []),
        ]);
        const linkSpec = plate_makeMarkSpec("core.link", linkCbor, "Fixed");
        const combined = plate_mergeMarkSpecs(inheritedMarks, [
          linkSpec,
          ...ownLeafMarks,
        ]);
        visitNodes(item.children, combined);
        continue;
      }

      const combinedMarks = plate_mergeMarkSpecs(inheritedMarks, ownLeafMarks);

      if (item.type === "mention") {
        const explicitRef =
          typeof item.ref === "string" && item.ref.length > 0
            ? item.ref
            : undefined;
        const kindStr =
          typeof item.kind === "string" && item.kind.length > 0
            ? item.kind
            : undefined;
        const idStr =
          item.id !== undefined && item.id !== null && String(item.id).length > 0
            ? String(item.id)
            : undefined;
        const valueStr =
          item.value !== undefined && item.value !== null
            ? String(item.value)
            : undefined;
        const titleStr =
          typeof item.title === "string" ? item.title : undefined;
        const explicitLabel =
          typeof item.label === "string" ? item.label : undefined;

        const ref =
          explicitRef ??
          (kindStr !== undefined && idStr !== undefined
            ? `${kindStr}:${idStr}`
            : String(idStr ?? valueStr ?? ""));
        if (ref.length === 0) {
          plate_invalidArgument(
            "Inline mention element requires 'ref' or ('kind'/'id'/'value')",
          );
        }
        plate_assertMaxUtf8Bytes(ref, 512, "mention.ref");
        const label = explicitLabel ?? titleStr ?? valueStr;
        if (label !== undefined) {
          plate_assertMaxUtf8Bytes(label, 512, "mention.label");
        }
        emitInline("core.mention", mentionValue(ref, label), combinedMarks);
        continue;
      }

      if (item.type === "date") {
        const dateStr = String(item.date ?? item.value ?? "");
        if (dateStr.length === 0) {
          plate_invalidArgument("Inline date element requires non-empty 'date' or 'value'");
        }
        plate_assertMaxUtf8Bytes(dateStr, 64, "date.value");
        emitInline("core.date", dateValue(dateStr), combinedMarks);
        continue;
      }

      if (item.type === "inline_equation") {
        const texStr = String(
          item.texExpression ?? item.tex ?? item.latex ?? "",
        );
        plate_assertMaxUtf8Bytes(texStr, 16384, "inline_equation.tex");
        emitInline(
          "core.inline-equation",
          inlineEquationValue(texStr),
          combinedMarks,
        );
        continue;
      }

      if (item.type === "footnote_ref") {
        const identifier = String(item.identifier ?? item.value ?? "");
        if (identifier.length === 0) {
          plate_invalidArgument(
            "Inline footnote_ref element requires non-empty 'identifier'",
          );
        }
        plate_assertAsciiToken(identifier, "footnote_ref.identifier");
        emitInline(
          "core.footnote-reference",
          footnoteReferenceValue(identifier),
          combinedMarks,
        );
        continue;
      }

      plate_invalidArgument(
        `Unsupported element type '${item.type}' inside rich text`,
      );
    }
  };

  visitNodes(nodes, []);
  return {
    policy: "rich",
    contentSteps,
    markSpans,
  };
}

function plate_readCborMapTextEntries(
  value: CborValue,
): ReadonlyMap<string, string> {
  const out = new Map<string, string>();
  if (value.kind !== "map") {
    return out;
  }
  for (const [k, v] of value.value) {
    if (k.kind === "text" && v.kind === "text") {
      out.set(k.value, v.value);
    }
  }
  return out;
}

function plate_exportInlineAtom(
  inlineView: InlineView,
  leafProps: Readonly<Record<string, PlateJsonValue>>,
): PlateElement {
  const fields = plate_readCborMapTextEntries(inlineView.value);
  switch (inlineView.kind) {
    case "core.mention": {
      const ref = fields.get("ref") ?? "";
      const label = fields.get("label");
      const colonIdx = ref.indexOf(":");
      const hasKindId =
        colonIdx > 0 &&
        colonIdx < ref.length - 1 &&
        !ref.slice(colonIdx + 1).startsWith("//");
      const displayLabel = label ?? ref;
      if (hasKindId) {
        const kind = ref.slice(0, colonIdx);
        const id = ref.slice(colonIdx + 1);
        return {
          ...leafProps,
          type: "mention",
          ref,
          label: displayLabel,
          value: displayLabel,
          kind,
          id,
          title: displayLabel,
          children: [{ text: "" }],
        };
      }
      return {
        ...leafProps,
        type: "mention",
        ref,
        ...(label !== undefined
          ? { label, value: label, title: label }
          : { value: ref }),
        children: [{ text: "" }],
      };
    }
    case "core.date": {
      const dateStr = fields.get("value") ?? "";
      return {
        ...leafProps,
        type: "date",
        date: dateStr,
        children: [{ text: "" }],
      };
    }
    case "core.inline-equation": {
      const texStr = fields.get("tex") ?? "";
      return {
        ...leafProps,
        type: "inline_equation",
        texExpression: texStr,
        children: [{ text: "" }],
      };
    }
    case "core.footnote-reference": {
      const identifier = fields.get("identifier") ?? "";
      return {
        ...leafProps,
        type: "footnote_ref",
        identifier,
        children: [{ text: "" }],
      };
    }
    default:
      return {
        ...leafProps,
        type: inlineView.kind,
        children: [{ text: "" }],
      };
  }
}

function plate_exportRichText(textView: TextView): PlateDescendant[] {
  const scalars = Array.from(textView.visible);
  if (scalars.length === 0) {
    return [{ text: "" }];
  }

  const inlineByIndex = new Map<number, InlineView>();
  for (const inlineItem of textView.inlines) {
    inlineByIndex.set(inlineItem.index, inlineItem);
  }

  const stateAtScalar = (
    scalarIdx: number,
  ): {
    readonly linkSig: string | null;
    readonly linkUrl?: string;
    readonly linkTarget?: string;
    readonly leafSig: string;
    readonly leafProps: Readonly<Record<string, PlateJsonValue>>;
  } => {
    let linkUrl: string | undefined;
    let linkTarget: string | undefined;
    const leafProps: Record<string, PlateJsonValue> = {};

    for (const mark of textView.marks) {
      if (scalarIdx < mark.start || scalarIdx >= mark.end) {
        continue;
      }
      switch (mark.key) {
        case "core.bold":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.bold = true;
          }
          break;
        case "core.italic":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.italic = true;
          }
          break;
        case "core.underline":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.underline = true;
          }
          break;
        case "core.strikethrough":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.strikethrough = true;
          }
          break;
        case "core.code":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.code = true;
          }
          break;
        case "core.kbd":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.kbd = true;
          }
          break;
        case "core.subscript":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.subscript = true;
          }
          break;
        case "core.superscript":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.superscript = true;
          }
          break;
        case "core.highlight":
          if (mark.value.kind === "bool" && mark.value.value) {
            leafProps.highlight = true;
          } else if (mark.value.kind === "text") {
            leafProps.highlight = mark.value.value;
          }
          break;
        case "core.color":
          if (mark.value.kind === "text") {
            leafProps.color = mark.value.value;
          }
          break;
        case "core.background-color":
          if (mark.value.kind === "text") {
            leafProps.backgroundColor = mark.value.value;
          }
          break;
        case "core.font-size":
          if (mark.value.kind === "text") {
            leafProps.fontSize = mark.value.value;
          }
          break;
        case "core.font-family":
          if (mark.value.kind === "text") {
            leafProps.fontFamily = mark.value.value;
          }
          break;
        case "core.link": {
          const linkMap = plate_readCborMapTextEntries(mark.value);
          linkUrl = linkMap.get("url");
          linkTarget = linkMap.get("target");
          break;
        }
        default:
          break;
      }
    }

    const sortedKeys = Object.keys(leafProps).sort();
    const leafSig = sortedKeys
      .map((k) => `${k}:${JSON.stringify(leafProps[k])}`)
      .join("|");
    const linkSig =
      linkUrl !== undefined
        ? `${JSON.stringify(linkUrl)}|${JSON.stringify(linkTarget ?? null)}`
        : null;

    return {
      linkSig,
      ...(linkUrl !== undefined ? { linkUrl } : {}),
      ...(linkTarget !== undefined ? { linkTarget } : {}),
      leafSig,
      leafProps,
    };
  };

  const perScalar = scalars.map((_, idx) => stateAtScalar(idx));
  const annotated: Array<{
    readonly linkSig: string | null;
    readonly linkUrl?: string;
    readonly linkTarget?: string;
    readonly node: PlateDescendant;
  }> = [];

  let cursor = 0;
  while (cursor < scalars.length) {
    const state = perScalar[cursor]!;
    const inlineItem = inlineByIndex.get(cursor);
    if (inlineItem !== undefined) {
      annotated.push({
        linkSig: state.linkSig,
        ...(state.linkUrl !== undefined ? { linkUrl: state.linkUrl } : {}),
        ...(state.linkTarget !== undefined
          ? { linkTarget: state.linkTarget }
          : {}),
        node: plate_exportInlineAtom(inlineItem, state.leafProps),
      });
      cursor += 1;
      continue;
    }

    let end = cursor + 1;
    while (
      end < scalars.length &&
      !inlineByIndex.has(end) &&
      perScalar[end]!.linkSig === state.linkSig &&
      perScalar[end]!.leafSig === state.leafSig
    ) {
      end += 1;
    }
    const leafNode: PlateTextLeaf = {
      text: scalars.slice(cursor, end).join(""),
      ...state.leafProps,
    };
    annotated.push({
      linkSig: state.linkSig,
      ...(state.linkUrl !== undefined ? { linkUrl: state.linkUrl } : {}),
      ...(state.linkTarget !== undefined
        ? { linkTarget: state.linkTarget }
        : {}),
      node: leafNode,
    });
    cursor = end;
  }

  const out: PlateDescendant[] = [];
  let idx = 0;
  while (idx < annotated.length) {
    const first = annotated[idx]!;
    if (first.linkSig === null || first.linkUrl === undefined) {
      out.push(first.node);
      idx += 1;
      continue;
    }
    const linkChildren: PlateDescendant[] = [first.node];
    let next = idx + 1;
    while (next < annotated.length && annotated[next]!.linkSig === first.linkSig) {
      linkChildren.push(annotated[next]!.node);
      next += 1;
    }
    out.push({
      type: "a",
      url: first.linkUrl,
      ...(first.linkTarget !== undefined ? { target: first.linkTarget } : {}),
      children: linkChildren,
    });
    idx = next;
  }

  return out;
}

// ---------------------------------------------------------------------------------------------
// Block Field Helpers (Import & Export)
// ---------------------------------------------------------------------------------------------

function plate_appendBlockStyleFields(
  arcaTypeId: string,
  element: PlateElement,
  outFields: Array<readonly [string, CborValue]>,
): void {
  if (!plate_BLOCK_STYLE_ARCA_TYPES.has(arcaTypeId)) {
    return;
  }
  const isMedia = plate_MEDIA_ARCA_TYPES.has(arcaTypeId);
  const rawTextAlign = isMedia
    ? element.textAlign ?? element.text_align
    : element.textAlign ?? element.align ?? element.text_align;
  if (rawTextAlign !== undefined && rawTextAlign !== null && rawTextAlign !== "") {
    if (typeof rawTextAlign !== "string" || !plate_TEXT_ALIGN_VALUES.has(rawTextAlign)) {
      plate_invalidArgument(`Invalid text_align value '${String(rawTextAlign)}'`);
    }
    outFields.push(["text_align", Cbor.text(rawTextAlign)]);
  }

  const rawLineHeight = element.lineHeight ?? element.line_height;
  if (rawLineHeight !== undefined && rawLineHeight !== null && rawLineHeight !== "") {
    const normalized = plate_assertMaxUtf8Bytes(
      plate_normalizePositiveDecimal(rawLineHeight, "line_height"),
      16,
      "line_height",
    );
    outFields.push(["line_height", Cbor.text(normalized)]);
  }

  if (element.indent !== undefined && element.indent !== null) {
    if (
      typeof element.indent !== "number" ||
      !Number.isSafeInteger(element.indent) ||
      element.indent < 0 ||
      element.indent > 16
    ) {
      plate_invalidArgument(
        `indent must be an integer in 0..16, got ${String(element.indent)}`,
      );
    }
    outFields.push(["indent", Cbor.int(element.indent)]);
  }

  const rawTextIndent = element.textIndent ?? element.text_indent;
  if (rawTextIndent !== undefined && rawTextIndent !== null) {
    if (
      typeof rawTextIndent !== "number" ||
      !Number.isSafeInteger(rawTextIndent) ||
      rawTextIndent < -16 ||
      rawTextIndent > 16
    ) {
      plate_invalidArgument(
        `text_indent must be an integer in -16..16, got ${String(rawTextIndent)}`,
      );
    }
    outFields.push(["text_indent", Cbor.int(rawTextIndent)]);
  }
}

function plate_normalizePositiveDecimal(raw: unknown, label: string): string {
  return plate_normalizeDecimalString(raw, {
    allowZero: false,
    allowNegative: false,
    stripPx: true,
    label,
  });
}

function plate_appendListFields(
  arcaTypeId: string,
  element: PlateElement,
  outFields: Array<readonly [string, CborValue]>,
  forceTask?: boolean,
): void {
  if (!plate_LIST_CAPABLE_ARCA_TYPES.has(arcaTypeId)) {
    return;
  }

  const rawListType =
    forceTask === true
      ? "task"
      : typeof element.listType === "string"
        ? element.listType
        : typeof element.list_type === "string"
          ? element.list_type
          : undefined;
  const rawStyleType =
    typeof element.listStyleType === "string"
      ? element.listStyleType
      : typeof element.listStyle === "string"
        ? element.listStyle
        : typeof element.list_style === "string"
          ? element.list_style
          : undefined;

  let listType: string | undefined;
  let listStyle: string | undefined;

  if (rawListType !== undefined && rawListType.length > 0) {
    if (
      rawListType !== "bulleted" &&
      rawListType !== "numbered" &&
      rawListType !== "task"
    ) {
      plate_invalidArgument(`Invalid list_type '${rawListType}'`);
    }
    listType = rawListType;
    if (
      rawStyleType !== undefined &&
      rawStyleType.length > 0 &&
      rawStyleType !== "disc" &&
      rawStyleType !== "decimal" &&
      rawStyleType !== "todo"
    ) {
      listStyle = rawStyleType;
    } else if (typeof element.listStyle === "string" && element.listStyle.length > 0) {
      listStyle = element.listStyle;
    }
  } else if (rawStyleType !== undefined && rawStyleType.length > 0) {
    if (rawStyleType === "disc") {
      listType = "bulleted";
    } else if (rawStyleType === "circle" || rawStyleType === "square") {
      listType = "bulleted";
      listStyle = rawStyleType;
    } else if (rawStyleType === "todo") {
      listType = "task";
    } else if (rawStyleType === "decimal") {
      listType = "numbered";
    } else {
      listType = "numbered";
      listStyle = rawStyleType;
    }
  }

  if (listType !== undefined) {
    outFields.push(["list_type", Cbor.text(listType)]);
  }
  if (listStyle !== undefined) {
    outFields.push([
      "list_style",
      Cbor.text(plate_assertMaxUtf8Bytes(listStyle, 64, "list_style")),
    ]);
  }

  const rawListId = element.listId ?? element.list_id;
  if (typeof rawListId === "string" && rawListId.length > 0) {
    outFields.push([
      "list_id",
      Cbor.text(plate_assertMaxUtf8Bytes(rawListId, 64, "list_id")),
    ]);
  }

  const rawListStart = element.listStart ?? element.list_start;
  if (rawListStart !== undefined && rawListStart !== null) {
    if (typeof rawListStart !== "number" || !Number.isSafeInteger(rawListStart)) {
      plate_invalidArgument("listStart must be a safe integer");
    }
    outFields.push(["list_start", Cbor.int(rawListStart)]);
  }

  const rawListRestart = element.listRestart ?? element.list_restart;
  if (rawListRestart !== undefined && rawListRestart !== null) {
    if (
      typeof rawListRestart !== "number" ||
      !Number.isSafeInteger(rawListRestart)
    ) {
      plate_invalidArgument("listRestart must be a safe integer");
    }
    outFields.push(["list_restart", Cbor.int(rawListRestart)]);
  }

  if (typeof element.checked === "boolean") {
    outFields.push(["checked", Cbor.bool(element.checked)]);
  }

  const rawListLevels = element.listLevels ?? element.list_levels;
  if (rawListLevels !== undefined && rawListLevels !== null) {
    if (!Array.isArray(rawListLevels)) {
      plate_invalidArgument("list_levels must be an array");
    }
    if (rawListLevels.length > 9) {
      plate_invalidArgument(
        `list_levels allows at most 9 items, got ${rawListLevels.length}`,
      );
    }
    const encodedLevels = rawListLevels.map((lvl) => {
      if (typeof lvl !== "object" || lvl === null || Array.isArray(lvl)) {
        plate_invalidArgument("list_levels entry must be an object");
      }
      const rec = lvl as Readonly<Record<string, unknown>>;
      const pairs: Array<readonly [CborValue, CborValue]> = [];
      if (rec.start !== undefined && rec.start !== null) {
        if (typeof rec.start !== "number" || !Number.isSafeInteger(rec.start)) {
          plate_invalidArgument("list_levels.start must be a safe integer");
        }
        pairs.push([Cbor.text("start"), Cbor.int(rec.start)]);
      }
      const restartAfter = rec.restart_after ?? rec.restartAfter;
      if (restartAfter !== undefined && restartAfter !== null) {
        if (
          typeof restartAfter !== "number" ||
          !Number.isSafeInteger(restartAfter)
        ) {
          plate_invalidArgument(
            "list_levels.restart_after must be a safe integer",
          );
        }
        pairs.push([Cbor.text("restart_after"), Cbor.int(restartAfter)]);
      }
      return Cbor.map(pairs);
    });
    outFields.push(["list_levels", Cbor.array(encodedLevels)]);
  }
}

function plate_encodeBlobRef(raw: unknown, label: string): CborValue {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    plate_invalidArgument(`${label} must be a blob reference record`);
  }
  const rec = raw as Readonly<Record<string, unknown>>;
  const rawSha = rec.sha256 ?? rec.sha256Hex;
  let shaBytes: Uint8Array;
  if (rawSha instanceof Uint8Array) {
    if (rawSha.byteLength !== 32) {
      plate_invalidArgument(`${label}.sha256 must be 32 bytes`);
    }
    shaBytes = rawSha;
  } else if (typeof rawSha === "string") {
    shaBytes = hexToFixedBytes(rawSha, 32, `${label}.sha256`);
  } else {
    plate_invalidArgument(`${label}.sha256 must be a 32-byte Uint8Array or 64-char hex string`);
  }

  const byteLength = rec.byte_length ?? rec.byteLength;
  if (typeof byteLength !== "number" || !Number.isSafeInteger(byteLength) || byteLength < 0) {
    plate_invalidArgument(`${label}.byte_length must be a non-negative safe integer`);
  }
  const mediaType = rec.media_type ?? rec.mediaType;
  if (typeof mediaType !== "string") {
    plate_invalidArgument(`${label}.media_type must be a string`);
  }
  plate_assertMaxUtf8Bytes(mediaType, 255, `${label}.media_type`);

  const externalUrl = rec.external_url ?? rec.externalUrl;

  const entries: Array<readonly [CborValue, CborValue]> = [
    [Cbor.text("sha256"), Cbor.bytes(shaBytes)],
    [Cbor.text("byte_length"), Cbor.int(byteLength)],
    [Cbor.text("media_type"), Cbor.text(mediaType)],
  ];
  if (typeof externalUrl === "string" && externalUrl.length > 0) {
    entries.push([
      Cbor.text("external_url"),
      Cbor.text(
        plate_assertMaxUtf8Bytes(externalUrl, 2048, `${label}.external_url`),
      ),
    ]);
  }
  return Cbor.map(entries);
}

function plate_normalizeFlowChildren(
  children: readonly PlateDescendant[],
  wrapEmptyLeafIntoParagraph: boolean,
): PlateElement[] {
  const blocks: PlateElement[] = [];
  const inlineRun: PlateDescendant[] = [];

  const hasAnyElementChild = children.some(plate_isElement);

  const flushInlines = (): void => {
    if (inlineRun.length === 0) {
      return;
    }
    const isSingleEmptyLeaf =
      inlineRun.length === 1 &&
      !plate_isElement(inlineRun[0]!) &&
      inlineRun[0]!.text === "";
    if (!isSingleEmptyLeaf || (!hasAnyElementChild && wrapEmptyLeafIntoParagraph)) {
      blocks.push({ type: "p", children: [...inlineRun] });
    }
    inlineRun.length = 0;
  };

  for (const child of children) {
    if (!plate_isFlowBlockElement(child)) {
      inlineRun.push(child);
    } else {
      flushInlines();
      blocks.push(child);
    }
  }
  flushInlines();

  return flattenClassicPlateLists(blocks);
}

// ---------------------------------------------------------------------------------------------
// Upfront Whole-Tree Planner & Bounded Transaction Executor
// ---------------------------------------------------------------------------------------------

interface plate_PendingMapFieldWrite {
  readonly field: string;
  readonly key: string;
  readonly value: CborValue;
}

type plate_PlannedPlacement =
  | { readonly kind: "root"; readonly target: PlacementTarget }
  | {
      readonly kind: "staticSlot";
      readonly parent: plate_PlannedNode;
      readonly slot: string;
    }
  | {
      readonly kind: "tableCell";
      readonly rowNode: plate_PlannedNode;
      readonly colNode: plate_PlannedNode;
    };

interface plate_PlannedNode {
  readonly typeId: string;
  readonly schemaVersion: number;
  readonly initialFields: ReadonlyArray<readonly [string, CborValue]>;
  readonly placement: plate_PlannedPlacement;
  readonly ownedTextPlan: {
    readonly field: string;
    readonly payload: plate_PlannedTextPayload;
  } | null;
  readonly mapWrites: readonly plate_PendingMapFieldWrite[];
  readonly tableRowAttrWrites: ReadonlyArray<{
    readonly colNode: plate_PlannedNode;
    readonly cellAttributes: CborValue;
  }>;
  childNodes: readonly plate_PlannedNode[];
  componentIdHex?: string;
  ownedTextIdHex?: string;
}

interface plate_PlannedTree {
  readonly allWaves: readonly (readonly plate_PlannedNode[])[];
  readonly missingManifestCborList: readonly CborValue[];
}

function plate_isSummaryAllowedBlock(node: unknown): node is PlateElement {
  if (typeof node !== "object" || node === null) {
    return false;
  }
  const candidate = node as PlateDescendant;
  return (
    plate_isElement(candidate) &&
    (candidate.type === "p" ||
      candidate.type === "paragraph" ||
      candidate.type === "heading" ||
      /^h[1-6]$/.test(candidate.type))
  );
}

function plate_isValidDescendant(node: unknown): node is PlateDescendant {
  if (typeof node !== "object" || node === null || Array.isArray(node)) {
    return false;
  }
  return (
    plate_isElement(node as PlateDescendant) ||
    typeof (node as { readonly text?: unknown }).text === "string"
  );
}

function plate_buildCellAttributesCbor(cell: PlateElement): CborValue | null {
  const pairs: Array<readonly [CborValue, CborValue]> = [];
  if (cell.type === "th" || cell.header === true) {
    pairs.push([Cbor.text("header"), Cbor.bool(true)]);
  }
  const bg =
    typeof cell.background === "string" && cell.background.length > 0
      ? cell.background
      : typeof cell.backgroundColor === "string" && cell.backgroundColor.length > 0
        ? cell.backgroundColor
        : undefined;
  if (bg !== undefined) {
    pairs.push([
      Cbor.text("background"),
      Cbor.text(
        plate_assertPrintableAscii(bg, 64, "table-row.cell_attributes.background"),
      ),
    ]);
  }
  const colSpan = cell.colSpan ?? cell.col_span;
  if (colSpan !== undefined && colSpan !== null) {
    if (
      typeof colSpan !== "number" ||
      !Number.isSafeInteger(colSpan) ||
      colSpan < 1 ||
      colSpan > 1024
    ) {
      plate_invalidArgument(
        `table cell col_span must be an integer in 1..1024, got ${String(colSpan)}`,
      );
    }
    if (colSpan > 1) {
      pairs.push([Cbor.text("col_span"), Cbor.int(colSpan)]);
    }
  }
  const rowSpan = cell.rowSpan ?? cell.row_span;
  if (rowSpan !== undefined && rowSpan !== null) {
    if (
      typeof rowSpan !== "number" ||
      !Number.isSafeInteger(rowSpan) ||
      rowSpan < 1 ||
      rowSpan > 1024
    ) {
      plate_invalidArgument(
        `table cell row_span must be an integer in 1..1024, got ${String(rowSpan)}`,
      );
    }
    if (rowSpan > 1) {
      pairs.push([Cbor.text("row_span"), Cbor.int(rowSpan)]);
    }
  }
  if (
    typeof cell.borders === "object" &&
    cell.borders !== null &&
    !Array.isArray(cell.borders)
  ) {
    const borderRec = cell.borders as Readonly<Record<string, PlateJsonValue | undefined>>;
    const borderPairs: Array<readonly [CborValue, CborValue]> = [];
    for (const side of ["top", "right", "bottom", "left"] as const) {
      const sideVal = borderRec[side];
      if (sideVal !== undefined) {
        borderPairs.push([Cbor.text(side), manifestJsonToCborValue(sideVal)]);
      }
    }
    if (borderPairs.length > 0) {
      pairs.push([Cbor.text("borders"), Cbor.map(borderPairs)]);
    }
  }
  return pairs.length > 0 ? Cbor.map(pairs) : null;
}

function plate_planTableColumn(
  rawWidth: unknown,
  tableNode: plate_PlannedNode,
): plate_PlannedNode {
  const initialFields: Array<readonly [string, CborValue]> = [];
  if (rawWidth !== undefined && rawWidth !== null && rawWidth !== "") {
    initialFields.push([
      "width",
      Cbor.text(
        plate_normalizeDecimalString(rawWidth, {
          allowZero: true,
          allowNegative: false,
          stripPx: true,
          label: "table-column.width",
        }),
      ),
    ]);
  }
  return {
    typeId: "core.table-column",
    schemaVersion: 1,
    initialFields,
    placement: { kind: "staticSlot", parent: tableNode, slot: "columns" },
    ownedTextPlan: null,
    mapWrites: [],
    tableRowAttrWrites: [],
    childNodes: [],
  };
}

function plate_planColumnElement(
  element: PlateElement,
  colGroupNode: plate_PlannedNode,
  customByPlateType: ReadonlyMap<string, CustomPlateBlockAdapter>,
  onAdapterUsed: (adapter: CustomPlateBlockAdapter) => void,
  slot = "columns",
): plate_PlannedNode {
  const initialFields: Array<readonly [string, CborValue]> = [];
  if (element.width !== undefined && element.width !== null && element.width !== "") {
    initialFields.push([
      "width",
      Cbor.text(plate_normalizeDecimalPercent(element.width, "column.width")),
    ]);
  }
  const colNode: plate_PlannedNode = {
    typeId: "core.column",
    schemaVersion: 1,
    initialFields,
    placement: { kind: "staticSlot", parent: colGroupNode, slot },
    ownedTextPlan: null,
    mapWrites: [],
    tableRowAttrWrites: [],
    childNodes: [],
  };
  const contentBlocks = plate_normalizeFlowChildren(element.children, true);
  colNode.childNodes = contentBlocks.map((childEl) =>
    plate_planFlowElement(
      childEl,
      { kind: "staticSlot", parent: colNode, slot: "content" },
      customByPlateType,
      onAdapterUsed,
    ),
  );
  return colNode;
}

function plate_planTableRowElement(
  trElement: PlateElement,
  cellElements: readonly PlateElement[],
  tableNode: plate_PlannedNode,
  colNodes: readonly plate_PlannedNode[],
  customByPlateType: ReadonlyMap<string, CustomPlateBlockAdapter>,
  onAdapterUsed: (adapter: CustomPlateBlockAdapter) => void,
): plate_PlannedNode {
  const initialFields: Array<readonly [string, CborValue]> = [];
  const rawHeight = trElement.size ?? trElement.height;
  if (
    rawHeight !== undefined &&
    rawHeight !== null &&
    rawHeight !== "" &&
    rawHeight !== 0 &&
    rawHeight !== "0"
  ) {
    initialFields.push([
      "height",
      Cbor.text(plate_normalizePositiveDecimal(rawHeight, "table-row.height")),
    ]);
  }

  const attrWrites: Array<{
    readonly colNode: plate_PlannedNode;
    readonly cellAttributes: CborValue;
  }> = [];

  const rowNode: plate_PlannedNode = {
    typeId: "core.table-row",
    schemaVersion: 1,
    initialFields,
    placement: { kind: "staticSlot", parent: tableNode, slot: "rows" },
    ownedTextPlan: null,
    mapWrites: [],
    tableRowAttrWrites: attrWrites,
    childNodes: [],
  };

  const rowChildren: plate_PlannedNode[] = [];
  cellElements.forEach((cell, colIndex) => {
    const colNode = colNodes[colIndex]!;
    const cellAttributes = plate_buildCellAttributesCbor(cell);
    if (cellAttributes !== null) {
      attrWrites.push({ colNode, cellAttributes });
    }
    const normalizedCellBlocks = plate_normalizeFlowChildren(cell.children, true);
    for (const childEl of normalizedCellBlocks) {
      rowChildren.push(
        plate_planFlowElement(
          childEl,
          { kind: "tableCell", rowNode, colNode },
          customByPlateType,
          onAdapterUsed,
        ),
      );
    }
  });

  rowNode.childNodes = rowChildren;
  return rowNode;
}

function plate_planFlowElement(
  element: PlateElement,
  placement: plate_PlannedPlacement,
  customByPlateType: ReadonlyMap<string, CustomPlateBlockAdapter>,
  onAdapterUsed: (adapter: CustomPlateBlockAdapter) => void,
): plate_PlannedNode {
  if (!plate_isElement(element)) {
    plate_invalidArgument("Expected PlateElement block object");
  }
  if (element.type === "__arca_table_column") {
    plate_invalidArgument(
      `Unsupported Plate block type '${element.type}'`,
    );
  }
  if (element.type === "column") {
    plate_invalidArgument(
      "Plate 'column' element is only valid as a direct child of 'column_group'",
    );
  }
  if (element.type === "tr" || element.type === "table_row") {
    plate_invalidArgument(
      `Plate '${element.type}' element is only valid as a direct child of 'table'`,
    );
  }
  if (
    element.type === "td" ||
    element.type === "th" ||
    element.type === "table_cell"
  ) {
    plate_invalidArgument(
      `Plate '${element.type}' element is only valid as a direct child of 'tr'`,
    );
  }

  const customAdapter = customByPlateType.get(element.type);
  if (customAdapter !== undefined) {
    onAdapterUsed(customAdapter);
    const plan = customAdapter.toArca(element);
    const ownedTextPlan = plan.ownedTextField
      ? {
          field: plan.ownedTextField.field,
          payload:
            plan.ownedTextField.policy === "plain"
              ? plate_planPlainText(
                  plate_extractPlainText(plan.ownedTextField.inlineNodes),
                )
              : plate_planRichText(plan.ownedTextField.inlineNodes),
        }
      : null;
    const customNode: plate_PlannedNode = {
      typeId: plan.typeId,
      schemaVersion: plan.schemaVersion ?? customAdapter.schemaVersion ?? 1,
      initialFields: plan.initialFields ?? [],
      placement,
      ownedTextPlan,
      mapWrites: [],
      tableRowAttrWrites: [],
      childNodes: [],
    };
    if (plan.slotChildren) {
      const slotPlannedChildren: plate_PlannedNode[] = [];
      for (const [slotName, slotEls] of Object.entries(plan.slotChildren)) {
        const normalizedSlot = flattenClassicPlateLists(slotEls);
        for (const childEl of normalizedSlot) {
          if (childEl.type === "column" && !customByPlateType.has("column")) {
            slotPlannedChildren.push(
              plate_planColumnElement(
                childEl,
                customNode,
                customByPlateType,
                onAdapterUsed,
                slotName,
              ),
            );
          } else {
            slotPlannedChildren.push(
              plate_planFlowElement(
                childEl,
                { kind: "staticSlot", parent: customNode, slot: slotName },
                customByPlateType,
                onAdapterUsed,
              ),
            );
          }
        }
      }
      customNode.childNodes = slotPlannedChildren;
    }
    return customNode;
  }

  switch (element.type) {
    case "p":
    case "paragraph":
    case "action_item":
    case "todo_li": {
      const initialFields: Array<readonly [string, CborValue]> = [];
      plate_appendBlockStyleFields("core.paragraph", element, initialFields);
      plate_appendListFields(
        "core.paragraph",
        element,
        initialFields,
        element.type === "action_item" || element.type === "todo_li",
      );
      return {
        typeId: "core.paragraph",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: {
          field: "text",
          payload: plate_planRichText(element.children),
        },
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
    }

    case "h1":
    case "h2":
    case "h3":
    case "h4":
    case "h5":
    case "h6":
    case "heading": {
      let level: number;
      if (element.type === "heading") {
        if (element.level === undefined) {
          level = 1;
        } else if (
          typeof element.level === "number" &&
          Number.isSafeInteger(element.level) &&
          element.level >= 1 &&
          element.level <= 6
        ) {
          level = element.level;
        } else {
          plate_invalidArgument(
            `Heading level must be an integer in 1..6, got ${String(element.level)}`,
          );
        }
      } else {
        level = Number.parseInt(element.type.slice(1), 10);
      }
      const initialFields: Array<readonly [string, CborValue]> = [
        ["level", Cbor.int(level)],
      ];
      plate_appendBlockStyleFields("core.heading", element, initialFields);
      plate_appendListFields("core.heading", element, initialFields);
      return {
        typeId: "core.heading",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: {
          field: "text",
          payload: plate_planRichText(element.children),
        },
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
    }

    case "blockquote": {
      const initialFields: Array<readonly [string, CborValue]> = [];
      plate_appendBlockStyleFields("core.blockquote", element, initialFields);
      plate_appendListFields("core.blockquote", element, initialFields);
      const bqNode: plate_PlannedNode = {
        typeId: "core.blockquote",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
      const contentChildren = plate_normalizeFlowChildren(element.children, true);
      bqNode.childNodes = contentChildren.map((childEl) =>
        plate_planFlowElement(
          childEl,
          { kind: "staticSlot", parent: bqNode, slot: "content" },
          customByPlateType,
          onAdapterUsed,
        ),
      );
      return bqNode;
    }

    case "callout": {
      const initialFields: Array<readonly [string, CborValue]> = [];
      if (typeof element.variant === "string" && element.variant.length > 0) {
        initialFields.push([
          "variant",
          Cbor.text(
            plate_assertMaxUtf8Bytes(element.variant, 64, "callout.variant"),
          ),
        ]);
      }
      if (typeof element.icon === "string" && element.icon.length > 0) {
        initialFields.push([
          "icon",
          Cbor.text(plate_assertMaxUtf8Bytes(element.icon, 64, "callout.icon")),
        ]);
      }
      const bg = element.backgroundColor ?? element.background_color;
      if (typeof bg === "string" && bg.length > 0) {
        initialFields.push([
          "background_color",
          Cbor.text(
            plate_assertPrintableAscii(bg, 64, "callout.background_color"),
          ),
        ]);
      }
      const calloutNode: plate_PlannedNode = {
        typeId: "core.callout",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
      const contentChildren = plate_normalizeFlowChildren(element.children, true);
      calloutNode.childNodes = contentChildren.map((childEl) =>
        plate_planFlowElement(
          childEl,
          { kind: "staticSlot", parent: calloutNode, slot: "content" },
          customByPlateType,
          onAdapterUsed,
        ),
      );
      return calloutNode;
    }

    case "code_block":
    case "code-block": {
      const initialFields: Array<readonly [string, CborValue]> = [];
      const lang = element.lang ?? element.language;
      if (typeof lang === "string" && lang.length > 0) {
        initialFields.push([
          "language",
          Cbor.text(
            plate_assertMaxUtf8Bytes(lang, 64, "code-block.language"),
          ),
        ]);
      }
      plate_appendBlockStyleFields("core.code-block", element, initialFields);

      for (const c of element.children) {
        if (
          plate_isElement(c) &&
          c.type !== "code_line" &&
          c.type !== "code-line"
        ) {
          plate_invalidArgument(
            `code_block child element must be 'code_line', got '${c.type}'`,
          );
        }
      }

      let codeString: string;
      const codeLines = element.children.filter(
        (c): c is PlateElement =>
          plate_isElement(c) &&
          (c.type === "code_line" || c.type === "code-line"),
      );
      if (codeLines.length > 0 && codeLines.length === element.children.length) {
        codeString = codeLines
          .map((line) => plate_extractPlainText(line.children))
          .join("\n");
      } else {
        codeString = plate_extractPlainText(element.children);
      }

      return {
        typeId: "core.code-block",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: {
          field: "code",
          payload: plate_planPlainText(codeString),
        },
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
    }

    case "hr":
    case "divider":
      return {
        typeId: "core.horizontal-rule",
        schemaVersion: 1,
        initialFields: [],
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };

    case "toggle":
    case "details": {
      const initialFields: Array<readonly [string, CborValue]> = [];
      plate_appendBlockStyleFields("core.details", element, initialFields);

      const summaryBlocks: PlateElement[] = [];
      let contentSource: readonly PlateDescendant[] = element.children;

      if (element.summary !== undefined && element.summary !== null) {
        if (typeof element.summary === "string") {
          summaryBlocks.push({
            type: "p",
            children: [{ text: element.summary }],
          });
        } else if (Array.isArray(element.summary)) {
          if (element.summary.length > 0) {
            for (const sumItem of element.summary) {
              if (!plate_isValidDescendant(sumItem)) {
                plate_invalidArgument(
                  "core.details@1 summary array items must be Plate elements or text leaves",
                );
              }
            }
            const summaryItems = element.summary as readonly PlateDescendant[];
            const allInline = summaryItems.every(
              (item) => !plate_isFlowBlockElement(item),
            );
            if (allInline) {
              summaryBlocks.push({
                type: "p",
                children: summaryItems,
              });
            } else if (
              summaryItems.length === 1 &&
              plate_isSummaryAllowedBlock(summaryItems[0])
            ) {
              summaryBlocks.push(summaryItems[0]);
            } else {
              plate_invalidArgument(
                "core.details@1 summary slot accepts at most 1 paragraph or heading block",
              );
            }
          }
        } else if (plate_isSummaryAllowedBlock(element.summary)) {
          summaryBlocks.push(element.summary);
        } else {
          plate_invalidArgument(
            "core.details@1 summary must be a string, inline array, or single paragraph/heading block",
          );
        }
      } else if (element.children.length > 0) {
        const first = element.children[0]!;
        if (plate_isElement(first)) {
          if (
            first.type === "summary" ||
            first.type === "details_summary" ||
            first.type === "toggle_summary"
          ) {
            let summaryHeadingLevel: number | null = null;
            if (first.level !== undefined) {
              if (
                typeof first.level === "number" &&
                Number.isSafeInteger(first.level) &&
                first.level >= 1 &&
                first.level <= 6
              ) {
                summaryHeadingLevel = first.level;
              } else {
                plate_invalidArgument(
                  `details summary heading level must be 1..6, got ${String(first.level)}`,
                );
              }
            }
            summaryBlocks.push({
              type: summaryHeadingLevel !== null ? `h${summaryHeadingLevel}` : "p",
              children: first.children,
            });
            contentSource = element.children.slice(1);
          } else if (plate_isSummaryAllowedBlock(first)) {
            summaryBlocks.push(first);
            contentSource = element.children.slice(1);
          }
        } else {
          summaryBlocks.push({
            type: "p",
            children: element.children,
          });
          contentSource = [];
        }
      }

      const detailsNode: plate_PlannedNode = {
        typeId: "core.details",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };

      const plannedChildren: plate_PlannedNode[] = [];
      if (summaryBlocks.length > 0) {
        const plannedSummary = plate_planFlowElement(
          summaryBlocks[0]!,
          { kind: "staticSlot", parent: detailsNode, slot: "summary" },
          customByPlateType,
          onAdapterUsed,
        );
        if (
          plannedSummary.typeId !== "core.paragraph" &&
          plannedSummary.typeId !== "core.heading"
        ) {
          plate_invalidArgument(
            `core.details@1 summary slot only admits core.paragraph@1 or core.heading@1, got '${plannedSummary.typeId}'`,
          );
        }
        plannedChildren.push(plannedSummary);
      }

      const contentBlocks = plate_normalizeFlowChildren(contentSource, false);
      for (const childEl of contentBlocks) {
        plannedChildren.push(
          plate_planFlowElement(
            childEl,
            { kind: "staticSlot", parent: detailsNode, slot: "content" },
            customByPlateType,
            onAdapterUsed,
          ),
        );
      }
      detailsNode.childNodes = plannedChildren;
      return detailsNode;
    }

    case "column_group":
    case "column-group": {
      const nonEmptyChildren = element.children.filter(
        (c) => !plate_isIgnorableEmptyTextLeaf(c),
      );
      for (const child of nonEmptyChildren) {
        if (!plate_isElement(child) || child.type !== "column") {
          plate_invalidArgument(
            "core.column-group@1 children must all be 'column' elements",
          );
        }
      }
      if (nonEmptyChildren.length > 5) {
        plate_invalidArgument(
          `core.column-group@1 allows at most 5 columns, got ${nonEmptyChildren.length}`,
        );
      }
      const columns = nonEmptyChildren as readonly PlateElement[];
      const colGroupNode: plate_PlannedNode = {
        typeId: "core.column-group",
        schemaVersion: 1,
        initialFields: [],
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
      colGroupNode.childNodes = columns.map((colEl) =>
        plate_planColumnElement(
          colEl,
          colGroupNode,
          customByPlateType,
          onAdapterUsed,
        ),
      );
      return colGroupNode;
    }

    case "table": {
      const initialFields: Array<readonly [string, CborValue]> = [];
      const rawMarginLeft = element.marginLeft ?? element.margin_left;
      if (
        rawMarginLeft !== undefined &&
        rawMarginLeft !== null &&
        rawMarginLeft !== ""
      ) {
        initialFields.push([
          "margin_left",
          Cbor.text(
            plate_normalizeDecimalString(rawMarginLeft, {
              allowZero: true,
              allowNegative: false,
              stripPx: true,
              label: "table.margin_left",
            }),
          ),
        ]);
      }

      if (element.colSizes !== undefined && !Array.isArray(element.colSizes)) {
        plate_invalidArgument("table.colSizes must be an array when provided");
      }
      const rawColSizes = Array.isArray(element.colSizes)
        ? element.colSizes
        : [];

      const nonEmptyTableChildren = element.children.filter(
        (c) => !plate_isIgnorableEmptyTextLeaf(c),
      );
      for (const child of nonEmptyTableChildren) {
        if (
          !plate_isElement(child) ||
          (child.type !== "tr" && child.type !== "table_row")
        ) {
          plate_invalidArgument(
            "core.table@1 children must all be 'tr' or 'table_row' elements",
          );
        }
      }
      const trElements = nonEmptyTableChildren as readonly PlateElement[];

      let maxCols = rawColSizes.length;
      const validatedRowCells: Array<{
        readonly tr: PlateElement;
        readonly cells: readonly PlateElement[];
      }> = [];

      for (const tr of trElements) {
        const nonEmptyRowChildren = tr.children.filter(
          (c) => !plate_isIgnorableEmptyTextLeaf(c),
        );
        for (const cell of nonEmptyRowChildren) {
          if (
            !plate_isElement(cell) ||
            (cell.type !== "td" &&
              cell.type !== "th" &&
              cell.type !== "table_cell")
          ) {
            plate_invalidArgument(
              "core.table-row@1 children must all be 'td', 'th', or 'table_cell' elements",
            );
          }
        }
        const cells = nonEmptyRowChildren as readonly PlateElement[];
        if (cells.length > maxCols) {
          maxCols = cells.length;
        }
        validatedRowCells.push({ tr, cells });
      }

      if (maxCols > 256) {
        plate_invalidArgument(
          `core.table@1 allows at most 256 columns, got ${maxCols}`,
        );
      }

      const tableNode: plate_PlannedNode = {
        typeId: "core.table",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };

      const colNodes: plate_PlannedNode[] = [];
      for (let colIdx = 0; colIdx < maxCols; colIdx += 1) {
        colNodes.push(plate_planTableColumn(rawColSizes[colIdx], tableNode));
      }

      const rowNodes: plate_PlannedNode[] = validatedRowCells.map(
        ({ tr, cells }) =>
          plate_planTableRowElement(
            tr,
            cells,
            tableNode,
            colNodes,
            customByPlateType,
            onAdapterUsed,
          ),
      );

      tableNode.childNodes = [...colNodes, ...rowNodes];
      return tableNode;
    }

    case "img":
    case "image":
    case "video":
    case "audio":
    case "file":
    case "media_embed":
    case "embed": {
      const arcaTypeId =
        element.type === "img" || element.type === "image"
          ? "core.image"
          : element.type === "media_embed" || element.type === "embed"
            ? "core.media-embed"
            : `core.${element.type}`;

      const initialFields: Array<readonly [string, CborValue]> = [];
      if (typeof element.url === "string" && element.url.length > 0) {
        initialFields.push([
          "url",
          Cbor.text(
            plate_assertMaxUtf8Bytes(element.url, 2048, `${arcaTypeId}.url`),
          ),
        ]);
      } else if (arcaTypeId === "core.media-embed") {
        plate_invalidArgument("core.media-embed@1 requires a non-empty 'url'");
      }

      if (
        arcaTypeId !== "core.audio" &&
        element.width !== undefined &&
        element.width !== null &&
        element.width !== ""
      ) {
        initialFields.push([
          "width",
          Cbor.text(
            plate_normalizeDecimalString(element.width, {
              allowZero: true,
              allowNegative: false,
              stripPx: true,
              label: `${arcaTypeId}.width`,
            }),
          ),
        ]);
      }

      if (typeof element.align === "string" && element.align.length > 0) {
        if (!plate_MEDIA_ALIGN_VALUES.has(element.align)) {
          plate_invalidArgument(
            `Media align must be 'left', 'center', or 'right', got '${element.align}'`,
          );
        }
        initialFields.push(["align", Cbor.text(element.align)]);
      }

      if (typeof element.provider === "string" && element.provider.length > 0) {
        initialFields.push([
          "provider",
          Cbor.text(
            plate_assertMaxUtf8Bytes(
              element.provider,
              64,
              `${arcaTypeId}.provider`,
            ),
          ),
        ]);
      }

      const sourceUrl = element.sourceUrl ?? element.source_url;
      if (typeof sourceUrl === "string" && sourceUrl.length > 0) {
        initialFields.push([
          "source_url",
          Cbor.text(
            plate_assertMaxUtf8Bytes(
              sourceUrl,
              2048,
              `${arcaTypeId}.source_url`,
            ),
          ),
        ]);
      }

      if (arcaTypeId === "core.media-embed") {
        const sourceKind = element.sourceKind ?? element.source_kind;
        if (typeof sourceKind === "string" && sourceKind.length > 0) {
          if (!plate_MEDIA_EMBED_SOURCE_KINDS.has(sourceKind)) {
            plate_invalidArgument(
              `core.media-embed@1 source_kind must be 'allowlisted_snippet', 'iframe', or 'url', got '${sourceKind}'`,
            );
          }
          initialFields.push(["source_kind", Cbor.text(sourceKind)]);
        }
      }

      if (arcaTypeId === "core.file") {
        if (typeof element.name === "string" && element.name.length > 0) {
          initialFields.push([
            "name",
            Cbor.text(
              plate_assertMaxUtf8Bytes(element.name, 255, "core.file.name"),
            ),
          ]);
        }
      }

      if (
        arcaTypeId !== "core.media-embed" &&
        element.blob !== undefined &&
        element.blob !== null
      ) {
        initialFields.push(["blob", plate_encodeBlobRef(element.blob, `${arcaTypeId}.blob`)]);
      }

      plate_appendBlockStyleFields(arcaTypeId, element, initialFields);

      let captionNodes: readonly PlateDescendant[] = [];
      if (typeof element.caption === "string") {
        captionNodes = [{ text: element.caption }];
      } else if (Array.isArray(element.caption)) {
        captionNodes = element.caption as readonly PlateDescendant[];
      }

      return {
        typeId: arcaTypeId,
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: {
          field: "caption",
          payload: plate_planRichText(captionNodes),
        },
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
    }

    case "equation": {
      const tex =
        typeof element.texExpression === "string"
          ? element.texExpression
          : typeof element.tex === "string"
            ? element.tex
            : typeof element.latex === "string"
              ? element.latex
              : plate_extractPlainText(element.children);
      return {
        typeId: "core.equation",
        schemaVersion: 1,
        initialFields: [],
        placement,
        ownedTextPlan: {
          field: "tex",
          payload: plate_planPlainText(tex),
        },
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
    }

    case "excalidraw": {
      const initialFields: Array<readonly [string, CborValue]> = [];
      const dataObj =
        typeof element.data === "object" &&
        element.data !== null &&
        !Array.isArray(element.data)
          ? (element.data as Readonly<Record<string, PlateJsonValue | undefined>>)
          : undefined;
      const rawAppState =
        element.appState ?? element.app_state ?? dataObj?.state;
      if (
        typeof rawAppState === "object" &&
        rawAppState !== null &&
        !Array.isArray(rawAppState)
      ) {
        initialFields.push([
          "app_state",
          plate_excalidrawJsonToCborValue(rawAppState as PlateJsonValue),
        ]);
      }

      const mapWrites: plate_PendingMapFieldWrite[] = [];
      const rawElements = element.elements ?? dataObj?.elements;
      if (Array.isArray(rawElements)) {
        for (const el of rawElements) {
          if (typeof el !== "object" || el === null || Array.isArray(el)) {
            plate_invalidArgument("Excalidraw element must be an object");
          }
          const rec = el as Readonly<Record<string, PlateJsonValue | undefined>>;
          const elId = rec.id;
          if (typeof elId !== "string" || elId.length === 0) {
            plate_invalidArgument("Excalidraw element requires string 'id'");
          }
          plate_assertMaxUtf8Bytes(elId, 512, "excalidraw.elements key");
          if (typeof rec.type !== "string" || typeof rec.index !== "string") {
            plate_invalidArgument(
              "Excalidraw element requires string 'type' and string 'index'",
            );
          }
          mapWrites.push({
            field: "elements",
            key: elId,
            value: plate_excalidrawJsonToCborValue(rec as PlateJsonValue),
          });
        }
      } else if (typeof rawElements === "object" && rawElements !== null) {
        for (const [elKey, elVal] of Object.entries(rawElements)) {
          if (elVal === undefined) {
            continue;
          }
          if (elKey.length === 0) {
            plate_invalidArgument("excalidraw.elements key must be non-empty");
          }
          plate_assertMaxUtf8Bytes(elKey, 512, "excalidraw.elements key");
          if (typeof elVal !== "object" || elVal === null || Array.isArray(elVal)) {
            plate_invalidArgument("Excalidraw element must be an object");
          }
          const rec = elVal as Readonly<Record<string, PlateJsonValue | undefined>>;
          if (
            typeof rec.id !== "string" ||
            typeof rec.type !== "string" ||
            typeof rec.index !== "string"
          ) {
            plate_invalidArgument(
              "Excalidraw element requires string 'id', 'type', and 'index'",
            );
          }
          mapWrites.push({
            field: "elements",
            key: elKey,
            value: plate_excalidrawJsonToCborValue(elVal as PlateJsonValue),
          });
        }
      }

      const rawFiles = element.files ?? dataObj?.files;
      if (
        typeof rawFiles === "object" &&
        rawFiles !== null &&
        !Array.isArray(rawFiles)
      ) {
        for (const [fileKey, fileVal] of Object.entries(rawFiles)) {
          if (fileVal === undefined) {
            continue;
          }
          if (fileKey.length === 0) {
            plate_invalidArgument("excalidraw.files key must be non-empty");
          }
          plate_assertMaxUtf8Bytes(fileKey, 512, "excalidraw.files key");
          mapWrites.push({
            field: "files",
            key: fileKey,
            value: plate_encodeBlobRef(fileVal, `excalidraw.files[${fileKey}]`),
          });
        }
      }

      return {
        typeId: "core.excalidraw",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: null,
        mapWrites,
        tableRowAttrWrites: [],
        childNodes: [],
      };
    }

    case "toc": {
      const initialFields: Array<[string, CborValue]> = [];
      if (typeof element.color === "string" && element.color.length > 0) {
        initialFields.push([
          "color",
          Cbor.text(plate_assertPrintableAscii(element.color, 64, "toc.color")),
        ]);
      }
      return {
        typeId: "core.toc",
        schemaVersion: 1,
        initialFields,
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
    }

    case "footnote_definition":
    case "footnote": {
      const identifier =
        typeof element.identifier === "string" ? element.identifier : "";
      if (identifier.length === 0) {
        plate_invalidArgument(
          "core.footnote-definition@1 requires non-empty 'identifier'",
        );
      }
      plate_assertAsciiToken(
        identifier,
        "core.footnote-definition.identifier",
      );
      const fnNode: plate_PlannedNode = {
        typeId: "core.footnote-definition",
        schemaVersion: 1,
        initialFields: [["identifier", Cbor.text(identifier)]],
        placement,
        ownedTextPlan: null,
        mapWrites: [],
        tableRowAttrWrites: [],
        childNodes: [],
      };
      const contentBlocks = plate_normalizeFlowChildren(element.children, true);
      fnNode.childNodes = contentBlocks.map((childEl) =>
        plate_planFlowElement(
          childEl,
          { kind: "staticSlot", parent: fnNode, slot: "content" },
          customByPlateType,
          onAdapterUsed,
        ),
      );
      return fnNode;
    }

    default:
      plate_invalidArgument(`Unsupported Plate block type '${element.type}'`);
  }
}

function plate_planTree(
  rootElements: readonly PlateElement[],
  rootTarget: PlacementTarget,
  customByPlateType: ReadonlyMap<string, CustomPlateBlockAdapter>,
  existingRegistryKeys: readonly RegistryKey[],
): plate_PlannedTree {
  const visitedManifestKeys = new Set<string>();
  const usedAdapters: CustomPlateBlockAdapter[] = [];

  const onAdapterUsed = (adapter: CustomPlateBlockAdapter): void => {
    const schemaVersion = adapter.schemaVersion ?? 1;
    const key = `${adapter.arcaTypeId}@${schemaVersion}`;
    if (!visitedManifestKeys.has(key)) {
      visitedManifestKeys.add(key);
      usedAdapters.push(adapter);
    }
  };

  const normalizedRootNodes = flattenClassicPlateLists(rootElements);
  if (normalizedRootNodes.length === 0) {
    return { allWaves: [], missingManifestCborList: [] };
  }

  const wave0: plate_PlannedNode[] = normalizedRootNodes.map((el) =>
    plate_planFlowElement(
      el,
      { kind: "root", target: rootTarget },
      customByPlateType,
      onAdapterUsed,
    ),
  );

  const missingManifestCborList: CborValue[] = [];
  for (const adapter of usedAdapters) {
    if (!adapter.manifest) {
      continue;
    }
    const ver = adapter.schemaVersion ?? 1;
    const alreadyRegistered = existingRegistryKeys.some(
      (k) => k.typeId === adapter.arcaTypeId && k.schemaVersion === ver,
    );
    if (!alreadyRegistered) {
      missingManifestCborList.push(manifestJsonToCborValue(adapter.manifest));
    }
  }

  const allWaves: plate_PlannedNode[][] = [];
  let currentWave: plate_PlannedNode[] = wave0;
  while (currentWave.length > 0) {
    allWaves.push(currentWave);
    const nextWave: plate_PlannedNode[] = [];
    for (const node of currentWave) {
      for (const child of node.childNodes) {
        nextWave.push(child);
      }
    }
    currentWave = nextWave;
  }

  return { allWaves, missingManifestCborList };
}

function plate_resolvePlannedPlacement(
  placement: plate_PlannedPlacement,
): PlacementTarget {
  switch (placement.kind) {
    case "root":
      return placement.target;
    case "staticSlot":
      return {
        kind: "slot",
        parentIdHex: placement.parent.componentIdHex!,
        slot: placement.slot,
      };
    case "tableCell":
      return {
        kind: "slot",
        parentIdHex: placement.rowNode.componentIdHex!,
        slot: `cell:${placement.colNode.componentIdHex!}`,
      };
  }
}

/**
 * Imports a Plate.js v53 document into an `ArcaThinClient` room using upfront whole-tree planning,
 * level-batched component creation, and bounded transactions (`maxStepsPerTransaction = 128` by default),
 * never fabricating any `ComponentId` or `TextId`.
 */
export async function importPlateDocumentToThinClient(
  client: ArcaThinClient,
  nodes: readonly PlateElement[],
  options?: PlateImportOptions,
): Promise<PlateImportResult> {
  const maxSteps =
    options?.maxStepsPerTransaction ?? plate_DEFAULT_MAX_STEPS_PER_TX;
  if (!Number.isSafeInteger(maxSteps) || maxSteps < 1) {
    plate_invalidArgument(
      `maxStepsPerTransaction must be a positive safe integer, got ${String(
        maxSteps,
      )}`,
    );
  }
  if (!Array.isArray(nodes)) {
    plate_invalidArgument("Plate document nodes must be an array");
  }
  for (const node of nodes) {
    if (!plate_isElement(node)) {
      plate_invalidArgument(
        "Top-level Plate document nodes must be PlateElement objects",
      );
    }
  }

  const rootTarget: PlacementTarget = options?.target ?? { kind: "scopeRoot" };
  const cmdOptions: ArcaThinCommandOptions = {
    undoable: options?.undoable ?? false,
    undoGroup: options?.undoGroup ?? null,
  };

  const customByPlateType = new Map<string, CustomPlateBlockAdapter>();
  for (const adapter of options?.customBlocks ?? []) {
    customByPlateType.set(adapter.plateType, adapter);
  }

  let registryKeys: readonly RegistryKey[] = client.getSnapshot().registryKeys;

  // 0. Pure upfront whole-tree planning & validation before any network write.
  const { allWaves, missingManifestCborList } = plate_planTree(
    nodes,
    rootTarget,
    customByPlateType,
    registryKeys,
  );
  if (allWaves.length === 0) {
    return {
      rootComponentIdsHex: [],
      transactionCount: 0,
      stateHashHex: client.getSnapshot().stateHashHex,
    };
  }

  let transactionCount = 0;
  let latestStateHashHex: string | null = client.getSnapshot().stateHashHex;

  // 1. Append missing custom block manifests via operation 131 when needed.
  if (missingManifestCborList.length > 0) {
    const appendOutcome = await client.executeStep(
      {
        kind: "appendRegistryDefinitions",
        definitions: missingManifestCborList,
      },
      cmdOptions,
    );
    transactionCount += 1;
    latestStateHashHex = appendOutcome.stateHashHex;
    registryKeys = await client.readRegistryKeys();
  }

  // Read existing children at rootTarget so imported root blocks append cleanly at the end.
  const existingRootOrder = await client.readChildren(rootTarget);

  // 2. Breadth-first wave creation: Wave 0 -> Wave 1 -> Wave 2 ...
  for (const currentWave of allWaves) {
    for (let offset = 0; offset < currentWave.length; offset += maxSteps) {
      const chunk = currentWave.slice(offset, offset + maxSteps);
      const createSteps: HostStepCommand[] = chunk.map((planned) => ({
        kind: "createComponent",
        definition: resolveDefinition(
          registryKeys,
          planned.typeId,
          planned.schemaVersion,
        ),
        initialFields: planned.initialFields,
        references: [],
      }));

      const outcome = await client.executeTransaction(createSteps, cmdOptions);
      transactionCount += 1;
      latestStateHashHex = outcome.stateHashHex;

      let createdCursor = 0;
      for (const planned of chunk) {
        const compCreated = outcome.created[createdCursor];
        if (!compCreated || compCreated.kind !== "component") {
          throw createArcaError(
            "Structural",
            `Expected created component identity for ${planned.typeId}@${planned.schemaVersion}`,
          );
        }
        planned.componentIdHex = compCreated.idHex;
        createdCursor += 1;

        const ownedTextIds: string[] = [];
        while (
          createdCursor < outcome.created.length &&
          outcome.created[createdCursor]!.kind === "text"
        ) {
          ownedTextIds.push(outcome.created[createdCursor]!.idHex);
          createdCursor += 1;
        }

        if (planned.ownedTextPlan !== null) {
          if (ownedTextIds.length === 1) {
            planned.ownedTextIdHex = ownedTextIds[0]!;
          } else if (ownedTextIds.length > 1) {
            const view = await client.readComponent(compCreated.idHex);
            const fv = view.fields.get(planned.ownedTextPlan.field);
            if (!fv || fv.kind !== "ownedText") {
              throw createArcaError(
                "Structural",
                `Owned text field '${planned.ownedTextPlan.field}' missing on ${planned.typeId}`,
              );
            }
            planned.ownedTextIdHex = fv.textIdHex;
          } else {
            throw createArcaError(
              "Structural",
              `Expected owned text identity for ${planned.typeId}.${planned.ownedTextPlan.field}`,
            );
          }
        }
      }
    }
  }

  // 3. Emit placement (top-down by wave), profile_map setField, insertText/insertInline, and setMark steps.
  const postCreateSteps: HostStepCommand[] = [];
  const attachedOrderByTargetKey = new Map<string, string[]>();

  const targetKeyOf = (target: PlacementTarget): string =>
    target.kind === "scopeRoot"
      ? "scopeRoot"
      : `slot:${target.parentIdHex}:${target.slot}`;

  attachedOrderByTargetKey.set(targetKeyOf(rootTarget), [...existingRootOrder]);

  for (const wave of allWaves) {
    for (const node of wave) {
      const compId = node.componentIdHex!;
      const resolvedTarget = plate_resolvePlannedPlacement(node.placement);
      const tKey = targetKeyOf(resolvedTarget);
      let order = attachedOrderByTargetKey.get(tKey);
      if (!order) {
        order = [];
        attachedOrderByTargetKey.set(tKey, order);
      }
      const { before, after } = blockNeighbors(order, order.length);
      postCreateSteps.push({
        kind: "attachComponent",
        componentIdHex: compId,
        target: resolvedTarget,
        before,
        after,
      });
      order.push(compId);
    }
  }

  // Map field writes (table-row cell_attributes + excalidraw elements/files)
  for (const wave of allWaves) {
    for (const node of wave) {
      const compId = node.componentIdHex!;
      for (const mapWrite of node.mapWrites) {
        postCreateSteps.push({
          kind: "setField",
          componentIdHex: compId,
          field: mapWrite.field,
          key: mapWrite.key,
          value: { kind: "set", value: mapWrite.value },
        });
      }
      for (const attrWrite of node.tableRowAttrWrites) {
        const colIdHex = attrWrite.colNode.componentIdHex;
        if (!colIdHex) {
          continue;
        }
        postCreateSteps.push({
          kind: "setField",
          componentIdHex: compId,
          field: "cell_attributes",
          key: colIdHex,
          value: { kind: "set", value: attrWrite.cellAttributes },
        });
      }
    }
  }

  // Text content steps (insertText + insertInline) followed by setMark steps (never on plain text)
  for (const wave of allWaves) {
    for (const node of wave) {
      if (!node.ownedTextPlan || !node.ownedTextIdHex) {
        continue;
      }
      const textIdHex = node.ownedTextIdHex;
      const { payload } = node.ownedTextPlan;
      for (const contentStep of payload.contentSteps) {
        if (contentStep.kind === "text") {
          postCreateSteps.push({
            kind: "insertText",
            textIdHex,
            scalarIndex: contentStep.scalarIndex,
            text: contentStep.text,
          });
        } else if (payload.policy === "rich") {
          postCreateSteps.push({
            kind: "insertInline",
            textIdHex,
            scalarIndex: contentStep.scalarIndex,
            inlineKind: contentStep.inlineKind,
            value: contentStep.value,
          });
        }
      }
      if (payload.policy === "rich") {
        for (const markSpan of payload.markSpans) {
          postCreateSteps.push({
            kind: "setMark",
            textIdHex,
            startScalar: markSpan.startScalar,
            endScalar: markSpan.endScalar,
            key: markSpan.key,
            value: markSpan.value,
            boundaryMode: markSpan.boundaryMode,
          });
        }
      }
    }
  }

  for (let offset = 0; offset < postCreateSteps.length; offset += maxSteps) {
    const chunk = postCreateSteps.slice(offset, offset + maxSteps);
    const outcome = await client.executeTransaction(chunk, cmdOptions);
    transactionCount += 1;
    latestStateHashHex = outcome.stateHashHex;
  }

  const rootComponentIdsHex = Object.freeze(
    allWaves[0]!.map((node) => node.componentIdHex!),
  );
  return Object.freeze({
    rootComponentIdsHex,
    transactionCount,
    stateHashHex: latestStateHashHex,
  });
}

// ---------------------------------------------------------------------------------------------
// Export Surface (`ArcaThinClient` -> Plate.js v53 JSON)
// ---------------------------------------------------------------------------------------------

function plate_readTextField(
  fields: ReadonlyMap<string, FieldView>,
  name: string,
): string | undefined {
  const fv = fields.get(name);
  if (fv?.kind === "value" && fv.isSet && fv.value.kind === "text") {
    return fv.value.value;
  }
  return undefined;
}

function plate_readIntField(
  fields: ReadonlyMap<string, FieldView>,
  name: string,
): number | undefined {
  const fv = fields.get(name);
  if (
    fv?.kind === "value" &&
    fv.isSet &&
    (fv.value.kind === "uint" || fv.value.kind === "nint")
  ) {
    return Number(fv.value.value);
  }
  return undefined;
}

function plate_readBoolField(
  fields: ReadonlyMap<string, FieldView>,
  name: string,
): boolean | undefined {
  const fv = fields.get(name);
  if (fv?.kind === "value" && fv.isSet && fv.value.kind === "bool") {
    return fv.value.value;
  }
  return undefined;
}

function plate_exportBlockStylesToProps(
  arcaTypeId: string,
  fields: ReadonlyMap<string, FieldView>,
  outProps: Record<string, PlateJsonValue>,
): void {
  if (!plate_BLOCK_STYLE_ARCA_TYPES.has(arcaTypeId)) {
    return;
  }
  const textAlign = plate_readTextField(fields, "text_align");
  if (textAlign !== undefined) {
    outProps.textAlign = textAlign;
  }
  const lineHeight = plate_readTextField(fields, "line_height");
  if (lineHeight !== undefined) {
    outProps.lineHeight = plate_exportCanonicalDecimal(lineHeight);
  }
  const indent = plate_readIntField(fields, "indent");
  if (indent !== undefined) {
    outProps.indent = indent;
  }
  const textIndent = plate_readIntField(fields, "text_indent");
  if (textIndent !== undefined) {
    outProps.textIndent = textIndent;
  }
}

function plate_exportListFieldsToProps(
  arcaTypeId: string,
  fields: ReadonlyMap<string, FieldView>,
  outProps: Record<string, PlateJsonValue>,
): void {
  if (!plate_LIST_CAPABLE_ARCA_TYPES.has(arcaTypeId)) {
    return;
  }
  const listType = plate_readTextField(fields, "list_type");
  const listStyle = plate_readTextField(fields, "list_style");
  if (listType !== undefined) {
    outProps.listType = listType;
    outProps.listStyleType =
      listStyle ??
      (listType === "bulleted"
        ? "disc"
        : listType === "numbered"
          ? "decimal"
          : "todo");
  }
  if (listStyle !== undefined) {
    outProps.listStyle = listStyle;
  }
  const listId = plate_readTextField(fields, "list_id");
  if (listId !== undefined) {
    outProps.listId = listId;
  }
  const listStart = plate_readIntField(fields, "list_start");
  if (listStart !== undefined) {
    outProps.listStart = listStart;
  }
  const listRestart = plate_readIntField(fields, "list_restart");
  if (listRestart !== undefined) {
    outProps.listRestart = listRestart;
  }
  const checked = plate_readBoolField(fields, "checked");
  if (checked !== undefined) {
    outProps.checked = checked;
  }
  const levelsField = fields.get("list_levels");
  if (
    levelsField?.kind === "value" &&
    levelsField.isSet &&
    levelsField.value.kind === "array"
  ) {
    outProps.listLevels = plate_cborToJsonValue(levelsField.value);
  }
}

function plate_slotChildIds(
  component: ComponentView,
  slotName: string,
): readonly string[] {
  const found = component.slots.find((s) => s.slot === slotName);
  return found ? found.childrenIdHex : [];
}

function plate_applyListFormatToFlowBlocks(
  blocks: PlateElement[],
  listFormat: PlateListExportFormat,
): PlateElement[] {
  return listFormat === "classic" ? nestClassicPlateLists(blocks) : blocks;
}

async function plate_exportComponentTree(
  client: ArcaThinClient,
  componentIdHex: string,
  listFormat: PlateListExportFormat,
  customByArcaKey: ReadonlyMap<string, CustomPlateBlockAdapter>,
): Promise<PlateElement> {
  const component = await client.readComponent(componentIdHex);
  const { typeId, schemaVersion } = component.definition;
  const customAdapter = customByArcaKey.get(`${typeId}@${schemaVersion}`);

  if (customAdapter !== undefined) {
    const ownedTextMap = new Map<string, TextView>();
    const ownedEntries = [...component.fields.entries()].filter(
      (entry): entry is [string, Extract<FieldView, { kind: "ownedText" }>] =>
        entry[1].kind === "ownedText",
    );
    await Promise.all(
      ownedEntries.map(async ([fieldName, fv]) => {
        ownedTextMap.set(fieldName, await client.readText(fv.textIdHex));
      }),
    );

    const slotChildrenMap = new Map<string, PlateElement[]>();
    for (const slotView of component.slots) {
      const exportedSlot = await Promise.all(
        slotView.childrenIdHex.map((childId) =>
          plate_exportComponentTree(
            client,
            childId,
            listFormat,
            customByArcaKey,
          ),
        ),
      );
      slotChildrenMap.set(
        slotView.slot,
        plate_applyListFormatToFlowBlocks(exportedSlot, listFormat),
      );
    }

    return customAdapter.fromArca({
      component,
      readOwnedText: (field: string) => ownedTextMap.get(field) ?? null,
      exportSlotChildren: (slot: string) => slotChildrenMap.get(slot) ?? [],
    });
  }

  const readOwned = async (fieldName: string): Promise<TextView> => {
    const fv = component.fields.get(fieldName);
    if (!fv || fv.kind !== "ownedText") {
      throw createArcaError(
        "Structural",
        `Missing ownedText field '${fieldName}' on ${typeId}`,
      );
    }
    return client.readText(fv.textIdHex);
  };

  const exportFlowSlot = async (slotName: string): Promise<PlateElement[]> => {
    const childIds = plate_slotChildIds(component, slotName);
    const children = await Promise.all(
      childIds.map((id) =>
        plate_exportComponentTree(client, id, listFormat, customByArcaKey),
      ),
    );
    return plate_applyListFormatToFlowBlocks(children, listFormat);
  };

  switch (typeId) {
    case "core.paragraph": {
      const props: Record<string, PlateJsonValue> = {};
      plate_exportBlockStylesToProps(typeId, component.fields, props);
      plate_exportListFieldsToProps(typeId, component.fields, props);
      const textView = await readOwned("text");
      return {
        type: "p",
        ...props,
        children: plate_exportRichText(textView),
      };
    }

    case "core.heading": {
      const level = plate_clampInt(
        plate_readIntField(component.fields, "level") ?? 1,
        1,
        6,
      );
      const props: Record<string, PlateJsonValue> = {};
      plate_exportBlockStylesToProps(typeId, component.fields, props);
      plate_exportListFieldsToProps(typeId, component.fields, props);
      const textView = await readOwned("text");
      return {
        type: `h${level}`,
        ...props,
        children: plate_exportRichText(textView),
      };
    }

    case "core.blockquote": {
      const props: Record<string, PlateJsonValue> = {};
      plate_exportBlockStylesToProps(typeId, component.fields, props);
      plate_exportListFieldsToProps(typeId, component.fields, props);
      const contentChildren = await exportFlowSlot("content");
      return {
        type: "blockquote",
        ...props,
        children:
          contentChildren.length > 0
            ? contentChildren
            : [{ type: "p", children: [{ text: "" }] }],
      };
    }

    case "core.callout": {
      const props: Record<string, PlateJsonValue> = {};
      const variant = plate_readTextField(component.fields, "variant");
      if (variant !== undefined) {
        props.variant = variant;
      }
      const icon = plate_readTextField(component.fields, "icon");
      if (icon !== undefined) {
        props.icon = icon;
      }
      const bg = plate_readTextField(component.fields, "background_color");
      if (bg !== undefined) {
        props.backgroundColor = bg;
      }
      const contentChildren = await exportFlowSlot("content");
      return {
        type: "callout",
        ...props,
        children:
          contentChildren.length > 0
            ? contentChildren
            : [{ type: "p", children: [{ text: "" }] }],
      };
    }

    case "core.code-block": {
      const props: Record<string, PlateJsonValue> = {};
      const lang = plate_readTextField(component.fields, "language");
      if (lang !== undefined) {
        props.lang = lang;
      }
      plate_exportBlockStylesToProps(typeId, component.fields, props);
      const codeView = await readOwned("code");
      const lines = codeView.visible.split("\n");
      return {
        type: "code_block",
        ...props,
        children: lines.map((line) => ({
          type: "code_line",
          children: [{ text: line }],
        })),
      };
    }

    case "core.horizontal-rule":
      return {
        type: "hr",
        children: [{ text: "" }],
      };

    case "core.details": {
      const props: Record<string, PlateJsonValue> = {};
      plate_exportBlockStylesToProps(typeId, component.fields, props);
      const summaryIds = plate_slotChildIds(component, "summary");
      const summaryBlocks = await Promise.all(
        summaryIds.map((id) =>
          plate_exportComponentTree(client, id, "indent", customByArcaKey),
        ),
      );
      const contentChildren = await exportFlowSlot("content");

      let summaryProp: readonly PlateDescendant[];
      if (summaryBlocks.length === 0) {
        summaryProp = [];
      } else {
        const firstSummary = summaryBlocks[0]!;
        const extraSummaryKeys = Object.keys(firstSummary).filter(
          (k) => k !== "type" && k !== "children",
        );
        if (firstSummary.type === "p" && extraSummaryKeys.length === 0) {
          summaryProp = firstSummary.children;
        } else {
          summaryProp = [firstSummary];
        }
      }

      return {
        type: "toggle",
        ...props,
        summary: summaryProp,
        children:
          contentChildren.length > 0 ? contentChildren : [{ text: "" }],
      };
    }

    case "core.column-group": {
      const colIds = plate_slotChildIds(component, "columns");
      const cols = await Promise.all(
        colIds.map((id) =>
          plate_exportComponentTree(client, id, listFormat, customByArcaKey),
        ),
      );
      return {
        type: "column_group",
        children: cols.length > 0 ? cols : [{ text: "" }],
      };
    }

    case "core.column": {
      const props: Record<string, PlateJsonValue> = {};
      const width = plate_readTextField(component.fields, "width");
      if (width !== undefined) {
        props.width = width;
      }
      const contentChildren = await exportFlowSlot("content");
      return {
        type: "column",
        ...props,
        children:
          contentChildren.length > 0
            ? contentChildren
            : [{ type: "p", children: [{ text: "" }] }],
      };
    }

    case "core.table": {
      const props: Record<string, PlateJsonValue> = {};
      const marginLeft = plate_readTextField(component.fields, "margin_left");
      if (marginLeft !== undefined) {
        props.marginLeft = plate_exportCanonicalDecimal(marginLeft);
      }

      const colIds = plate_slotChildIds(component, "columns");
      const rowIds = plate_slotChildIds(component, "rows");

      const [colViews, rowViews] = await Promise.all([
        Promise.all(colIds.map((id) => client.readComponent(id))),
        Promise.all(rowIds.map((id) => client.readComponent(id))),
      ]);

      const colWidths = colViews.map((cv) =>
        plate_readTextField(cv.fields, "width"),
      );
      if (colWidths.some((w) => w !== undefined)) {
        props.colSizes = colWidths.map((w) =>
          w === undefined ? 0 : plate_exportCanonicalDecimal(w),
        );
      }

      const exportedRows: PlateElement[] = [];
      for (const rowView of rowViews) {
        const rowProps: Record<string, PlateJsonValue> = {};
        const heightStr = plate_readTextField(rowView.fields, "height");
        if (heightStr !== undefined) {
          rowProps.size = plate_exportCanonicalDecimal(heightStr);
        }

        const cellAttrField = rowView.fields.get("cell_attributes");
        const cellAttrEntries =
          cellAttrField?.kind === "map" ? cellAttrField.entries : undefined;

        const exportedCells: PlateElement[] = [];
        for (const colId of colIds) {
          const cellSlotName = `cell:${colId}`;
          const cellChildIds = plate_slotChildIds(rowView, cellSlotName);
          const rawCellBlocks = await Promise.all(
            cellChildIds.map((id) =>
              plate_exportComponentTree(client, id, listFormat, customByArcaKey),
            ),
          );
          const cellBlocks = plate_applyListFormatToFlowBlocks(
            rawCellBlocks,
            listFormat,
          );

          const attrCbor = cellAttrEntries?.get(colId);
          const attrObj =
            attrCbor !== undefined && attrCbor.kind === "map"
              ? (plate_cborToJsonValue(attrCbor) as Readonly<
                  Record<string, PlateJsonValue>
                >)
              : undefined;

          const isHeader = attrObj?.header === true;
          const cellProps: Record<string, PlateJsonValue> = {};
          if (typeof attrObj?.background === "string") {
            cellProps.background = attrObj.background;
          }
          if (typeof attrObj?.col_span === "number" && attrObj.col_span > 1) {
            cellProps.colSpan = attrObj.col_span;
          }
          if (typeof attrObj?.row_span === "number" && attrObj.row_span > 1) {
            cellProps.rowSpan = attrObj.row_span;
          }
          if (attrObj?.borders !== undefined) {
            cellProps.borders = attrObj.borders;
          }

          exportedCells.push({
            type: isHeader ? "th" : "td",
            ...cellProps,
            children:
              cellBlocks.length > 0
                ? cellBlocks
                : [{ type: "p", children: [{ text: "" }] }],
          });
        }

        exportedRows.push({
          type: "tr",
          ...rowProps,
          children:
            exportedCells.length > 0 ? exportedCells : [{ text: "" }],
        });
      }

      return {
        type: "table",
        ...props,
        children: exportedRows.length > 0 ? exportedRows : [{ text: "" }],
      };
    }

    case "core.image":
    case "core.video":
    case "core.audio":
    case "core.file":
    case "core.media-embed": {
      const plateType =
        typeId === "core.image"
          ? "img"
          : typeId === "core.media-embed"
            ? "media_embed"
            : typeId.slice("core.".length);

      const props: Record<string, PlateJsonValue> = {};
      const url = plate_readTextField(component.fields, "url");
      if (url !== undefined) {
        props.url = url;
      }
      const widthStr = plate_readTextField(component.fields, "width");
      if (widthStr !== undefined) {
        props.width = plate_exportCanonicalDecimal(widthStr);
      }
      const align = plate_readTextField(component.fields, "align");
      if (align !== undefined) {
        props.align = align;
      }
      const provider = plate_readTextField(component.fields, "provider");
      if (provider !== undefined) {
        props.provider = provider;
      }
      const sourceUrl = plate_readTextField(component.fields, "source_url");
      if (sourceUrl !== undefined) {
        props.sourceUrl = sourceUrl;
      }
      const sourceKind = plate_readTextField(component.fields, "source_kind");
      if (sourceKind !== undefined) {
        props.sourceKind = sourceKind;
      }
      const fileName = plate_readTextField(component.fields, "name");
      if (fileName !== undefined) {
        props.name = fileName;
      }
      const blobField = component.fields.get("blob");
      if (blobField?.kind === "value" && blobField.isSet) {
        props.blob = plate_cborToJsonValue(blobField.value);
      }

      plate_exportBlockStylesToProps(typeId, component.fields, props);

      const captionView = await readOwned("caption");
      const hasCaption =
        captionView.visible.length > 0 || captionView.inlines.length > 0;

      return {
        type: plateType,
        ...props,
        ...(hasCaption ? { caption: plate_exportRichText(captionView) } : {}),
        children: [{ text: "" }],
      };
    }

    case "core.equation": {
      const texView = await readOwned("tex");
      return {
        type: "equation",
        texExpression: texView.visible,
        children: [{ text: "" }],
      };
    }

    case "core.excalidraw": {
      const props: Record<string, PlateJsonValue> = {};
      const appStateField = component.fields.get("app_state");
      if (appStateField?.kind === "value" && appStateField.isSet) {
        props.appState = plate_cborToJsonValue(appStateField.value);
      }
      const elementsField = component.fields.get("elements");
      if (elementsField?.kind === "map" && elementsField.entries.size > 0) {
        const elementObjs = [...elementsField.entries.values()].map(
          (val) =>
            plate_cborToJsonValue(val) as Readonly<
              Record<string, PlateJsonValue>
            >,
        );
        elementObjs.sort((a, b) => {
          const idxA = typeof a.index === "string" ? a.index : "";
          const idxB = typeof b.index === "string" ? b.index : "";
          if (idxA !== idxB) {
            return idxA < idxB ? -1 : 1;
          }
          const idA = typeof a.id === "string" ? a.id : "";
          const idB = typeof b.id === "string" ? b.id : "";
          return idA < idB ? -1 : idA > idB ? 1 : 0;
        });
        props.elements = elementObjs;
      }
      const filesField = component.fields.get("files");
      if (filesField?.kind === "map" && filesField.entries.size > 0) {
        const filesObj: Record<string, PlateJsonValue> = {};
        for (const [k, v] of filesField.entries) {
          filesObj[k] = plate_cborToJsonValue(v);
        }
        props.files = filesObj;
      }
      return {
        type: "excalidraw",
        ...props,
        children: [{ text: "" }],
      };
    }

    case "core.toc": {
      const props: Record<string, PlateJsonValue> = {};
      const color = plate_readTextField(component.fields, "color");
      if (color !== undefined) {
        props.color = color;
      }
      return {
        type: "toc",
        ...props,
        children: [{ text: "" }],
      };
    }

    case "core.footnote-definition": {
      const identifier =
        plate_readTextField(component.fields, "identifier") ?? "";
      const contentChildren = await exportFlowSlot("content");
      return {
        type: "footnote_definition",
        identifier,
        children:
          contentChildren.length > 0
            ? contentChildren
            : [{ type: "p", children: [{ text: "" }] }],
      };
    }

    default:
      plate_invalidArgument(
        `No Plate block exporter registered for Arca-9 definition '${typeId}@${schemaVersion}'`,
      );
  }
}

/**
 * Exports an `ArcaThinClient` scope (or slot target) into Plate.js v53 JSON elements in either
 * `"indent"` (default flat indent-list) or `"classic"` (`@platejs/list-classic` nested `ul`/`ol`)
 * list format.
 */
export async function exportThinClientToPlateDocument(
  client: ArcaThinClient,
  options?: PlateExportOptions,
): Promise<PlateElement[]> {
  const target: PlacementTarget = options?.target ?? { kind: "scopeRoot" };
  const listFormat: PlateListExportFormat = options?.listFormat ?? "indent";

  const customByArcaKey = new Map<string, CustomPlateBlockAdapter>();
  for (const adapter of options?.customBlocks ?? []) {
    const ver = adapter.schemaVersion ?? 1;
    customByArcaKey.set(`${adapter.arcaTypeId}@${ver}`, adapter);
  }

  const rootIds = await client.readChildren(target);
  const flatBlocks = await Promise.all(
    rootIds.map((id) =>
      plate_exportComponentTree(client, id, listFormat, customByArcaKey),
    ),
  );

  return plate_applyListFormatToFlowBlocks(flatBlocks, listFormat);
}
