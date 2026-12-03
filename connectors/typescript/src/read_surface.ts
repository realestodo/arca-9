import { Cbor, decodeCborRoot, encodeCborValue, type CborValue } from "./cbor_codec";
import { createArcaError, sha256DomainSeparatedBytes } from "./core_types";
import type {
  CommentStatus,
  ComponentReferenceSpec,
  PinnedDefinitionKey,
  PlacementTarget,
} from "./host_command";

/**
 * The read surface (roadmap step 2, RM6): the closed grammar of the read queries that the WASM
 * binding and the C ABI accept as canonical CBOR (`read-query` in schemas/wire-protocol.cddl), and
 * the views that they return. This module is pure: it builds query bytes and reads view bytes, and
 * it never calls the runtime. A view is a function of the canonical state. Text indices count
 * Unicode scalar values, as in the host commands.
 */

export type ReadQuery =
  | { readonly kind: "component"; readonly componentIdHex: string }
  | { readonly kind: "children"; readonly target: PlacementTarget }
  | { readonly kind: "text"; readonly textIdHex: string }
  | { readonly kind: "commentIds" }
  | { readonly kind: "comment"; readonly commentIdHex: string }
  | { readonly kind: "rootTexts" }
  | {
      readonly kind: "resolveReference";
      readonly componentIdHex: string;
      readonly field: string;
    }
  | { readonly kind: "effectiveRegistry" };

export type ReferenceResolutionState =
  | "resolved"
  | "missingLoadable"
  | "tombstoned"
  | "inaccessible"
  | "invalidType";

export type ReferenceResolutionView =
  | null
  | {
      readonly state: ReferenceResolutionState;
      readonly targetScopeIdHex: string;
      readonly targetComponentIdHex: string;
    };

export interface EffectiveRegistryEntryView {
  readonly definitionHashHex: string;
  readonly definition: CborValue;
  readonly manifestBytes: Uint8Array;
  readonly typeId: string;
  readonly schemaVersion: number;
  readonly stateProfile: string;
}

export type ComponentLifecycleView =
  | { readonly state: "attached"; readonly target: PlacementTarget; readonly index: number }
  | { readonly state: "detached" }
  | { readonly state: "tombstoned" };

/** What a host reads of one field. An unset register is not a register that holds null. */
export type FieldView =
  | { readonly kind: "value"; readonly isSet: false }
  | { readonly kind: "value"; readonly isSet: true; readonly value: CborValue }
  | { readonly kind: "map"; readonly entries: ReadonlyMap<string, CborValue> }
  | { readonly kind: "ownedText"; readonly textIdHex: string }
  | { readonly kind: "reference"; readonly reference: ComponentReferenceSpec };

export interface SlotView {
  readonly slot: string;
  readonly childrenIdHex: readonly string[];
}

export interface ComponentView {
  readonly componentIdHex: string;
  readonly definition: PinnedDefinitionKey;
  readonly lifecycle: ComponentLifecycleView;
  readonly fields: ReadonlyMap<string, FieldView>;
  /** The slots that have children, by slot name: static slots and slot family members alike. */
  readonly slots: readonly SlotView[];
}

export interface MarkRangeView {
  readonly key: string;
  readonly start: number;
  readonly end: number;
  readonly value: CborValue;
}

export interface InlineView {
  readonly index: number;
  readonly kind: string;
  readonly value: CborValue;
}

export interface TextView {
  readonly textIdHex: string;
  readonly visible: string;
  readonly marks: readonly MarkRangeView[];
  readonly inlines: readonly InlineView[];
}

export interface OperationIdView {
  readonly actorIdHex: string;
  readonly actorSequence: number;
  readonly operationIndex: number;
}

export interface CommentMessageView {
  readonly operationId: OperationIdView;
  readonly author: string | Uint8Array;
  readonly body: string;
}

export interface CommentView {
  readonly commentIdHex: string;
  readonly textIdHex: string;
  readonly start: number;
  readonly end: number;
  readonly status: CommentStatus;
  /** In display order. */
  readonly messages: readonly CommentMessageView[];
  readonly quotedContext: string | null;
  readonly createdBy: string | Uint8Array;
}

function readStructural(message: string): never {
  throw createArcaError("Structural", message);
}

function readToHex(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) {
    out += byte.toString(16).padStart(2, "0");
  }
  return out;
}

function readId16(hex: string, what: string): CborValue {
  if (hex.length !== 32 || !/^[0-9a-fA-F]*$/.test(hex)) {
    throw createArcaError("InvalidIdLength", `${what} must be 16 bytes of hex`);
  }
  const bytes = new Uint8Array(16);
  for (let index = 0; index < 16; index += 1) {
    bytes[index] = Number.parseInt(hex.slice(index * 2, index * 2 + 2), 16);
  }
  return Cbor.bytes(bytes);
}

