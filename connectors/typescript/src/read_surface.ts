import { Cbor, decodeCborRoot, encodeCborValue, type CborValue } from "./cbor_codec";
import { assertValidScalarIndex, createArcaError, sha256DomainSeparatedBytes, type AnchorAssociation } from "./core_types";
import {
  INLINE_KINDS,
  SCOPE_POLICY_MARK_CATALOG_KEYS,
  decodeScopePolicyV1Value,
  type CommentStatus,
  type ComponentReferenceSpec,
  type PinnedDefinitionKey,
  type PlacementTarget,
  type ScopePolicyV1,
} from "./host_command";

/**
 * The read surface (roadmap step 2, RM6): the closed grammar of the read queries that the WASM
 * binding and the C ABI accept as canonical CBOR (`read-query` in schemas/wire-protocol.cddl), and
 * the views that they return. This module is pure: it builds query bytes and reads view bytes, and
 * it never calls the runtime. A view is a function of the canonical state. Text indices count
 * Unicode scalar values, as in the host commands.
 */

/** Maximum number of queries allowed in one `read-batch-query` (`ADR-0029` Item 6). */
export const MAX_READ_BATCH_QUERIES = 256;

/** Canonical version tag of `budget-report-view` (`ADR-0029` Item 8). */
export const BUDGET_REPORT_VIEW_VERSION = 1;

export interface SubtreeReadOptions {
  readonly includeTexts?: boolean;
  readonly includeComments?: boolean;
  readonly maxDepth?: number | null;
}

export interface DocumentReadOptions {
  readonly includeTexts?: boolean;
  readonly includeComments?: boolean;
  readonly includeDetached?: boolean;
  readonly includeRegistry?: boolean;
}

export type ReadQuerySingle =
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
  | { readonly kind: "effectiveRegistry" }
  | { readonly kind: "scopePolicy" }
  | {
      readonly kind: "subtree";
      readonly componentIdHex: string;
      readonly includeTexts?: boolean;
      readonly includeComments?: boolean;
      readonly maxDepth?: number | null;
    }
  | {
      readonly kind: "document";
      readonly includeTexts?: boolean;
      readonly includeComments?: boolean;
      readonly includeDetached?: boolean;
      readonly includeRegistry?: boolean;
    }
  | { readonly kind: "placementDiagnostics" }
  | {
      readonly kind: "anchorAt";
      readonly textIdHex: string;
      readonly scalarIndex: number;
      readonly association: AnchorAssociation;
    }
  | { readonly kind: "resolveAnchor"; readonly anchorBytes: Uint8Array };

export type ReadQuery =
  | ReadQuerySingle
  | { readonly kind: "batch"; readonly queries: readonly ReadQuerySingle[] };

/** Canonical `subtree-view` returned by read query `10` (`ADR-0029` Item 6). */
export interface SubtreeView {
  readonly rootComponentIdHex: string;
  readonly components: readonly ComponentView[];
  readonly texts: readonly TextView[];
  readonly comments: readonly CommentView[];
}

/** Canonical `document-view` returned by read query `11` (`ADR-0029` Item 6). */
export interface DocumentView {
  readonly rootChildrenIdHex: readonly string[];
  readonly rootTextIdsHex: readonly string[];
  readonly components: readonly ComponentView[];
  readonly texts: readonly TextView[];
  readonly comments: readonly CommentView[];
  readonly registry: readonly EffectiveRegistryEntryView[] | null;
}

/** Closed placement conflict reason names (`placement-conflict-reason`, tags `0..=5`). */
export type PlacementConflictReason =
  | "CycleDetected"
  | "TargetUnavailable"
  | "SlotConstraintViolation"
  | "InvalidAnchorOrder"
  | "InvalidLifecycleTransition"
  | "DuplicateSiblingKey";

/** One entry of `placement-diagnostics-view` returned by read query `13` (`ADR-0029` Item 10). */
export interface PlacementDiagnosticView {
  readonly operationId: OperationIdView;
  readonly componentIdHex: string;
  readonly reason: PlacementConflictReason;
  readonly reasonCode: number;
  readonly target: PlacementTarget | null;
}