function readTargetValue(target: PlacementTarget): CborValue {
  switch (target.kind) {
    case "scopeRoot":
      return Cbor.array([Cbor.uint(0)]);
    case "slot":
      return Cbor.array([
        Cbor.uint(1),
        readId16(target.parentIdHex, "slot parent id"),
        Cbor.text(target.slot),
      ]);
  }
}

const read_textEncoder = new TextEncoder();

/** Encodes a read query as canonical CBOR. */
export function encodeReadQuery(query: ReadQuery): Uint8Array {
  switch (query.kind) {
    case "component":
      return encodeCborValue(
        Cbor.array([Cbor.uint(1), readId16(query.componentIdHex, "component id")]),
      );
    case "children":
      return encodeCborValue(Cbor.array([Cbor.uint(2), readTargetValue(query.target)]));
    case "text":
      return encodeCborValue(Cbor.array([Cbor.uint(3), readId16(query.textIdHex, "text id")]));
    case "commentIds":
      return encodeCborValue(Cbor.array([Cbor.uint(4)]));
    case "comment":
      return encodeCborValue(Cbor.array([Cbor.uint(5), readId16(query.commentIdHex, "comment id")]));
    case "rootTexts":
      return encodeCborValue(Cbor.array([Cbor.uint(6)]));
    case "resolveReference": {
      const compId = readId16(query.componentIdHex, "component id");
      const fieldBytes = read_textEncoder.encode(query.field).byteLength;
      if (fieldBytes < 1 || fieldBytes > 64) {
        readStructural("resolve-reference field-name must be 1..=64 UTF-8 bytes");
      }
      return encodeCborValue(
        Cbor.array([Cbor.uint(7), compId, Cbor.text(query.field)]),
      );
    }
    case "effectiveRegistry":
      return encodeCborValue(Cbor.array([Cbor.uint(8)]));
  }
}

function readExpectArray(value: CborValue, length: number | null, what: string): readonly CborValue[] {
  if (value.kind !== "array" || (length !== null && value.value.length !== length)) {
    readStructural(`${what} must be an array${length === null ? "" : ` of ${length} elements`}`);
  }
  return value.value;
}

function readExpectText(value: CborValue, what: string): string {
  if (value.kind !== "text") {
    readStructural(`${what} must be text`);
  }
  return value.value;
}

function readExpectUint(value: CborValue, what: string): number {
  if (value.kind !== "uint" || value.value > BigInt(Number.MAX_SAFE_INTEGER)) {
    readStructural(`${what} must be an unsigned integer`);
  }
  return Number(value.value);
}

function readExpectId(value: CborValue, length: number, what: string): string {
  if (value.kind !== "bytes" || value.value.byteLength !== length) {
    readStructural(`${what} must be a ${length}-byte string`);
  }
  return readToHex(value.value);
}

function readTextKeyed(value: CborValue, what: string): ReadonlyArray<readonly [string, CborValue]> {
  if (value.kind !== "map") {
    readStructural(`${what} must be a map`);
  }
  return value.value.map(([key, item]) => [readExpectText(key, `${what} key`), item] as const);
}

function readTagOf(items: readonly CborValue[], what: string): number {
  return items.length > 0 ? readExpectUint(items[0]!, `${what} tag`) : -1;
}

function readTargetOf(value: CborValue): PlacementTarget {
  const items = readExpectArray(value, null, "placement target");
  const tag = readTagOf(items, "placement target");
  if (tag === 0 && items.length === 1) {
    return Object.freeze({ kind: "scopeRoot" });
  }
  if (tag === 1 && items.length === 3) {
    return Object.freeze({
      kind: "slot",
      parentIdHex: readExpectId(items[1]!, 16, "slot parent id"),
      slot: readExpectText(items[2]!, "slot"),
    });
  }
  return readStructural("placement target must be [0] or [1, parent, slot]");
}

function readLifecycleOf(value: CborValue): ComponentLifecycleView {
  const items = readExpectArray(value, null, "lifecycle");
  const tag = readTagOf(items, "lifecycle");
  if (tag === 0 && items.length === 3) {
    return Object.freeze({
      state: "attached",
      target: readTargetOf(items[1]!),
      index: readExpectUint(items[2]!, "lifecycle index"),
    });
  }
  if (tag === 1 && items.length === 1) {
    return Object.freeze({ state: "detached" });
  }
  if (tag === 2 && items.length === 1) {
    return Object.freeze({ state: "tombstoned" });
  }
  return readStructural("lifecycle must be [0, target, index], [1], or [2]");
}