/** Canonical budget tier names (`budget-tier`, `0..=3`, `ADR-0029` Item 8). */
export type BudgetTierName = "Ok" | "SoftWarning70" | "Critical90" | "HardLimit";

/** One dimension entry of `budget-report-view` (`ADR-0029` Item 8). */
export interface BudgetDimensionView {
  readonly name: string;
  readonly used: bigint;
  readonly hardLimit: bigint;
  readonly reserveLimit: bigint;
  readonly tier: number;
  readonly tierName: BudgetTierName;
}

/** Canonical `budget-report-view` (`ADR-0029` Item 8). */
export interface BudgetReportView {
  readonly version: number;
  readonly highestTier: number;
  readonly highestTierName: BudgetTierName;
  readonly dimensions: readonly BudgetDimensionView[];
}

/** One admitted operation 132 entry inside `ScopePolicyState` (ADR-0027). */
export interface ScopePolicyEntry {
  readonly operationId: OperationIdView;
  readonly policy: ScopePolicyV1;
}

/**
 * Canonical scope-policy state returned by read query `9` (`scope-policy-view`, ADR-0027).
 * `entries` is non-empty and sorted strictly ascending by `operationId`; `effective` is `entries[0].policy`.
 */
export interface ScopePolicyState {
  readonly entries: readonly ScopePolicyEntry[];
  readonly effective: ScopePolicyV1;
}

/** Result of read query `9` (`scope-policy-view = scope-policy-state / null`). */
export type ScopePolicyView = ScopePolicyState | null;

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

function read_encodeReadQueryValue(query: ReadQuery, allowBatch: boolean): CborValue {
  switch (query.kind) {
    case "component":
      return Cbor.array([Cbor.uint(1), readId16(query.componentIdHex, "component id")]);
    case "children":
      return Cbor.array([Cbor.uint(2), readTargetValue(query.target)]);
    case "text":
      return Cbor.array([Cbor.uint(3), readId16(query.textIdHex, "text id")]);
    case "commentIds":
      return Cbor.array([Cbor.uint(4)]);
    case "comment":
      return Cbor.array([Cbor.uint(5), readId16(query.commentIdHex, "comment id")]);
    case "rootTexts":
      return Cbor.array([Cbor.uint(6)]);
    case "resolveReference": {
      const compId = readId16(query.componentIdHex, "component id");
      const fieldBytes = read_textEncoder.encode(query.field).byteLength;
      if (fieldBytes < 1 || fieldBytes > 64) {
        readStructural("resolve-reference field-name must be 1..=64 UTF-8 bytes");
      }
      return Cbor.array([Cbor.uint(7), compId, Cbor.text(query.field)]);
    }
    case "effectiveRegistry":
      return Cbor.array([Cbor.uint(8)]);
    case "scopePolicy":
      return Cbor.array([Cbor.uint(9)]);
    case "subtree": {
      const maxDepth = query.maxDepth ?? null;
      if (maxDepth !== null && (!Number.isSafeInteger(maxDepth) || maxDepth < 0)) {
        readStructural("subtree maxDepth must be a non-negative safe integer or null");
      }
      return Cbor.array([
        Cbor.uint(10),
        readId16(query.componentIdHex, "subtree component id"),
        Cbor.bool(query.includeTexts ?? true),
        Cbor.bool(query.includeComments ?? true),
        maxDepth === null ? Cbor.null() : Cbor.uint(maxDepth),
      ]);
    }
    case "document":
      return Cbor.array([
        Cbor.uint(11),
        Cbor.bool(query.includeTexts ?? true),
        Cbor.bool(query.includeComments ?? true),
        Cbor.bool(query.includeDetached ?? false),
        Cbor.bool(query.includeRegistry ?? false),
      ]);
    case "batch": {
      if (!allowBatch) {
        readStructural("read-batch queries cannot nest");
      }
      if (query.queries.length === 0 || query.queries.length > MAX_READ_BATCH_QUERIES) {
        readStructural(`read-batch must contain 1..=${MAX_READ_BATCH_QUERIES} queries`);
      }
      return Cbor.array([
        Cbor.uint(12),
        Cbor.array(query.queries.map((sub) => read_encodeReadQueryValue(sub, false))),
      ]);
    }
    case "placementDiagnostics":
      return Cbor.array([Cbor.uint(13)]);
    case "anchorAt":
      if (query.association !== "BeforeConcurrent" && query.association !== "AfterConcurrent") {
        readStructural("Invalid anchor association");
      }
      return Cbor.array([
        Cbor.uint(14),
        readId16(query.textIdHex, "text id"),
        Cbor.uint(assertValidScalarIndex(query.scalarIndex)),
        Cbor.uint(query.association === "AfterConcurrent" ? 1 : 0),
      ]);
    case "resolveAnchor":
      validateTextAnchor(query.anchorBytes);
      return Cbor.array([Cbor.uint(15), Cbor.bytes(query.anchorBytes)]);
  }
}