function readFieldOf(value: CborValue): FieldView {
  const items = readExpectArray(value, null, "field view");
  const tag = readTagOf(items, "field view");
  if (tag === 0 && items.length === 1) {
    return Object.freeze({ kind: "value", isSet: false });
  }
  if (tag === 0 && items.length === 2) {
    return Object.freeze({ kind: "value", isSet: true, value: items[1]! });
  }
  if (tag === 1 && items.length === 2) {
    return Object.freeze({ kind: "map", entries: new Map(readTextKeyed(items[1]!, "map field")) });
  }
  if (tag === 2 && items.length === 2) {
    return Object.freeze({ kind: "ownedText", textIdHex: readExpectId(items[1]!, 16, "owned text id") });
  }
  if (tag === 3 && items.length === 2) {
    const pair = readExpectArray(items[1]!, 2, "reference");
    return Object.freeze({
      kind: "reference",
      reference: Object.freeze({
        targetScopeIdHex: readExpectId(pair[0]!, 16, "reference scope id"),
        targetComponentIdHex: readExpectId(pair[1]!, 16, "reference component id"),
      }),
    });
  }
  return readStructural("a field view is one of the five tagged forms");
}

function readIdList(value: CborValue, what: string): readonly string[] {
  return Object.freeze(
    readExpectArray(value, null, what).map((item, position) =>
      readExpectId(item, 16, `${what}[${position}]`),
    ),
  );
}

/** Decodes a `component-view`. The decoder is closed: any other shape is `Structural`. */
export function decodeComponentView(bytes: Uint8Array): ComponentView {
  const items = readExpectArray(decodeCborRoot(bytes), 5, "component-view");
  const definition = readExpectArray(items[1]!, 3, "definition");
  const fields = new Map<string, FieldView>();
  for (const [name, value] of readTextKeyed(items[3]!, "fields")) {
    fields.set(name, readFieldOf(value));
  }
  const slots = readExpectArray(items[4]!, null, "slots").map((entry) => {
    const pair = readExpectArray(entry, 2, "slot");
    const childrenIdHex = readIdList(pair[1]!, "slot children");
    if (childrenIdHex.length === 0) {
      readStructural("a listed slot has at least one child");
    }
    return Object.freeze({ slot: readExpectText(pair[0]!, "slot name"), childrenIdHex });
  });
  return Object.freeze({
    componentIdHex: readExpectId(items[0]!, 16, "component id"),
    definition: Object.freeze({
      typeId: readExpectText(definition[0]!, "type id"),
      schemaVersion: readExpectUint(definition[1]!, "schema version"),
      definitionHashHex: readExpectId(definition[2]!, 32, "definition hash"),
    }),
    lifecycle: readLifecycleOf(items[2]!),
    fields,
    slots: Object.freeze(slots),
  });
}

/** Decodes a `component-children` list: the ordered children of a target. */
export function decodeComponentChildren(bytes: Uint8Array): readonly string[] {
  return readIdList(decodeCborRoot(bytes), "component-children");
}

/** Decodes a `text-view`. */
export function decodeTextView(bytes: Uint8Array): TextView {
  const items = readExpectArray(decodeCborRoot(bytes), 4, "text-view");
  const marks = readExpectArray(items[2]!, null, "marks").map((entry) => {
    const parts = readExpectArray(entry, 4, "mark range");
    return Object.freeze({
      key: readExpectText(parts[0]!, "mark key"),
      start: readExpectUint(parts[1]!, "mark start"),
      end: readExpectUint(parts[2]!, "mark end"),
      value: parts[3]!,
    });
  });
  const inlines = readExpectArray(items[3]!, null, "inlines").map((entry) => {
    const parts = readExpectArray(entry, 3, "inline");
    return Object.freeze({
      index: readExpectUint(parts[0]!, "inline index"),
      kind: readExpectText(parts[1]!, "inline kind"),
      value: parts[2]!,
    });
  });
  return Object.freeze({
    textIdHex: readExpectId(items[0]!, 16, "text id"),
    visible: readExpectText(items[1]!, "visible text"),
    marks: Object.freeze(marks),
    inlines: Object.freeze(inlines),
  });
}

/** Decodes a `comment-ids` list. */
export function decodeCommentIds(bytes: Uint8Array): readonly string[] {
  return readIdList(decodeCborRoot(bytes), "comment-ids");
}

function readMetadataOf(value: CborValue, what: string): string | Uint8Array {
  if (value.kind === "text" || value.kind === "bytes") {
    return value.value;
  }
  return readStructural(`${what} must be text or bytes`);
}

/** Decodes a `comment-view`. */
export function decodeCommentView(bytes: Uint8Array): CommentView {
  const items = readExpectArray(decodeCborRoot(bytes), 7, "comment-view");
  const range = readExpectArray(items[2]!, 2, "comment range");
  const statusTag = readExpectUint(items[3]!, "comment status");
  if (statusTag > 1) {
    readStructural("comment status must be 0 or 1");
  }
  const messages = readExpectArray(items[4]!, null, "comment messages").map((entry) => {
    const parts = readExpectArray(entry, 3, "comment message");
    const operation = readExpectArray(parts[0]!, 3, "operation id");
    return Object.freeze({
      operationId: Object.freeze({
        actorIdHex: readExpectId(operation[0]!, 16, "actor id"),
        actorSequence: readExpectUint(operation[1]!, "actor sequence"),
        operationIndex: readExpectUint(operation[2]!, "operation index"),
      }),
      author: readMetadataOf(parts[1]!, "message author"),
      body: readExpectText(parts[2]!, "message body"),
    });
  });
  if (messages.length === 0) {
    readStructural("a comment has at least one message");
  }
  const quoted = items[5]!;
  return Object.freeze({
    commentIdHex: readExpectId(items[0]!, 16, "comment id"),
    textIdHex: readExpectId(items[1]!, 16, "comment text id"),
    start: readExpectUint(range[0]!, "comment start"),
    end: readExpectUint(range[1]!, "comment end"),
    status: statusTag === 0 ? "open" : "resolved",
    messages: Object.freeze(messages),
    quotedContext: quoted.kind === "null" ? null : readExpectText(quoted, "quoted context"),
    createdBy: readMetadataOf(items[6]!, "created by"),
  });
}

/** Decodes a `root-texts` list. */
export function decodeRootTexts(bytes: Uint8Array): readonly string[] {
  return readIdList(decodeCborRoot(bytes), "root-texts");
}

function read_expectStrictId(
  value: CborValue,
  expectedLength: number,
  what: string,
): string {
  if (value.kind !== "bytes") {
    readStructural(`${what} must be a byte string`);
  }
  if (value.value.byteLength !== expectedLength) {
    throw createArcaError(
      "InvalidIdLength",
      `${what} must be ${expectedLength} bytes, got ${value.value.byteLength}`,
      {
        status: 2,
        subcode: 0,
        primaryValue: BigInt(value.value.byteLength),
        secondaryValue: BigInt(expectedLength),
      },
    );
  }
  return readToHex(value.value);
}

function read_compareBytes(a: Uint8Array, b: Uint8Array): number {
  const len = Math.min(a.byteLength, b.byteLength);
  for (let i = 0; i < len; i += 1) {
    const diff = a[i]! - b[i]!;
    if (diff !== 0) {
      return diff;
    }
  }
  return a.byteLength - b.byteLength;
}

/**
 * Decodes a canonical `reference-resolution-view` payload (read query 7).
 */
export function decodeReferenceResolutionView(
  bytes: Uint8Array,
): ReferenceResolutionView {
  const root = decodeCborRoot(bytes);
  if (root.kind === "null") {
    return null;
  }
  const items = readExpectArray(root, 2, "reference-resolution-view");
  const stateTag = readExpectUint(items[0]!, "reference-resolution-state");
  let state: ReferenceResolutionState;
  switch (stateTag) {
    case 0:
      state = "resolved";
      break;
    case 1:
      state = "missingLoadable";
      break;
    case 2:
      state = "tombstoned";
      break;
    case 3:
      state = "inaccessible";
      break;
    case 4:
      state = "invalidType";
      break;
    default:
      return readStructural("reference-resolution-state must be 0..=4");
  }
  const target = readExpectArray(items[1]!, 2, "component-reference");
  const targetScopeIdHex = read_expectStrictId(target[0]!, 16, "target-scope");
  const targetComponentIdHex = read_expectStrictId(
    target[1]!,
    16,
    "target-component",
  );
  return Object.freeze({
    state,
    targetScopeIdHex,
    targetComponentIdHex,
  });
}

const read_TYPE_ID_RE = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const read_FIELD_NAME_RE = /^[a-z][a-z0-9_]*$/;
const read_MANIFEST_REQUIRED_KEYS: readonly string[] = [
  "anchors",
  "capabilities",
  "commands",
  "fields",
  "manifest_format",
  "migration_policy",
  "schema_version",
  "slots",
  "state_profile",
  "type_id",
];
const read_MANIFEST_TEXT_FORMATS: ReadonlySet<string> = new Set([
  "decimal",
  "positive_decimal",
  "signed_decimal",
  "decimal_percent",
  "ascii",
  "ascii_token",
]);
const read_MAX_MANIFEST_SCHEMA_DEPTH = 16;
const read_MAX_MANIFEST_VALUE_BOUND = 65536n;
const read_MAX_MANIFEST_KEY_BOUND = 512n;

function read_validateTypeId(typeId: string, what: string): void {
  const byteLen = read_textEncoder.encode(typeId).byteLength;
  if (byteLen < 1 || byteLen > 128 || !read_TYPE_ID_RE.test(typeId)) {
    readStructural(`${what} has invalid type identifier ${typeId}`);
  }
}

function read_validateFieldName(name: string, what: string): void {
  const byteLen = read_textEncoder.encode(name).byteLength;
  if (byteLen < 1 || byteLen > 64 || !read_FIELD_NAME_RE.test(name)) {
    readStructural(`${what} has invalid identifier ${name}`);
  }
}