/** Builds a `subtree` single read query (`read-query` tag `10`, `ADR-0029` Item 6). */
export function readSubtreeStep(
  componentIdHex: string,
  options?: SubtreeReadOptions,
): Extract<ReadQuerySingle, { kind: "subtree" }> {
  return Object.freeze({
    kind: "subtree",
    componentIdHex,
    includeTexts: options?.includeTexts ?? true,
    includeComments: options?.includeComments ?? true,
    maxDepth: options?.maxDepth ?? null,
  });
}

/** Encodes a `subtree` read query (`read-query` tag `10`) as canonical CBOR. */
export function encodeSubtreeReadQuery(
  componentIdHex: string,
  options?: SubtreeReadOptions,
): Uint8Array {
  return encodeReadQuery(readSubtreeStep(componentIdHex, options));
}

/** Encodes a `document` read query (`read-query` tag `11`) as canonical CBOR. */
export function encodeDocumentReadQuery(options?: DocumentReadOptions): Uint8Array {
  return encodeReadQuery({
    kind: "document",
    includeTexts: options?.includeTexts ?? true,
    includeComments: options?.includeComments ?? true,
    includeDetached: options?.includeDetached ?? false,
    includeRegistry: options?.includeRegistry ?? false,
  });
}

/** Encodes a non-nesting `read-batch-query` (`read-query` tag `12`, 1..=256 sub-queries). */
export function encodeReadBatchQuery(queries: readonly ReadQuerySingle[]): Uint8Array {
  return encodeReadQuery({ kind: "batch", queries });
}

/** Encodes a `placement-diagnostics` read query (`read-query` tag `13`) as canonical CBOR. */
export function encodePlacementDiagnosticsQuery(): Uint8Array {
  return encodeReadQuery({ kind: "placementDiagnostics" });
}