function read_expectTextMap(
  value: CborValue,
  what: string,
): Map<string, CborValue> {
  if (value.kind !== "map") {
    readStructural(`${what} must be a map`);
  }
  const map = new Map<string, CborValue>();
  for (const [k, v] of value.value) {
    if (k.kind !== "text") {
      readStructural(`${what} keys must be text`);
    }
    if (map.has(k.value)) {
      readStructural(`${what} repeats key ${k.value}`);
    }
    map.set(k.value, v);
  }
  return map;
}

function read_expectExactKeys(
  map: Map<string, CborValue>,
  expected: readonly string[],
  what: string,
): void {
  if (map.size !== expected.length || expected.some((k) => !map.has(k))) {
    readStructural(`${what} has invalid key set`);
  }
}

function read_expectArrayMin(
  value: CborValue,
  minLen: number,
  what: string,
): readonly CborValue[] {
  if (value.kind !== "array" || value.value.length < minLen) {
    readStructural(`${what} must be an array of at least ${minLen} elements`);
  }
  return value.value;
}

function read_validateDefinitionKeyShape(value: CborValue, what: string): void {
  const map = read_expectTextMap(value, what);
  read_expectExactKeys(map, ["schema_version", "type_id"], what);
  read_validateTypeId(
    readExpectText(map.get("type_id")!, `${what}.type_id`),
    `${what}.type_id`,
  );
  const verVal = map.get("schema_version")!;
  if (verVal.kind !== "uint" || verVal.value < 1n || verVal.value > 0xffff_ffffn) {
    readStructural(`${what}.schema_version must be 1 to 4294967295`);
  }
}

function read_validateValueSchemaShape(
  value: CborValue,
  depth: number,
  what: string,
): void {
  if (depth > read_MAX_MANIFEST_SCHEMA_DEPTH) {
    readStructural(`${what} exceeds maximum schema depth`);
  }
  const map = read_expectTextMap(value, what);
  const typeVal = map.get("type");
  if (typeVal === undefined || typeVal.kind !== "text") {
    readStructural(`${what}.type must be text`);
  }
  let required: readonly string[] = [];
  let optional: readonly string[] = [];
  switch (typeVal.value) {
    case "null":
    case "bool":
    case "any":
      break;
    case "int":
      optional = ["min", "max"];
      break;
    case "text":
      optional = ["max_bytes", "enum", "format"];
      break;
    case "bytes":
      optional = ["exact_size", "max_bytes"];
      break;
    case "array":
      required = ["items"];
      optional = ["max_items"];
      break;
    case "record":
      required = ["fields"];
      optional = ["open"];
      break;
    case "one_of":
      required = ["options"];
      break;
    default:
      readStructural(`${what} has unknown schema type ${typeVal.value}`);
  }
  for (const key of map.keys()) {
    if (key !== "type" && !required.includes(key) && !optional.includes(key)) {
      readStructural(`${what} has unexpected value-schema key ${key}`);
    }
  }
  for (const req of required) {
    if (!map.has(req)) {
      readStructural(`${what} lacks required key ${req}`);
    }
  }
  const checkBound = (key: string): void => {
    const raw = map.get(key);
    if (raw !== undefined) {
      if (raw.kind !== "uint" || raw.value > read_MAX_MANIFEST_VALUE_BOUND) {
        readStructural(`${what}.${key} must be uint <= 65536`);
      }
    }
  };
  switch (typeVal.value) {
    case "int":
      for (const k of ["min", "max"]) {
        const raw = map.get(k);
        if (raw !== undefined) {
          if (raw.kind === "uint") {
            if (raw.value > 0x7fff_ffff_ffff_ffffn) {
              readStructural(`${what}.${k} overflows i64`);
            }
          } else if (raw.kind === "nint") {
            if (raw.value < -0x8000_0000_0000_0000n) {
              readStructural(`${what}.${k} underflows i64`);
            }
          } else {
            readStructural(`${what}.${k} must be an integer`);
          }
        }
      }
      break;
    case "text": {
      checkBound("max_bytes");
      const rawEnum = map.get("enum");
      if (rawEnum !== undefined) {
        const items = read_expectArrayMin(rawEnum, 1, `${what}.enum`);
        for (let i = 0; i < items.length; i += 1) {
          readExpectText(items[i]!, `${what}.enum[${i}]`);
        }
      }
      const rawFmt = map.get("format");
      if (rawFmt !== undefined) {
        const fmt = readExpectText(rawFmt, `${what}.format`);
        if (!read_MANIFEST_TEXT_FORMATS.has(fmt)) {
          readStructural(`${what}.format is unknown`);
        }
      }
      break;
    }
    case "bytes": {
      const rawExact = map.get("exact_size");
      if (rawExact !== undefined) {
        if (rawExact.kind !== "uint" || rawExact.value > 0xffff_ffff_ffff_ffffn) {
          readStructural(`${what}.exact_size must be uint64`);
        }
      }
      checkBound("max_bytes");
      break;
    }
    case "array":
      read_validateValueSchemaShape(
        map.get("items")!,
        depth + 1,
        `${what}.items`,
      );
      checkBound("max_items");
      break;
    case "record": {
      const fieldsMap = read_expectTextMap(map.get("fields")!, `${what}.fields`);
      for (const [fk, fv] of fieldsMap) {
        const fmap = read_expectTextMap(fv, `${what}.fields.${fk}`);
        read_expectExactKeys(
          fmap,
          ["optional", "schema"],
          `${what}.fields.${fk}`,
        );
        if (fmap.get("optional")!.kind !== "bool") {
          readStructural(`${what}.fields.${fk}.optional must be bool`);
        }
        read_validateValueSchemaShape(
          fmap.get("schema")!,
          depth + 1,
          `${what}.fields.${fk}.schema`,
        );
      }
      const openVal = map.get("open");
      if (
        openVal !== undefined &&
        (openVal.kind !== "bool" || openVal.value !== true)
      ) {
        readStructural(`${what}.open must be true when present`);
      }
      break;
    }
    case "one_of": {
      const opts = read_expectArrayMin(
        map.get("options")!,
        2,
        `${what}.options`,
      );
      for (let i = 0; i < opts.length; i += 1) {
        read_validateValueSchemaShape(
          opts[i]!,
          depth + 1,
          `${what}.options[${i}]`,
        );
      }
      break;
    }
  }
}

function read_validateComponentFieldShape(value: CborValue, what: string): void {
  const map = read_expectTextMap(value, what);
  const kindVal = map.get("kind");
  if (kindVal === undefined || kindVal.kind !== "text") {
    readStructural(`${what}.kind must be text`);
  }
  switch (kindVal.value) {
    case "owned_resource": {
      read_expectExactKeys(
        map,
        ["kind", "primitive", "required", "state_class", "text_policy"],
        what,
      );
      if (
        readExpectText(map.get("state_class")!, `${what}.state_class`) !==
          "replicated" ||
        readExpectText(map.get("primitive")!, `${what}.primitive`) !==
          "RText" ||
        map.get("required")!.kind !== "bool"
      ) {
        readStructural(`${what} has invalid owned_resource shape`);
      }
      const policy = readExpectText(
        map.get("text_policy")!,
        `${what}.text_policy`,
      );
      if (policy !== "rich" && policy !== "plain") {
        readStructural(`${what}.text_policy must be rich or plain`);
      }
      return;
    }
    case "profile_state":
      read_expectExactKeys(
        map,
        ["immutable", "kind", "required", "state_class", "value_schema"],
        what,
      );
      if (
        readExpectText(map.get("state_class")!, `${what}.state_class`) !==
          "replicated" ||
        map.get("required")!.kind !== "bool" ||
        map.get("immutable")!.kind !== "bool"
      ) {
        readStructural(`${what} has invalid profile_state shape`);
      }
      read_validateValueSchemaShape(
        map.get("value_schema")!,
        1,
        `${what}.value_schema`,
      );
      return;
    case "profile_map": {
      read_expectExactKeys(
        map,
        ["key_schema", "kind", "required", "state_class", "value_schema"],
        what,
      );
      const req = map.get("required")!;
      if (
        readExpectText(map.get("state_class")!, `${what}.state_class`) !==
          "replicated" ||
        req.kind !== "bool" ||
        req.value !== false
      ) {
        readStructural(`${what} has invalid profile_map shape`);
      }
      const kmap = read_expectTextMap(map.get("key_schema")!, `${what}.key_schema`);
      read_expectExactKeys(kmap, ["max_bytes", "type"], `${what}.key_schema`);
      if (readExpectText(kmap.get("type")!, `${what}.key_schema.type`) !== "text") {
        readStructural(`${what}.key_schema.type must equal "text"`);
      }
      const mb = kmap.get("max_bytes")!;
      if (mb.kind !== "uint" || mb.value > read_MAX_MANIFEST_KEY_BOUND) {
        readStructural(`${what}.key_schema.max_bytes must be uint <= 512`);
      }
      read_validateValueSchemaShape(
        map.get("value_schema")!,
        1,
        `${what}.value_schema`,
      );
      return;
    }
    case "reference": {
      read_expectExactKeys(
        map,
        [
          "immutable",
          "integrity",
          "kind",
          "required",
          "scope_policy",
          "state_class",
          "target_definitions",
        ],
        what,
      );
      if (
        readExpectText(map.get("state_class")!, `${what}.state_class`) !==
          "replicated" ||
        map.get("required")!.kind !== "bool" ||
        map.get("immutable")!.kind !== "bool"
      ) {
        readStructural(`${what} has invalid reference shape`);
      }
      const integrity = readExpectText(
        map.get("integrity")!,
        `${what}.integrity`,
      );
      if (integrity !== "strong_local" && integrity !== "soft_loadable") {
        readStructural(`${what}.integrity is invalid`);
      }
      const scopePolicy = readExpectText(
        map.get("scope_policy")!,
        `${what}.scope_policy`,
      );
      if (scopePolicy !== "same_scope" && scopePolicy !== "same_document") {
        readStructural(`${what}.scope_policy is invalid`);
      }
      const targets = read_expectArrayMin(
        map.get("target_definitions")!,
        1,
        `${what}.target_definitions`,
      );
      for (let i = 0; i < targets.length; i += 1) {
        read_validateDefinitionKeyShape(
          targets[i]!,
          `${what}.target_definitions[${i}]`,
        );
      }
      return;
    }
    case "local": {
      read_expectExactKeys(map, ["kind", "required", "state_class"], what);
      if (map.get("required")!.kind !== "bool") {
        readStructural(`${what}.required must be bool`);
      }
      const sc = readExpectText(map.get("state_class")!, `${what}.state_class`);
      if (sc !== "derived" && sc !== "user_scoped" && sc !== "presence") {
        readStructural(`${what}.state_class is invalid`);
      }
      return;
    }
    default:
      readStructural(`${what}.kind is unknown`);
  }
}