/** Encodes a read query as canonical CBOR. */
export function encodeReadQuery(query: ReadQuery): Uint8Array {
  return encodeCborValue(read_encodeReadQueryValue(query, true));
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

/** Check the closed text-anchor-v1 grammar, leaving atom existence and order to the runtime. */
export function validateTextAnchor(bytes: Uint8Array, expectedTextIdHex?: string): void {
  if (!(bytes instanceof Uint8Array) || bytes.length < 1 || bytes.length > 256) {
    readStructural("Expected 1..256 text anchor bytes");
  }
  const anchor = readExpectArray(decodeCborRoot(bytes), 4, "text anchor");
  const id = readExpectId(anchor[0]!, 16, "text id");
  if (expectedTextIdHex !== undefined && expectedTextIdHex.toLowerCase() !== id) {
    readStructural("Text anchor belongs to another text");
  }
  if (readExpectUint(anchor[3]!, "association") > 1) readStructural("Invalid anchor association");
  for (const boundary of [anchor[1]!, anchor[2]!]) {
    const ref = readExpectArray(boundary, null, "atom reference");
    const tag = readTagOf(ref, "atom reference");
    if (ref.length === 1 && (tag === 0 || tag === 1)) continue;
    if (ref.length !== 2 || tag !== 2) readStructural("Invalid atom reference");
    const atom = readExpectArray(ref[1]!, 2, "atom id");
    const op = readExpectArray(atom[0]!, 3, "operation id");
    readExpectId(op[0]!, 16, "actor id");
    if (op[1]!.kind !== "uint" || op[1]!.value === 0n) readStructural("Invalid actor sequence");
    assertValidScalarIndex(readExpectUint(op[2]!, "operation index"), "operation index");
    assertValidScalarIndex(readExpectUint(atom[1]!, "scalar offset"), "scalar offset");
  }
}

/** Unwrap a query 14 result, optionally checking its text identity. */
export function decodeAnchorAtView(bytes: Uint8Array, expectedTextIdHex?: string): Uint8Array {
  const value = decodeCborRoot(bytes);
  if (value.kind !== "bytes") readStructural("Expected a text anchor byte string");
  validateTextAnchor(value.value, expectedTextIdHex);
  return value.value;
}

/** Query 15 returns null for a structurally valid anchor absent from this state. */
export function decodeResolveAnchorView(bytes: Uint8Array): number | null {
  const value = decodeCborRoot(bytes);
  return value.kind === "null" ? null : assertValidScalarIndex(readExpectUint(value, "scalar index"));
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

function read_componentViewFromCbor(value: CborValue): ComponentView {
  const items = readExpectArray(value, 5, "component-view");
  const definition = readExpectArray(items[1]!, 3, "definition");
  const fields = new Map<string, FieldView>();
  for (const [name, fieldValue] of readTextKeyed(items[3]!, "fields")) {
    fields.set(name, readFieldOf(fieldValue));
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

/** Decodes a `component-view`. The decoder is closed: any other shape is `Structural`. */
export function decodeComponentView(bytes: Uint8Array): ComponentView {
  return read_componentViewFromCbor(decodeCborRoot(bytes));
}

/** Decodes a `component-children` list: the ordered children of a target. */
export function decodeComponentChildren(bytes: Uint8Array): readonly string[] {
  return readIdList(decodeCborRoot(bytes), "component-children");
}

function read_textViewFromCbor(value: CborValue): TextView {
  const items = readExpectArray(value, 4, "text-view");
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

/** Decodes a `text-view`. */
export function decodeTextView(bytes: Uint8Array): TextView {
  return read_textViewFromCbor(decodeCborRoot(bytes));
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

function read_commentViewFromCbor(value: CborValue): CommentView {
  const items = readExpectArray(value, 7, "comment-view");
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

/** Decodes a `comment-view`. */
export function decodeCommentView(bytes: Uint8Array): CommentView {
  return read_commentViewFromCbor(decodeCborRoot(bytes));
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
const read_MARK_CATALOG_SET: ReadonlySet<string> = new Set(SCOPE_POLICY_MARK_CATALOG_KEYS);
const read_INLINE_KIND_SET: ReadonlySet<string> = new Set(INLINE_KINDS);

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
      const requiredKeys = [
        "kind",
        "primitive",
        "required",
        "state_class",
        "text_policy",
      ];
      for (const req of requiredKeys) {
        if (!map.has(req)) {
          readStructural(`${what} missing required key ${req}`);
        }
      }
      for (const key of map.keys()) {
        if (
          !requiredKeys.includes(key) &&
          key !== "allowed_marks" &&
          key !== "allowed_inlines"
        ) {
          readStructural(`${what} has unknown key ${key}`);
        }
      }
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
      const allowedMarksVal = map.get("allowed_marks");
      if (allowedMarksVal !== undefined) {
        if (policy === "plain") {
          readStructural(`${what}.allowed_marks is forbidden on text_policy plain`);
        }
        const marks = readExpectArray(allowedMarksVal, null, `${what}.allowed_marks`);
        const seenMarks = new Set<string>();
        for (let i = 0; i < marks.length; i += 1) {
          const mk = readExpectText(marks[i]!, `${what}.allowed_marks[${i}]`);
          if (!read_MARK_CATALOG_SET.has(mk) || seenMarks.has(mk)) {
            readStructural(`${what}.allowed_marks has invalid or duplicate mark key`);
          }
          seenMarks.add(mk);
        }
      }
      const allowedInlinesVal = map.get("allowed_inlines");
      if (allowedInlinesVal !== undefined) {
        if (policy === "plain") {
          readStructural(`${what}.allowed_inlines is forbidden on text_policy plain`);
        }
        const inlines = readExpectArray(allowedInlinesVal, null, `${what}.allowed_inlines`);
        const seenInlines = new Set<string>();
        for (let i = 0; i < inlines.length; i += 1) {
          const ik = readExpectText(inlines[i]!, `${what}.allowed_inlines[${i}]`);
          if (!read_INLINE_KIND_SET.has(ik) || seenInlines.has(ik)) {
            readStructural(`${what}.allowed_inlines has invalid or duplicate inline kind`);
          }
          seenInlines.add(ik);
        }
      }
      return;
    }
    case "profile_state": {
      const requiredKeys = [
        "immutable",
        "kind",
        "required",
        "state_class",
        "value_schema",
      ];
      for (const req of requiredKeys) {
        if (!map.has(req)) {
          readStructural(`${what} missing required key ${req}`);
        }
      }
      for (const key of map.keys()) {
        if (!requiredKeys.includes(key) && key !== "unique_among_siblings") {
          readStructural(`${what} has unknown key ${key}`);
        }
      }
      const reqNode = map.get("required")!;
      const immNode = map.get("immutable")!;
      if (
        readExpectText(map.get("state_class")!, `${what}.state_class`) !==
          "replicated" ||
        reqNode.kind !== "bool" ||
        immNode.kind !== "bool"
      ) {
        readStructural(`${what} has invalid profile_state shape`);
      }
      const uniqueVal = map.get("unique_among_siblings");
      if (uniqueVal !== undefined) {
        if (uniqueVal.kind !== "bool") {
          readStructural(`${what}.unique_among_siblings must be bool`);
        }
        if (uniqueVal.value && !(reqNode.value && immNode.value)) {
          readStructural(
            `${what}.unique_among_siblings requires required=true and immutable=true`,
          );
        }
      }
      read_validateValueSchemaShape(
        map.get("value_schema")!,
        1,
        `${what}.value_schema`,
      );
      return;
    }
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
    const hasCaps = smap.has("allowed_capabilities");
    for (const req of ["allowed_definitions", "max", "min"]) {
      if (!smap.has(req)) {
        readStructural(`${what}.slots.${sname} missing required key ${req}`);
      }
    }
    for (const k of smap.keys()) {
      if (
        k !== "allowed_definitions" &&
        k !== "allowed_capabilities" &&
        k !== "max" &&
        k !== "min" &&
        k !== "slot_family"
      ) {
        readStructural(`${what}.slots.${sname} has unknown key ${k}`);
      }
    }
    const allowed = readExpectArray(
      smap.get("allowed_definitions")!,
      null,
      `${what}.slots.${sname}.allowed_definitions`,
    );
    if (allowed.length > 64) {
      readStructural(`${what}.slots.${sname}.allowed_definitions exceeds 64 entries`);
    }
    for (let i = 0; i < allowed.length; i += 1) {
      read_validateDefinitionKeyShape(
        allowed[i]!,
        `${what}.slots.${sname}.allowed_definitions[${i}]`,
      );
    }
    let capCount = 0;
    if (hasCaps) {
      const caps = read_expectArrayMin(
        smap.get("allowed_capabilities")!,
        1,
        `${what}.slots.${sname}.allowed_capabilities`,
      );
      if (caps.length > 64) {
        readStructural(`${what}.slots.${sname}.allowed_capabilities exceeds 64 entries`);
      }
      const seenCaps = new Set<string>();
      for (let i = 0; i < caps.length; i += 1) {
        const cap = readExpectText(
          caps[i]!,
          `${what}.slots.${sname}.allowed_capabilities[${i}]`,
        );
        read_validateTypeId(cap, `${what}.slots.${sname}.allowed_capabilities[${i}]`);
        if (seenCaps.has(cap)) {
          readStructural(`${what}.slots.${sname}.allowed_capabilities entries must be unique`);
        }
        seenCaps.add(cap);
      }
      capCount = caps.length;
    }
    if (allowed.length === 0 && capCount === 0) {
      readStructural(
        `${what}.slots.${sname} requires non-empty allowed_definitions or allowed_capabilities`,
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

function read_effectiveRegistryViewFromCbor(
  value: CborValue,
): readonly EffectiveRegistryEntryView[] {
  const rawEntries = readExpectArray(value, null, "effective-registry-view");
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

/**
 * Decodes a canonical `effective-registry-view` payload (read query 8),
 * validating 32-byte strictly ascending definition hashes, `component-definition-v1`
 * manifest shapes, and domain-separated SHA-256 digests.
 */
export function decodeEffectiveRegistryView(
  bytes: Uint8Array,
): readonly EffectiveRegistryEntryView[] {
  return read_effectiveRegistryViewFromCbor(decodeCborRoot(bytes));
}

function read_compareOperationIds(a: OperationIdView, b: OperationIdView): number {
  if (a.actorIdHex !== b.actorIdHex) {
    return a.actorIdHex < b.actorIdHex ? -1 : 1;
  }
  if (a.actorSequence !== b.actorSequence) {
    return a.actorSequence - b.actorSequence;
  }
  return a.operationIndex - b.operationIndex;
}

/**
 * Decodes a canonical `scope-policy-view` payload (read query `9`, ADR-0027):
 * `null` when no scope policy is set, or a `ScopePolicyState` wrapping strictly ascending
 * `[operation-id, scope-policy-v1]` entries (`effective === entries[0].policy`).
 */
export function decodeScopePolicyView(bytes: Uint8Array): ScopePolicyState | null {
  const root = decodeCborRoot(bytes);
  if (root.kind === "null") {
    return null;
  }
  const outer = readExpectArray(root, 1, "scope-policy-state");
  const rawEntries = read_expectArrayMin(outer[0]!, 1, "scope-policy-entries");
  const entries: ScopePolicyEntry[] = [];
  for (let i = 0; i < rawEntries.length; i += 1) {
    const pair = readExpectArray(rawEntries[i]!, 2, `scope-policy-entry[${i}]`);
    const rawOp = readExpectArray(pair[0]!, 3, `scope-policy-entry[${i}].operation_id`);
    const actorIdHex = read_expectStrictId(
      rawOp[0]!,
      16,
      `scope-policy-entry[${i}].operation_id.actor_id`,
    );
    const actorSequence = readExpectUint(
      rawOp[1]!,
      `scope-policy-entry[${i}].operation_id.actor_sequence`,
    );
    if (actorSequence < 1) {
      readStructural("scope-policy-entry operation_id actor_sequence must be at least 1");
    }
    const operationIndex = readExpectUint(
      rawOp[2]!,
      `scope-policy-entry[${i}].operation_id.operation_index`,
    );
    if (operationIndex > 0xffff_ffff) {
      readStructural("scope-policy-entry operation_id operation_index exceeds u32");
    }
    const operationId: OperationIdView = Object.freeze({
      actorIdHex,
      actorSequence,
      operationIndex,
    });
    if (
      entries.length > 0 &&
      read_compareOperationIds(entries[entries.length - 1]!.operationId, operationId) >= 0
    ) {
      readStructural("scope-policy-state entries must be strictly ascending by OperationId");
    }
    const policy = decodeScopePolicyV1Value(pair[1]!);
    entries.push(Object.freeze({ operationId, policy }));
  }
  return Object.freeze({
    entries: Object.freeze(entries),
    effective: entries[0]!.policy,
  });
}

function read_assertStrictlyAscendingIds(ids: readonly string[], what: string): void {
  for (let i = 1; i < ids.length; i += 1) {
    if (ids[i - 1]! >= ids[i]!) {
      readStructural(`${what} must be strictly ascending`);
    }
  }
}

function read_expectUint64(value: CborValue, what: string): bigint {
  if (value.kind !== "uint" || value.value > 0xffff_ffff_ffff_ffffn) {
    readStructural(`${what} must be an unsigned 64-bit integer`);
  }
  return value.value;
}

const read_PLACEMENT_CONFLICT_REASONS: readonly PlacementConflictReason[] = Object.freeze([
  "CycleDetected",
  "TargetUnavailable",
  "SlotConstraintViolation",
  "InvalidAnchorOrder",
  "InvalidLifecycleTransition",
  "DuplicateSiblingKey",
]);

const read_BUDGET_TIER_NAMES: readonly BudgetTierName[] = Object.freeze([
  "Ok",
  "SoftWarning70",
  "Critical90",
  "HardLimit",
]);

/**
 * Strictly decodes a canonical `subtree-view` payload (read query `10`, `ADR-0029` Item 6).
 */
export function decodeSubtreeView(bytes: Uint8Array): SubtreeView {
  const items = readExpectArray(decodeCborRoot(bytes), 4, "subtree-view");
  const rootComponentIdHex = read_expectStrictId(items[0]!, 16, "subtree-view.root");
  const components = readExpectArray(items[1]!, null, "subtree-view.components").map((item) =>
    read_componentViewFromCbor(item),
  );
  read_assertStrictlyAscendingIds(
    components.map((c) => c.componentIdHex),
    "subtree-view components",
  );
  const texts = readExpectArray(items[2]!, null, "subtree-view.texts").map((item) =>
    read_textViewFromCbor(item),
  );
  read_assertStrictlyAscendingIds(
    texts.map((t) => t.textIdHex),
    "subtree-view texts",
  );
  const comments = readExpectArray(items[3]!, null, "subtree-view.comments").map((item) =>
    read_commentViewFromCbor(item),
  );
  read_assertStrictlyAscendingIds(
    comments.map((c) => c.commentIdHex),
    "subtree-view comments",
  );
  return Object.freeze({
    rootComponentIdHex,
    components: Object.freeze(components),
    texts: Object.freeze(texts),
    comments: Object.freeze(comments),
  });
}

/**
 * Strictly decodes a canonical `document-view` payload (read query `11`, `ADR-0029` Item 6).
 */
export function decodeDocumentView(bytes: Uint8Array): DocumentView {
  const items = readExpectArray(decodeCborRoot(bytes), 6, "document-view");
  const rootChildrenIdHex = readIdList(items[0]!, "document-view.root-children");
  const rootTextIdsHex = readIdList(items[1]!, "document-view.root-texts");
  read_assertStrictlyAscendingIds(rootTextIdsHex, "document-view root_texts");
  const components = readExpectArray(items[2]!, null, "document-view.components").map((item) =>
    read_componentViewFromCbor(item),
  );
  read_assertStrictlyAscendingIds(
    components.map((c) => c.componentIdHex),
    "document-view components",
  );
  const texts = readExpectArray(items[3]!, null, "document-view.texts").map((item) =>
    read_textViewFromCbor(item),
  );
  read_assertStrictlyAscendingIds(
    texts.map((t) => t.textIdHex),
    "document-view texts",
  );
  const comments = readExpectArray(items[4]!, null, "document-view.comments").map((item) =>
    read_commentViewFromCbor(item),
  );
  read_assertStrictlyAscendingIds(
    comments.map((c) => c.commentIdHex),
    "document-view comments",
  );
  const regNode = items[5]!;
  const registry =
    regNode.kind === "null" ? null : read_effectiveRegistryViewFromCbor(regNode);
  return Object.freeze({
    rootChildrenIdHex,
    rootTextIdsHex,
    components: Object.freeze(components),
    texts: Object.freeze(texts),
    comments: Object.freeze(comments),
    registry,
  });
}

/**
 * Strictly decodes a canonical `read-batch-view` payload (`[* bstr]`, read query `12`, `ADR-0029` Item 6).
 */
export function decodeReadBatchView(bytes: Uint8Array): readonly Uint8Array[] {
  const items = readExpectArray(decodeCborRoot(bytes), null, "read-batch-view");
  if (items.length > MAX_READ_BATCH_QUERIES) {
    readStructural(`read-batch-view must contain at most ${MAX_READ_BATCH_QUERIES} entries`);
  }
  const out = items.map((item, idx) => {
    if (item.kind !== "bytes") {
      readStructural(`read-batch-view[${idx}] must be a byte string`);
    }
    return new Uint8Array(item.value);
  });
  return Object.freeze(out);
}

/**
 * Strictly decodes a canonical `placement-diagnostics-view` payload (read query `13`, `ADR-0029` Item 10).
 */
export function decodePlacementDiagnosticsView(
  bytes: Uint8Array,
): readonly PlacementDiagnosticView[] {
  const rawEntries = readExpectArray(
    decodeCborRoot(bytes),
    null,
    "placement-diagnostics-view",
  );
  const out: PlacementDiagnosticView[] = [];
  for (let i = 0; i < rawEntries.length; i += 1) {
    const fields = readExpectArray(rawEntries[i]!, 4, `placement-diagnostic-view[${i}]`);
    const rawOp = readExpectArray(fields[0]!, 3, `placement-diagnostic[${i}].operation_id`);
    const actorIdHex = read_expectStrictId(
      rawOp[0]!,
      16,
      `placement-diagnostic[${i}].operation_id.actor_id`,
    );
    const actorSequence = readExpectUint(
      rawOp[1]!,
      `placement-diagnostic[${i}].operation_id.actor_sequence`,
    );
    if (actorSequence < 1) {
      readStructural("placement-diagnostic operation_id actor_sequence must be at least 1");
    }
    const operationIndex = readExpectUint(
      rawOp[2]!,
      `placement-diagnostic[${i}].operation_id.operation_index`,
    );
    if (operationIndex > 0xffff_ffff) {
      readStructural("placement-diagnostic operation_id operation_index exceeds u32");
    }
    const componentIdHex = read_expectStrictId(
      fields[1]!,
      16,
      `placement-diagnostic[${i}].component_id`,
    );
    const reasonCode = readExpectUint(
      fields[2]!,
      `placement-diagnostic[${i}].reason`,
    );
    const reason = read_PLACEMENT_CONFLICT_REASONS[reasonCode];
    if (reason === undefined) {
      readStructural("placement-conflict-reason must be 0..=5");
    }
    const rawTarget = fields[3]!;
    const target = rawTarget.kind === "null" ? null : readTargetOf(rawTarget);
    out.push(
      Object.freeze({
        operationId: Object.freeze({ actorIdHex, actorSequence, operationIndex }),
        componentIdHex,
        reason,
        reasonCode,
        target,
      }),
    );
  }
  return Object.freeze(out);
}

/**
 * Strictly decodes a canonical `budget-report-view` payload (`ReadRequest [2]` / WASM, `ADR-0029` Item 8).
 */
export function decodeBudgetReportView(bytes: Uint8Array): BudgetReportView {
  const items = readExpectArray(decodeCborRoot(bytes), 3, "budget-report-view");
  const version = readExpectUint(items[0]!, "budget-report-version");
  if (version !== BUDGET_REPORT_VIEW_VERSION) {
    readStructural(`budget-report-view version must be ${BUDGET_REPORT_VIEW_VERSION}`);
  }
  const highestTier = readExpectUint(items[1]!, "budget-report-highest-tier");
  const highestTierName = read_BUDGET_TIER_NAMES[highestTier];
  if (highestTierName === undefined) {
    readStructural("budget-tier must be 0..=3");
  }
  const rawDims = read_expectArrayMin(items[2]!, 1, "budget-report-dimensions");
  const dimensions: BudgetDimensionView[] = [];
  for (let i = 0; i < rawDims.length; i += 1) {
    const dim = readExpectArray(rawDims[i]!, 5, `budget-dimension-view[${i}]`);
    const name = readExpectText(dim[0]!, `budget-dimension[${i}].name`);
    const used = read_expectUint64(dim[1]!, `budget-dimension[${i}].used`);
    const hardLimit = read_expectUint64(dim[2]!, `budget-dimension[${i}].hard_limit`);
    const reserveLimit = read_expectUint64(dim[3]!, `budget-dimension[${i}].reserve_limit`);
    const tier = readExpectUint(dim[4]!, `budget-dimension[${i}].tier`);
    const tierName = read_BUDGET_TIER_NAMES[tier];
    if (tierName === undefined) {
      readStructural("budget-tier must be 0..=3");
    }
    dimensions.push(
      Object.freeze({
        name,
        used,
        hardLimit,
        reserveLimit,
        tier,
        tierName,
      }),
    );
  }
  return Object.freeze({
    version,
    highestTier,
    highestTierName,
    dimensions: Object.freeze(dimensions),
  });
}