function read_validateComponentDefinitionV1(
  value: CborValue,
  what: string,
): {
  readonly typeId: string;
  readonly schemaVersion: number;
  readonly stateProfile: string;
} {
  const map = read_expectTextMap(value, what);
  for (const req of read_MANIFEST_REQUIRED_KEYS) {
    if (!map.has(req)) {
      readStructural(`${what} missing required key ${req}`);
    }
  }
  for (const key of map.keys()) {
    if (key !== "root_placeable" && !read_MANIFEST_REQUIRED_KEYS.includes(key)) {
      readStructural(`${what} has unknown key ${key}`);
    }
  }
  const mf = map.get("manifest_format")!;
  if (mf.kind !== "uint" || mf.value !== 1n) {
    readStructural(`${what}.manifest_format must equal 1`);
  }
  const typeId = readExpectText(map.get("type_id")!, `${what}.type_id`);
  read_validateTypeId(typeId, `${what}.type_id`);
  const sv = map.get("schema_version")!;
  if (sv.kind !== "uint" || sv.value < 1n || sv.value > 0xffff_ffffn) {
    readStructural(`${what}.schema_version must be 1 to 4294967295`);
  }
  const schemaVersion = Number(sv.value);
  const stateProfile = readExpectText(
    map.get("state_profile")!,
    `${what}.state_profile`,
  );
  read_validateTypeId(stateProfile, `${what}.state_profile`);

  const fieldsMap = read_expectTextMap(map.get("fields")!, `${what}.fields`);
  for (const [fname, fval] of fieldsMap) {
    read_validateFieldName(fname, `${what}.fields`);
    read_validateComponentFieldShape(fval, `${what}.fields.${fname}`);
  }

  const slotsMap = read_expectTextMap(map.get("slots")!, `${what}.slots`);
  for (const [sname, sval] of slotsMap) {
    read_validateFieldName(sname, `${what}.slots`);
    const smap = read_expectTextMap(sval, `${what}.slots.${sname}`);
    const hasFamily = smap.has("slot_family");
    read_expectExactKeys(
      smap,
      hasFamily
        ? ["allowed_definitions", "max", "min", "slot_family"]
        : ["allowed_definitions", "max", "min"],
      `${what}.slots.${sname}`,
    );
    const allowed = read_expectArrayMin(
      smap.get("allowed_definitions")!,
      1,
      `${what}.slots.${sname}.allowed_definitions`,
    );
    for (let i = 0; i < allowed.length; i += 1) {
      read_validateDefinitionKeyShape(
        allowed[i]!,
        `${what}.slots.${sname}.allowed_definitions[${i}]`,
      );
    }
    const minVal = smap.get("min")!;
    if (minVal.kind !== "uint" || minVal.value > 0xffff_ffff_ffff_ffffn) {
      readStructural(`${what}.slots.${sname}.min must be uint64`);
    }
    const maxVal = smap.get("max")!;
    if (
      maxVal.kind !== "null" &&
      (maxVal.kind !== "uint" || maxVal.value > 0xffff_ffff_ffff_ffffn)
    ) {
      readStructural(`${what}.slots.${sname}.max must be uint64 or null`);
    }
    if (hasFamily) {
      const fmap = read_expectTextMap(
        smap.get("slot_family")!,
        `${what}.slots.${sname}.slot_family`,
      );
      read_expectExactKeys(
        fmap,
        ["key_definition", "key_slot", "prefix"],
        `${what}.slots.${sname}.slot_family`,
      );
      if (
        readExpectText(fmap.get("prefix")!, `${what}.slot_family.prefix`) !==
        "cell"
      ) {
        readStructural(`${what}.slot_family.prefix must equal "cell"`);
      }
      read_validateFieldName(
        readExpectText(fmap.get("key_slot")!, `${what}.slot_family.key_slot`),
        `${what}.slot_family.key_slot`,
      );
      read_validateDefinitionKeyShape(
        fmap.get("key_definition")!,
        `${what}.slot_family.key_definition`,
      );
    }
  }

  const commands = readExpectArray(map.get("commands")!, null, `${what}.commands`);
  for (let i = 0; i < commands.length; i += 1) {
    const cmap = read_expectTextMap(commands[i]!, `${what}.commands[${i}]`);
    read_expectExactKeys(
      cmap,
      ["atomic", "name", "runtime_command"],
      `${what}.commands[${i}]`,
    );
    read_validateFieldName(
      readExpectText(cmap.get("name")!, `${what}.commands[${i}].name`),
      `${what}.commands[${i}].name`,
    );
    readExpectText(
      cmap.get("runtime_command")!,
      `${what}.commands[${i}].runtime_command`,
    );
    const atomicVal = cmap.get("atomic")!;
    if (atomicVal.kind !== "bool" || atomicVal.value !== true) {
      readStructural(`${what}.commands[${i}].atomic must equal true`);
    }
  }

  const anchors = readExpectArray(map.get("anchors")!, null, `${what}.anchors`);
  for (let i = 0; i < anchors.length; i += 1) {
    const anc = readExpectText(anchors[i]!, `${what}.anchors[${i}]`);
    if (anc !== "text_point" && anc !== "text_range") {
      readStructural(`${what}.anchors[${i}] is invalid`);
    }
  }

  const caps = readExpectArray(
    map.get("capabilities")!,
    null,
    `${what}.capabilities`,
  );
  for (let i = 0; i < caps.length; i += 1) {
    readExpectText(caps[i]!, `${what}.capabilities[${i}]`);
  }

  if (
    readExpectText(
      map.get("migration_policy")!,
      `${what}.migration_policy`,
    ) !== "explicit_only"
  ) {
    readStructural(`${what}.migration_policy must equal "explicit_only"`);
  }
  const rp = map.get("root_placeable");
  if (rp !== undefined && rp.kind !== "bool") {
    readStructural(`${what}.root_placeable must be bool`);
  }
  return { typeId, schemaVersion, stateProfile };
}

const read_COMPONENT_DEF_HASH_DOMAIN = new TextEncoder().encode(
  "collab-runtime/component-definition/v1\0",
);

/**
 * Decodes a canonical `effective-registry-view` payload (read query 8),
 * validating 32-byte strictly ascending definition hashes, `component-definition-v1`
 * manifest shapes, and domain-separated SHA-256 digests.
 */
export function decodeEffectiveRegistryView(
  bytes: Uint8Array,
): readonly EffectiveRegistryEntryView[] {
  const rawEntries = readExpectArray(
    decodeCborRoot(bytes),
    null,
    "effective-registry-view",
  );
  const entries: EffectiveRegistryEntryView[] = [];
  let prevHashBytes: Uint8Array | null = null;
  for (let i = 0; i < rawEntries.length; i += 1) {
    const pair = readExpectArray(
      rawEntries[i]!,
      2,
      `effective-registry-entry[${i}]`,
    );
    const hashNode = pair[0]!;
    const definition = pair[1]!;
    const definitionHashHex = read_expectStrictId(
      hashNode,
      32,
      `effective-registry-entry[${i}].definitionHash`,
    );
    const hashBytes = (hashNode as Extract<CborValue, { kind: "bytes" }>).value;
    if (prevHashBytes !== null && read_compareBytes(prevHashBytes, hashBytes) >= 0) {
      readStructural(
        "effective-registry-view entries must be strictly ascending by definition-hash",
      );
    }
    prevHashBytes = hashBytes;
    const meta = read_validateComponentDefinitionV1(
      definition,
      `effective-registry-entry[${i}].definition`,
    );
    const manifestBytes = encodeCborValue(definition);
    const expectedHashBytes = sha256DomainSeparatedBytes(
      read_COMPONENT_DEF_HASH_DOMAIN,
      manifestBytes,
    );
    if (read_compareBytes(expectedHashBytes, hashBytes) !== 0) {
      readStructural(
        `effective-registry-entry[${i}] definitionHash does not match manifest SHA-256`,
      );
    }
    entries.push(
      Object.freeze({
        definitionHashHex,
        definition,
        manifestBytes,
        typeId: meta.typeId,
        schemaVersion: meta.schemaVersion,
        stateProfile: meta.stateProfile,
      }),
    );
  }
  return Object.freeze(entries);
}
