import { Cbor, decodeCborRoot, encodeCborValue, type CborValue } from "./cbor_codec";
import {
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  type MarkBoundaryMode,
} from "./core_types";
import {
  INLINE_KINDS,
  SCOPE_POLICY_MARK_CATALOG_KEYS,
  type CommentStatus,
  type FieldValueSpec,
  type InlineKind,
  type PinnedDefinitionKey,
} from "./host_command";

export const SUCCESSOR_REAPPLY_PLAN_VERSION = 1;
export const SUCCESSOR_ID_MAP_VERSION = 1;

/** One seeded text run span recorded in `ArcaSuccessorIdMap.seedTextRuns` (`ADR-0029` Addition A). */
export interface ArcaSeedTextRunSpan {
  readonly startScalar: number;
  readonly scalarLen: number;
  readonly operationId: {
    readonly actorIdHex: string;
    readonly actorSequence: number;
    readonly operationIndex: number;
  };
}

/**
 * Canonical old-to-new identity mapping produced by clean-genesis successor seeding
 * (`successor-id-map`, `ADR-0029` Addition A).
 * `components`, `texts`, and `comments` preserve strictly ascending predecessor identifier key
 * order (`old -> new`); `seedTextRuns` preserves strictly ascending successor `TextId` key order
 * (`new -> seed run spans`).
 */
export interface ArcaSuccessorIdMap {
  readonly version: number;
  readonly components: ReadonlyMap<string, string>;
  readonly texts: ReadonlyMap<string, string>;
  readonly comments: ReadonlyMap<string, string>;
  readonly seedTextRuns: ReadonlyMap<string, readonly ArcaSeedTextRunSpan[]>;
}

export interface ArcaPredecessorLink {
  readonly predecessorDocumentIdHex: string;
  readonly predecessorScopeIdHex: string;
  readonly predecessorStateHashHex: string;
  readonly predecessorHeadsHex: readonly string[];
}

export interface ArcaDocumentSeal {
  readonly successorDocumentIdHex: string;
  readonly successorScopeIdHex: string;
  readonly sealedStateHashHex: string;
  readonly sealedHeadsHex: readonly string[];
}

export interface ArcaScopeLineage {
  readonly predecessor: ArcaPredecessorLink | null;
  readonly seal: ArcaDocumentSeal | null;
  readonly successorIdMapBytes?: Uint8Array | null;
  readonly successorIdMap?: ArcaSuccessorIdMap | null;
}

export interface ArcaDocumentSealedDiagnostic {
  readonly successorDocumentIdHex: string;
  readonly successorScopeIdHex: string;
  readonly sealedStateHashHex: string | null;
}

export type ArcaReapplyIdRef =
  | { readonly kind: "concrete"; readonly idHex: string }
  | { readonly kind: "created"; readonly stepIndex: number; readonly slot: number };

export type ArcaReapplyBlockRef =
  | { readonly kind: "start" }
  | { readonly kind: "end" }
  | { readonly kind: "component"; readonly component: ArcaReapplyIdRef };

export type ArcaReapplyPlacementTarget =
  | { readonly kind: "scopeRoot" }
  | { readonly kind: "slot"; readonly parent: ArcaReapplyIdRef; readonly slot: string }
  | {
      readonly kind: "cellSlot";
      readonly parent: ArcaReapplyIdRef;
      readonly key: ArcaReapplyIdRef;
    };

export interface ArcaReapplyReference {
  readonly targetScopeIdHex: string;
  readonly targetComponent: ArcaReapplyIdRef;
}

export type ArcaReapplyFieldKey =
  | { readonly kind: "none" }
  | { readonly kind: "literal"; readonly key: string }
  | { readonly kind: "column"; readonly column: ArcaReapplyIdRef };

export type ArcaReapplyTextPos =
  | { readonly kind: "scalar"; readonly scalarIndex: number }
  | {
      readonly kind: "seedAnchor";
      readonly intraGapOffset: number;
      readonly anchorCbor: Uint8Array;
    };

export interface ArcaReapplyTextSpan {
  readonly start: ArcaReapplyTextPos;
  readonly end: ArcaReapplyTextPos;
}

export type ArcaReapplyStep =
  | {
      readonly kind: "insertText";
      readonly text: ArcaReapplyIdRef;
      readonly pos: ArcaReapplyTextPos;
      readonly content: string;
    }
  | {
      readonly kind: "deleteText";
      readonly text: ArcaReapplyIdRef;
      readonly span: ArcaReapplyTextSpan;
    }
  | {
      readonly kind: "setMark";
      readonly text: ArcaReapplyIdRef;
      readonly span: ArcaReapplyTextSpan;
      readonly key: string;
      readonly value: CborValue;
      readonly boundaryMode: MarkBoundaryMode;
    }
  | {
      readonly kind: "clearMark";
      readonly text: ArcaReapplyIdRef;
      readonly span: ArcaReapplyTextSpan;
      readonly key: string;
      readonly boundaryMode: MarkBoundaryMode;
    }
  | {
      readonly kind: "createComment";
      readonly text: ArcaReapplyIdRef;
      readonly span: ArcaReapplyTextSpan;
      readonly body: string;
      readonly createdBy: string | Uint8Array;
      readonly quotedContext: string | null;
    }
  | {
      readonly kind: "createComponent";
      readonly definition: PinnedDefinitionKey;
      readonly initialFields: ReadonlyArray<readonly [string, CborValue]>;
      readonly references: ReadonlyArray<readonly [string, ArcaReapplyReference]>;
    }
  | {
      readonly kind: "setField";
      readonly component: ArcaReapplyIdRef;
      readonly field: string;
      readonly key: ArcaReapplyFieldKey;
      readonly value: FieldValueSpec;
    }
  | {
      readonly kind: "appendRegistryDefinitions";
      readonly definitions: readonly CborValue[];
    }
  | {
      readonly kind: "attachComponent" | "moveComponent" | "restoreComponent";
      readonly component: ArcaReapplyIdRef;
      readonly target: ArcaReapplyPlacementTarget;
      readonly before: ArcaReapplyBlockRef;
      readonly after: ArcaReapplyBlockRef;
    }
  | {
      readonly kind: "detachComponent" | "tombstoneComponent";
      readonly component: ArcaReapplyIdRef;
    }
  | { readonly kind: "createRootText" }
  | {
      readonly kind: "insertInline";
      readonly text: ArcaReapplyIdRef;
      readonly pos: ArcaReapplyTextPos;
      readonly inlineKind: InlineKind;
      readonly value: CborValue;
    }
  | {
      readonly kind: "appendComment";
      readonly comment: ArcaReapplyIdRef;
      readonly body: string;
      readonly author: string | Uint8Array;
    }
  | {
      readonly kind: "setCommentStatus";
      readonly comment: ArcaReapplyIdRef;
      readonly status: CommentStatus;
    };

export type ArcaReapplySkipReason =
  | "noOp"
  | "targetTombstoned"
  | "targetMissing"
  | "unresolvedDependencies"
  | "quarantinedFork"
  | "invalidInput";

export interface ArcaReapplySkippedItem {
  readonly sourceIndex: number;
  readonly operationIndex: number | null;
  readonly reason: ArcaReapplySkipReason;
  readonly detail: string;
}

export interface ArcaSuccessorReapplyPlan {
  readonly planFormatVersion: number;
  readonly predecessorDocumentIdHex: string;
  readonly predecessorScopeIdHex: string;
  readonly predecessorStateHashHex: string;
  readonly successorDocumentIdHex: string;
  readonly successorScopeIdHex: string;
  readonly sourceChangeIdsHex: readonly string[];
  readonly steps: readonly ArcaReapplyStep[];
  readonly skipped: readonly ArcaReapplySkippedItem[];
}

const reapply_MAX_SNAPSHOT_BYTES_V1 = 64 * 1024 * 1024;
const reapply_MAX_TEXT_ANCHOR_BYTES_V1 = 1024;
const reapply_MAX_TYPE_ID_BYTES = 128;
const reapply_MAX_FIELD_NAME_BYTES = 64;
const reapply_MAX_MARK_KEY_BYTES = 128;
const reapply_MAX_MARK_VALUE_BYTES = 16 * 1024;
const reapply_LINK_URL_MAX_BYTES = 2048;
const reapply_LINK_TARGET_MAX_BYTES = 64;
const reapply_textEncoder = new TextEncoder();

const reapply_STEP_TAGS: Readonly<Record<ArcaReapplyStep["kind"], number>> = Object.freeze({
  insertText: 1,
  deleteText: 2,
  setMark: 3,
  clearMark: 4,
  createComment: 5,
  createComponent: 6,
  setField: 7,
  appendRegistryDefinitions: 8,
  attachComponent: 9,
  moveComponent: 10,
  detachComponent: 11,
  tombstoneComponent: 12,
  restoreComponent: 13,
  createRootText: 15,
  insertInline: 16,
  appendComment: 17,
  setCommentStatus: 18,
});

const reapply_BOUNDARY_MODE_CODES: Readonly<Record<MarkBoundaryMode, number>> = Object.freeze({
  Fixed: 0,
  Expanding: 1,
  Explicit: 2,
});

const reapply_SKIP_REASON_CODES: Readonly<Record<ArcaReapplySkipReason, number>> = Object.freeze({
  noOp: 0,
  targetTombstoned: 1,
  targetMissing: 2,
  unresolvedDependencies: 3,
  quarantinedFork: 4,
  invalidInput: 5,
});

const reapply_FLAG_MARK_KEYS: ReadonlySet<string> = new Set([
  "core.bold",
  "core.italic",
  "core.underline",
  "core.strikethrough",
  "core.code",
  "core.subscript",
  "core.superscript",
  "core.highlight",
  "core.kbd",
]);

const reapply_ASCII_MARK_MAX_BYTES: Readonly<Record<string, number>> = Object.freeze({
  "core.color": 64,
  "core.background-color": 64,
  "core.font-size": 32,
  "core.font-family": 256,
});

interface reapply_InlineFieldSpec {
  readonly name: string;
  readonly minBytes: number;
  readonly maxBytes: number;
  readonly required: boolean;
  readonly asciiToken?: boolean;
}

const reapply_INLINE_FIELDS: Readonly<Record<InlineKind, readonly reapply_InlineFieldSpec[]>> =
  Object.freeze({
    "core.mention": [
      { name: "ref", minBytes: 1, maxBytes: 512, required: true },
      { name: "label", minBytes: 0, maxBytes: 512, required: false },
    ],
    "core.date": [{ name: "value", minBytes: 1, maxBytes: 64, required: true }],
    "core.inline-equation": [{ name: "tex", minBytes: 0, maxBytes: 16384, required: true }],
    "core.footnote-reference": [
      { name: "identifier", minBytes: 1, maxBytes: 64, required: true, asciiToken: true },
    ],
  });

function reapply_structural(message: string): never {
  throw createArcaError("Structural", message);
}

function reapply_invalidRange(message: string): never {
  throw createArcaError("InvalidRange", message);
}

function reapply_invalidAnchor(message: string): never {
  throw createArcaError("InvalidAnchor", message);
}

const reapply_HEX32_RE = /^[0-9a-fA-F]{32}$/;
const reapply_HEX64_RE = /^[0-9a-fA-F]{64}$/;

/**
 * Parses a `"DocumentSealed"` Nack diagnostic string (`"successor_document_id=<hex>;successor_scope_id=<hex>[;sealed_state_hash=<hex>]"`)
 * into normalized lowercase hex fields, returning `null` if required fields are absent or malformed.
 */
export function parseDocumentSealedDiagnostic(
  diagnostic: string,
): ArcaDocumentSealedDiagnostic | null {
  const trimmed = diagnostic.startsWith("DocumentSealed:")
    ? diagnostic.slice("DocumentSealed:".length).trim()
    : diagnostic.trim();
  if (trimmed.length === 0) {
    return null;
  }
  let successorDocumentIdHex: string | null = null;
  let successorScopeIdHex: string | null = null;
  let sealedStateHashHex: string | null = null;

  for (const part of trimmed.split(";")) {
    const eqIdx = part.indexOf("=");
    if (eqIdx <= 0) {
      return null;
    }
    const key = part.slice(0, eqIdx).trim();
    const val = part.slice(eqIdx + 1).trim();
    if (key === "successor_document_id") {
      if (!reapply_HEX32_RE.test(val)) {
        return null;
      }
      successorDocumentIdHex = val.toLowerCase();
    } else if (key === "successor_scope_id") {
      if (!reapply_HEX32_RE.test(val)) {
        return null;
      }
      successorScopeIdHex = val.toLowerCase();
    } else if (key === "sealed_state_hash") {
      if (!reapply_HEX64_RE.test(val)) {
        return null;
      }
      sealedStateHashHex = val.toLowerCase();
    }
  }
  if (successorDocumentIdHex === null || successorScopeIdHex === null) {
    return null;
  }
  return Object.freeze({
    successorDocumentIdHex,
    successorScopeIdHex,
    sealedStateHashHex,
  });
}

function reapply_expectArray(
  value: CborValue,
  expectedLength: number | null,
  what: string,
): readonly CborValue[] {
  if (value.kind !== "array" || (expectedLength !== null && value.value.length !== expectedLength)) {
    reapply_structural(
      `${what} must be an array${expectedLength === null ? "" : ` of ${expectedLength} elements`}`,
    );
  }
  return value.value;
}

function reapply_expectArrayMin(
  value: CborValue,
  minLength: number,
  what: string,
): readonly CborValue[] {
  if (value.kind !== "array" || value.value.length < minLength) {
    reapply_structural(`${what} must be an array of at least ${minLength} elements`);
  }
  return value.value;
}

function reapply_expectText(value: CborValue, what: string): string {
  if (value.kind !== "text") {
    reapply_structural(`${what} must be text`);
  }
  return value.value;
}

function reapply_expectBytes(value: CborValue, what: string): Uint8Array {
  if (value.kind !== "bytes") {
    reapply_structural(`${what} must be a byte string`);
  }
  return new Uint8Array(value.value);
}

function reapply_expectSafeUint(value: CborValue, what: string): number {
  if (value.kind !== "uint") {
    reapply_structural(`${what} must be an unsigned integer`);
  }
  if (value.value > BigInt(Number.MAX_SAFE_INTEGER)) {
    reapply_invalidRange(`${what} exceeds safe integer range`);
  }
  return Number(value.value);
}

function reapply_expectU32(value: CborValue, what: string): number {
  if (value.kind !== "uint") {
    reapply_structural(`${what} must be an unsigned integer`);
  }
  if (value.value > 0xffff_ffffn) {
    reapply_invalidRange(`${what} exceeds uint32`);
  }
  return Number(value.value);
}

function reapply_checkU32Input(value: number, what: string): number {
  if (!Number.isInteger(value) || value < 0 || value > 0xffff_ffff) {
    reapply_invalidRange(`${what} must be a uint32 integer`);
  }
  return value;
}

function reapply_checkSafeUintInput(value: number, what: string): number {
  if (!Number.isSafeInteger(value) || value < 0) {
    reapply_invalidRange(`${what} must be a non-negative safe integer`);
  }
  return value;
}

function reapply_expectFixedIdHex(value: CborValue, expectedBytes: number, what: string): string {
  if (value.kind !== "bytes" || value.value.byteLength !== expectedBytes) {
    reapply_structural(`${what} must be a ${expectedBytes}-byte string`);
  }
  return bytesToLowerHex(value.value);
}

function reapply_encodeFixedId(hex: string, expectedBytes: number, what: string): CborValue {
  return Cbor.bytes(hexToFixedBytes(hex, expectedBytes, what));
}

function reapply_encodeAscendingHeads(headsHex: readonly string[], what: string): CborValue {
  const encoded: CborValue[] = [];
  let prevHex: string | null = null;
  for (const head of headsHex) {
    const bytes = hexToFixedBytes(head, 32, what);
    const norm = bytesToLowerHex(bytes);
    if (prevHex !== null && norm <= prevHex) {
      reapply_structural(`${what} must be strictly ascending`);
    }
    prevHex = norm;
    encoded.push(Cbor.bytes(bytes));
  }
  return Cbor.array(encoded);
}

function reapply_decodeAscendingHeads(value: CborValue, what: string): readonly string[] {
  const items = reapply_expectArray(value, null, what);
  const out: string[] = [];
  let prevHex: string | null = null;
  for (const item of items) {
    const hex = reapply_expectFixedIdHex(item, 32, what);
    if (prevHex !== null && hex <= prevHex) {
      reapply_structural(`${what} must be strictly ascending`);
    }
    prevHex = hex;
    out.push(hex);
  }
  return Object.freeze(out);
}

export function encodePredecessorLinkValue(link: ArcaPredecessorLink): CborValue {
  return Cbor.array([
    reapply_encodeFixedId(link.predecessorDocumentIdHex, 16, "predecessor-document-id"),
    reapply_encodeFixedId(link.predecessorScopeIdHex, 16, "predecessor-scope-id"),
    reapply_encodeFixedId(link.predecessorStateHashHex, 32, "predecessor-state-hash"),
    reapply_encodeAscendingHeads(link.predecessorHeadsHex, "predecessor-heads"),
  ]);
}

export function decodePredecessorLinkValue(value: CborValue): ArcaPredecessorLink {
  const items = reapply_expectArray(value, 4, "predecessor-link");
  return Object.freeze({
    predecessorDocumentIdHex: reapply_expectFixedIdHex(
      items[0]!,
      16,
      "predecessor-document-id",
    ),
    predecessorScopeIdHex: reapply_expectFixedIdHex(items[1]!, 16, "predecessor-scope-id"),
    predecessorStateHashHex: reapply_expectFixedIdHex(items[2]!, 32, "predecessor-state-hash"),
    predecessorHeadsHex: reapply_decodeAscendingHeads(items[3]!, "predecessor-heads"),
  });
}

export function encodePredecessorLink(link: ArcaPredecessorLink): Uint8Array {
  return encodeCborValue(encodePredecessorLinkValue(link));
}

export function decodePredecessorLink(bytes: Uint8Array): ArcaPredecessorLink {
  return decodePredecessorLinkValue(decodeCborRoot(bytes));
}

export function encodeDocumentSealValue(seal: ArcaDocumentSeal): CborValue {
  return Cbor.array([
    reapply_encodeFixedId(seal.successorDocumentIdHex, 16, "successor-document-id"),
    reapply_encodeFixedId(seal.successorScopeIdHex, 16, "successor-scope-id"),
    reapply_encodeFixedId(seal.sealedStateHashHex, 32, "sealed-state-hash"),
    reapply_encodeAscendingHeads(seal.sealedHeadsHex, "sealed-heads"),
  ]);
}

export function decodeDocumentSealValue(value: CborValue): ArcaDocumentSeal {
  const items = reapply_expectArray(value, 4, "seal-link");
  return Object.freeze({
    successorDocumentIdHex: reapply_expectFixedIdHex(items[0]!, 16, "successor-document-id"),
    successorScopeIdHex: reapply_expectFixedIdHex(items[1]!, 16, "successor-scope-id"),
    sealedStateHashHex: reapply_expectFixedIdHex(items[2]!, 32, "sealed-state-hash"),
    sealedHeadsHex: reapply_decodeAscendingHeads(items[3]!, "sealed-heads"),
  });
}

export function encodeDocumentSeal(seal: ArcaDocumentSeal): Uint8Array {
  return encodeCborValue(encodeDocumentSealValue(seal));
}

export function decodeDocumentSeal(bytes: Uint8Array): ArcaDocumentSeal {
  return decodeDocumentSealValue(decodeCborRoot(bytes));
}

function reapply_encodeIdPairList(
  entries: ReadonlyMap<string, string>,
  what: string,
): CborValue {
  const normalized: Array<readonly [string, Uint8Array, Uint8Array]> = [];
  for (const [oldHex, newHex] of entries.entries()) {
    const oldBytes = hexToFixedBytes(oldHex, 16, `${what} old id`);
    const newBytes = hexToFixedBytes(newHex, 16, `${what} new id`);
    normalized.push([bytesToLowerHex(oldBytes), oldBytes, newBytes]);
  }
  normalized.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  for (let i = 1; i < normalized.length; i += 1) {
    if (normalized[i - 1]![0] === normalized[i]![0]) {
      reapply_structural(`${what} contains duplicate predecessor id`);
    }
  }
  return Cbor.array(
    normalized.map(([, oldBytes, newBytes]) =>
      Cbor.array([Cbor.bytes(oldBytes), Cbor.bytes(newBytes)]),
    ),
  );
}

function reapply_decodeIdPairMap(
  value: CborValue,
  what: string,
): ReadonlyMap<string, string> {
  const items = reapply_expectArray(value, null, what);
  const out = new Map<string, string>();
  let prevOldHex: string | null = null;
  for (let i = 0; i < items.length; i += 1) {
    const pair = reapply_expectArray(items[i]!, 2, `${what}[${i}]`);
    const oldHex = reapply_expectFixedIdHex(pair[0]!, 16, `${what}[${i}].old`);
    const newHex = reapply_expectFixedIdHex(pair[1]!, 16, `${what}[${i}].new`);
    if (prevOldHex !== null && oldHex <= prevOldHex) {
      reapply_structural(`${what} must be strictly ascending by old id`);
    }
    prevOldHex = oldHex;
    out.set(oldHex, newHex);
  }
  return out;
}

/** Encodes a canonical `ArcaSuccessorIdMap` (`successor-id-map`, `ADR-0029` Addition A) as a `CborValue`. */
export function encodeSuccessorIdMapValue(map: ArcaSuccessorIdMap): CborValue {
  if (map.version !== SUCCESSOR_ID_MAP_VERSION) {
    reapply_structural(
      `successor-id-map version must be ${SUCCESSOR_ID_MAP_VERSION}`,
    );
  }
  const runEntries: Array<
    readonly [string, Uint8Array, readonly ArcaSeedTextRunSpan[]]
  > = [];
  for (const [textIdHex, spans] of map.seedTextRuns.entries()) {
    const textBytes = hexToFixedBytes(textIdHex, 16, "successor-seed-text-id");
    runEntries.push([bytesToLowerHex(textBytes), textBytes, spans]);
  }
  runEntries.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  for (let i = 1; i < runEntries.length; i += 1) {
    if (runEntries[i - 1]![0] === runEntries[i]![0]) {
      reapply_structural("successor-id-map seed-text-runs repeats text-id");
    }
  }
  const encodedRuns = runEntries.map(([, textBytes, spans]) => {
    let prevEnd: number | null = null;
    const encodedSpans = spans.map((span) => {
      const startScalar = reapply_checkSafeUintInput(
        span.startScalar,
        "seed-text-run-start",
      );
      const scalarLen = reapply_checkSafeUintInput(
        span.scalarLen,
        "seed-text-run-len",
      );
      if (scalarLen < 1) {
        reapply_structural("seed-text-run scalar_len must be at least 1");
      }
      if (prevEnd !== null && startScalar < prevEnd) {
        reapply_structural(
          "successor-id-map seed-text-runs spans must be ascending and non-overlapping",
        );
      }
      const spanEnd = startScalar + scalarLen;
      if (!Number.isSafeInteger(spanEnd)) {
        reapply_structural("seed-text-run span end overflows safe integer");
      }
      prevEnd = spanEnd;
      const actorBytes = hexToFixedBytes(
        span.operationId.actorIdHex,
        16,
        "seed-text-run-actor",
      );
      const actorSeq = reapply_checkSafeUintInput(
        span.operationId.actorSequence,
        "seed-text-run-sequence",
      );
      if (actorSeq < 1) {
        reapply_structural("seed-text-run actor_sequence must be at least 1");
      }
      const opIndex = reapply_checkU32Input(
        span.operationId.operationIndex,
        "seed-text-run-op-index",
      );
      return Cbor.array([
        Cbor.uint(startScalar),
        Cbor.uint(scalarLen),
        Cbor.array([
          Cbor.bytes(actorBytes),
          Cbor.uint(actorSeq),
          Cbor.uint(opIndex),
        ]),
      ]);
    });
    return Cbor.array([Cbor.bytes(textBytes), Cbor.array(encodedSpans)]);
  });
  return Cbor.array([
    Cbor.uint(SUCCESSOR_ID_MAP_VERSION),
    reapply_encodeIdPairList(map.components, "successor-id-map.components"),
    reapply_encodeIdPairList(map.texts, "successor-id-map.texts"),
    reapply_encodeIdPairList(map.comments, "successor-id-map.comments"),
    Cbor.array(encodedRuns),
  ]);
}

/** Strictly decodes a canonical `successor-id-map` (`ADR-0029` Addition A) from a `CborValue`. */
export function decodeSuccessorIdMapValue(value: CborValue): ArcaSuccessorIdMap {
  const items = reapply_expectArray(value, 5, "successor-id-map");
  const version = reapply_expectSafeUint(items[0]!, "successor-id-map-version");
  if (version !== SUCCESSOR_ID_MAP_VERSION) {
    reapply_structural(
      `successor-id-map version must be ${SUCCESSOR_ID_MAP_VERSION}`,
    );
  }
  const components = reapply_decodeIdPairMap(
    items[1]!,
    "successor-id-map.components",
  );
  const texts = reapply_decodeIdPairMap(items[2]!, "successor-id-map.texts");
  const comments = reapply_decodeIdPairMap(
    items[3]!,
    "successor-id-map.comments",
  );
  const rawRuns = reapply_expectArray(
    items[4]!,
    null,
    "successor-id-map.seed-text-runs",
  );
  const seedTextRuns = new Map<string, readonly ArcaSeedTextRunSpan[]>();
  let prevRunTextHex: string | null = null;
  for (let i = 0; i < rawRuns.length; i += 1) {
    const pair = reapply_expectArray(
      rawRuns[i]!,
      2,
      `successor-seed-text-runs[${i}]`,
    );
    const textIdHex = reapply_expectFixedIdHex(
      pair[0]!,
      16,
      `successor-seed-text-runs[${i}].text-id`,
    );
    if (prevRunTextHex !== null && textIdHex <= prevRunTextHex) {
      reapply_structural(
        "successor-id-map seed-text-runs must be strictly ascending by text-id",
      );
    }
    prevRunTextHex = textIdHex;
    const rawSpans = reapply_expectArray(
      pair[1]!,
      null,
      `successor-seed-text-runs[${i}].spans`,
    );
    const spans: ArcaSeedTextRunSpan[] = [];
    let prevEnd: number | null = null;
    for (let j = 0; j < rawSpans.length; j += 1) {
      const spanTuple = reapply_expectArray(
        rawSpans[j]!,
        3,
        `seed-text-run-span[${j}]`,
      );
      const startScalar = reapply_expectSafeUint(
        spanTuple[0]!,
        "seed-text-run-start",
      );
      const scalarLen = reapply_expectSafeUint(
        spanTuple[1]!,
        "seed-text-run-len",
      );
      if (scalarLen < 1) {
        reapply_structural("seed-text-run scalar_len must be at least 1");
      }
      if (prevEnd !== null && startScalar < prevEnd) {
        reapply_structural(
          "successor-id-map seed-text-runs spans must be ascending and non-overlapping",
        );
      }
      const spanEnd = startScalar + scalarLen;
      if (!Number.isSafeInteger(spanEnd)) {
        reapply_structural("seed-text-run span end overflows safe integer");
      }
      prevEnd = spanEnd;
      const rawOp = reapply_expectArray(spanTuple[2]!, 3, "seed-text-run-op-id");
      const actorIdHex = reapply_expectFixedIdHex(
        rawOp[0]!,
        16,
        "seed-text-run-actor",
      );
      const actorSequence = reapply_expectSafeUint(
        rawOp[1]!,
        "seed-text-run-sequence",
      );
      if (actorSequence < 1) {
        reapply_structural("seed-text-run actor_sequence must be at least 1");
      }
      const operationIndex = reapply_expectU32(
        rawOp[2]!,
        "seed-text-run-op-index",
      );
      spans.push(
        Object.freeze({
          startScalar,
          scalarLen,
          operationId: Object.freeze({
            actorIdHex,
            actorSequence,
            operationIndex,
          }),
        }),
      );
    }
    seedTextRuns.set(textIdHex, Object.freeze(spans));
  }
  return Object.freeze({
    version,
    components,
    texts,
    comments,
    seedTextRuns,
  });
}

/** Encodes a canonical `ArcaSuccessorIdMap` to deterministic CBOR bytes. */
export function encodeSuccessorIdMap(map: ArcaSuccessorIdMap): Uint8Array {
  return encodeCborValue(encodeSuccessorIdMapValue(map));
}

/** Strictly decodes a canonical `successor-id-map` CBOR byte slice (100% WASM-free). */
export function decodeSuccessorIdMap(bytes: Uint8Array): ArcaSuccessorIdMap {
  return decodeSuccessorIdMapValue(decodeCborRoot(bytes));
}

function reapply_decodeTextAnchorTextIdHex(anchorBytes: Uint8Array): string {
  if (anchorBytes.byteLength === 0 || anchorBytes.byteLength > reapply_MAX_TEXT_ANCHOR_BYTES_V1) {
    reapply_invalidAnchor("invalid text-anchor byte length");
  }
  let root: CborValue;
  try {
    root = decodeCborRoot(anchorBytes);
  } catch {
    reapply_invalidAnchor("invalid canonical CBOR in text-anchor");
  }
  if (root.kind !== "array" || root.value.length !== 4) {
    reapply_invalidAnchor("text-anchor must be a 4-element array");
  }
  const [textIdVal, leftVal, rightVal, assocVal] = root.value;
  if (textIdVal?.kind !== "bytes" || textIdVal.value.byteLength !== 16) {
    reapply_invalidAnchor("text-anchor text_id must be 16 bytes");
  }
  reapply_validateAtomRef(leftVal!);
  reapply_validateAtomRef(rightVal!);
  if (assocVal?.kind !== "uint" || (assocVal.value !== 0n && assocVal.value !== 1n)) {
    reapply_invalidAnchor("text-anchor association must be 0 or 1");
  }
  return bytesToLowerHex(textIdVal.value);
}

function reapply_validateAtomRef(value: CborValue): void {
  if (value.kind !== "array" || value.value.length < 1) {
    reapply_invalidAnchor("atom-ref must be a non-empty array");
  }
  const tagVal = value.value[0]!;
  if (tagVal.kind !== "uint") {
    reapply_invalidAnchor("atom-ref tag must be uint");
  }
  if ((tagVal.value === 0n || tagVal.value === 1n) && value.value.length === 1) {
    return;
  }
  if (tagVal.value === 2n && value.value.length === 2) {
    const atomId = value.value[1]!;
    if (atomId.kind !== "array" || atomId.value.length !== 2) {
      reapply_invalidAnchor("atom-id must be a 2-element array");
    }
    const [opId, offsetVal] = atomId.value;
    if (opId?.kind !== "array" || opId.value.length !== 3) {
      reapply_invalidAnchor("operation-id must be a 3-element array");
    }
    const [actorVal, seqVal, opIdxVal] = opId.value;
    if (
      actorVal?.kind !== "bytes" ||
      actorVal.value.byteLength !== 16 ||
      seqVal?.kind !== "uint" ||
      seqVal.value < 1n ||
      seqVal.value > 0xffff_ffff_ffff_ffffn ||
      opIdxVal?.kind !== "uint" ||
      opIdxVal.value > 0xffff_ffffn ||
      offsetVal?.kind !== "uint" ||
      offsetVal.value > 0xffff_ffffn
    ) {
      reapply_invalidAnchor("invalid atom-id fields in text-anchor");
    }
    return;
  }
  reapply_invalidAnchor("invalid atom-ref shape");
}

function reapply_validateTypeId(typeId: string): void {
  const byteLen = reapply_textEncoder.encode(typeId).byteLength;
  if (byteLen < 1 || byteLen > reapply_MAX_TYPE_ID_BYTES) {
    reapply_structural(`type-id must be 1 to ${reapply_MAX_TYPE_ID_BYTES} bytes`);
  }
}

function reapply_validateFieldName(name: string): void {
  const byteLen = reapply_textEncoder.encode(name).byteLength;
  if (byteLen < 1 || byteLen > reapply_MAX_FIELD_NAME_BYTES) {
    reapply_structural(`field-name must be 1 to ${reapply_MAX_FIELD_NAME_BYTES} bytes`);
  }
}

const reapply_MAX_MANIFEST_SCHEMA_DEPTH = 32;
const reapply_MAX_MANIFEST_VALUE_BOUND = 65_536n;
const reapply_MAX_MANIFEST_KEY_BOUND = 512n;
const reapply_MANIFEST_REQUIRED_KEYS: readonly string[] = [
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
const reapply_MANIFEST_TEXT_FORMATS = new Set<string>([
  "decimal",
  "positive_decimal",
  "signed_decimal",
  "decimal_percent",
  "ascii",
  "ascii_token",
]);

function reapply_expectTextMap(value: CborValue, what: string): Map<string, CborValue> {
  if (value.kind !== "map") {
    reapply_structural(`${what} must be a map`);
  }
  const map = new Map<string, CborValue>();
  for (const [k, v] of value.value) {
    if (k.kind !== "text") {
      reapply_structural(`${what} keys must be text`);
    }
    if (map.has(k.value)) {
      reapply_structural(`${what} repeats key ${k.value}`);
    }
    map.set(k.value, v);
  }
  return map;
}

function reapply_expectExactKeys(
  map: Map<string, CborValue>,
  expected: readonly string[],
  what: string,
): void {
  if (map.size !== expected.length || expected.some((k) => !map.has(k))) {
    reapply_structural(`${what} has invalid key set`);
  }
}

function reapply_validateDefinitionKeyShape(value: CborValue, what: string): void {
  const map = reapply_expectTextMap(value, what);
  reapply_expectExactKeys(map, ["schema_version", "type_id"], what);
  const typeId = reapply_expectText(map.get("type_id")!, `${what}.type_id`);
  reapply_validateTypeId(typeId);
  const verVal = map.get("schema_version")!;
  if (verVal.kind !== "uint" || verVal.value < 1n || verVal.value > 0xffff_ffffn) {
    reapply_structural(`${what}.schema_version must be 1 to 4294967295`);
  }
}

function reapply_validateValueSchemaShape(value: CborValue, depth: number, what: string): void {
  if (depth > reapply_MAX_MANIFEST_SCHEMA_DEPTH) {
    reapply_structural(`${what} exceeds maximum schema depth`);
  }
  const map = reapply_expectTextMap(value, what);
  const typeVal = map.get("type");
  if (typeVal === undefined || typeVal.kind !== "text") {
    reapply_structural(`${what}.type must be text`);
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
      reapply_structural(`${what} has unknown schema type ${typeVal.value}`);
  }
  for (const key of map.keys()) {
    if (key !== "type" && !required.includes(key) && !optional.includes(key)) {
      reapply_structural(`${what} has unexpected value-schema key ${key}`);
    }
  }
  for (const req of required) {
    if (!map.has(req)) {
      reapply_structural(`${what} lacks required key ${req}`);
    }
  }
  const checkBound = (key: string): void => {
    const raw = map.get(key);
    if (raw !== undefined) {
      if (raw.kind !== "uint" || raw.value > reapply_MAX_MANIFEST_VALUE_BOUND) {
        reapply_structural(`${what}.${key} must be uint <= 65536`);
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
              reapply_structural(`${what}.${k} overflows i64`);
            }
          } else if (raw.kind === "nint") {
            if (raw.value < -0x8000_0000_0000_0000n) {
              reapply_structural(`${what}.${k} underflows i64`);
            }
          } else {
            reapply_structural(`${what}.${k} must be an integer`);
          }
        }
      }
      break;
    case "text": {
      checkBound("max_bytes");
      const rawEnum = map.get("enum");
      if (rawEnum !== undefined) {
        const items = reapply_expectArrayMin(rawEnum, 1, `${what}.enum`);
        for (let i = 0; i < items.length; i += 1) {
          reapply_expectText(items[i]!, `${what}.enum[${i}]`);
        }
      }
      const rawFmt = map.get("format");
      if (rawFmt !== undefined) {
        const fmt = reapply_expectText(rawFmt, `${what}.format`);
        if (!reapply_MANIFEST_TEXT_FORMATS.has(fmt)) {
          reapply_structural(`${what}.format is unknown`);
        }
      }
      break;
    }
    case "bytes": {
      const rawExact = map.get("exact_size");
      if (rawExact !== undefined) {
        if (rawExact.kind !== "uint" || rawExact.value > 0xffff_ffff_ffff_ffffn) {
          reapply_structural(`${what}.exact_size must be uint64`);
        }
      }
      checkBound("max_bytes");
      break;
    }
    case "array":
      reapply_validateValueSchemaShape(map.get("items")!, depth + 1, `${what}.items`);
      checkBound("max_items");
      break;
    case "record": {
      const fieldsMap = reapply_expectTextMap(map.get("fields")!, `${what}.fields`);
      for (const [fk, fv] of fieldsMap) {
        const fmap = reapply_expectTextMap(fv, `${what}.fields.${fk}`);
        reapply_expectExactKeys(fmap, ["optional", "schema"], `${what}.fields.${fk}`);
        if (fmap.get("optional")!.kind !== "bool") {
          reapply_structural(`${what}.fields.${fk}.optional must be bool`);
        }
        reapply_validateValueSchemaShape(
          fmap.get("schema")!,
          depth + 1,
          `${what}.fields.${fk}.schema`,
        );
      }
      const openVal = map.get("open");
      if (openVal !== undefined && (openVal.kind !== "bool" || openVal.value !== true)) {
        reapply_structural(`${what}.open must be true when present`);
      }
      break;
    }
    case "one_of": {
      const opts = reapply_expectArrayMin(map.get("options")!, 2, `${what}.options`);
      for (let i = 0; i < opts.length; i += 1) {
        reapply_validateValueSchemaShape(opts[i]!, depth + 1, `${what}.options[${i}]`);
      }
      break;
    }
  }
}

function reapply_validateKeySchemaShape(value: CborValue, what: string): void {
  const map = reapply_expectTextMap(value, what);
  reapply_expectExactKeys(map, ["max_bytes", "type"], what);
  if (reapply_expectText(map.get("type")!, `${what}.type`) !== "text") {
    reapply_structural(`${what}.type must equal "text"`);
  }
  const mb = map.get("max_bytes")!;
  if (mb.kind !== "uint" || mb.value > reapply_MAX_MANIFEST_KEY_BOUND) {
    reapply_structural(`${what}.max_bytes must be uint <= 512`);
  }
}

function reapply_validateComponentFieldShape(value: CborValue, what: string): void {
  const map = reapply_expectTextMap(value, what);
  const kindVal = map.get("kind");
  if (kindVal === undefined || kindVal.kind !== "text") {
    reapply_structural(`${what}.kind must be text`);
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
          reapply_structural(`${what} missing required key ${req}`);
        }
      }
      for (const key of map.keys()) {
        if (
          !requiredKeys.includes(key) &&
          key !== "allowed_marks" &&
          key !== "allowed_inlines"
        ) {
          reapply_structural(`${what} has unknown key ${key}`);
        }
      }
      if (
        reapply_expectText(map.get("state_class")!, `${what}.state_class`) !== "replicated" ||
        reapply_expectText(map.get("primitive")!, `${what}.primitive`) !== "RText" ||
        map.get("required")!.kind !== "bool"
      ) {
        reapply_structural(`${what} has invalid owned_resource shape`);
      }
      const policy = reapply_expectText(map.get("text_policy")!, `${what}.text_policy`);
      if (policy !== "rich" && policy !== "plain") {
        reapply_structural(`${what}.text_policy must be rich or plain`);
      }
      const allowedMarksVal = map.get("allowed_marks");
      if (allowedMarksVal !== undefined) {
        if (policy === "plain") {
          reapply_structural(`${what}.allowed_marks is forbidden on text_policy plain`);
        }
        const marks = reapply_expectArray(allowedMarksVal, null, `${what}.allowed_marks`);
        const seenMarks = new Set<string>();
        for (let i = 0; i < marks.length; i += 1) {
          const mk = reapply_expectText(marks[i]!, `${what}.allowed_marks[${i}]`);
          if (
            !(SCOPE_POLICY_MARK_CATALOG_KEYS as readonly string[]).includes(mk) ||
            seenMarks.has(mk)
          ) {
            reapply_structural(`${what}.allowed_marks has invalid or duplicate mark key`);
          }
          seenMarks.add(mk);
        }
      }
      const allowedInlinesVal = map.get("allowed_inlines");
      if (allowedInlinesVal !== undefined) {
        if (policy === "plain") {
          reapply_structural(`${what}.allowed_inlines is forbidden on text_policy plain`);
        }
        const inlines = reapply_expectArray(allowedInlinesVal, null, `${what}.allowed_inlines`);
        const seenInlines = new Set<string>();
        for (let i = 0; i < inlines.length; i += 1) {
          const ik = reapply_expectText(inlines[i]!, `${what}.allowed_inlines[${i}]`);
          if (
            !(INLINE_KINDS as readonly string[]).includes(ik) ||
            seenInlines.has(ik)
          ) {
            reapply_structural(`${what}.allowed_inlines has invalid or duplicate inline kind`);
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
          reapply_structural(`${what} missing required key ${req}`);
        }
      }
      for (const key of map.keys()) {
        if (!requiredKeys.includes(key) && key !== "unique_among_siblings") {
          reapply_structural(`${what} has unknown key ${key}`);
        }
      }
      const reqNode = map.get("required")!;
      const immNode = map.get("immutable")!;
      if (
        reapply_expectText(map.get("state_class")!, `${what}.state_class`) !== "replicated" ||
        reqNode.kind !== "bool" ||
        immNode.kind !== "bool"
      ) {
        reapply_structural(`${what} has invalid profile_state shape`);
      }
      const uniqueVal = map.get("unique_among_siblings");
      if (uniqueVal !== undefined) {
        if (uniqueVal.kind !== "bool") {
          reapply_structural(`${what}.unique_among_siblings must be bool`);
        }
        if (uniqueVal.value && !(reqNode.value && immNode.value)) {
          reapply_structural(
            `${what}.unique_among_siblings requires required=true and immutable=true`,
          );
        }
      }
      reapply_validateValueSchemaShape(map.get("value_schema")!, 1, `${what}.value_schema`);
      return;
    }
    case "profile_map": {
      reapply_expectExactKeys(
        map,
        ["key_schema", "kind", "required", "state_class", "value_schema"],
        what,
      );
      const req = map.get("required")!;
      if (
        reapply_expectText(map.get("state_class")!, `${what}.state_class`) !== "replicated" ||
        req.kind !== "bool" ||
        req.value !== false
      ) {
        reapply_structural(`${what} has invalid profile_map shape`);
      }
      reapply_validateKeySchemaShape(map.get("key_schema")!, `${what}.key_schema`);
      reapply_validateValueSchemaShape(map.get("value_schema")!, 1, `${what}.value_schema`);
      return;
    }
    case "reference": {
      reapply_expectExactKeys(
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
        reapply_expectText(map.get("state_class")!, `${what}.state_class`) !== "replicated" ||
        map.get("required")!.kind !== "bool" ||
        map.get("immutable")!.kind !== "bool"
      ) {
        reapply_structural(`${what} has invalid reference shape`);
      }
      const integrity = reapply_expectText(map.get("integrity")!, `${what}.integrity`);
      if (integrity !== "strong_local" && integrity !== "soft_loadable") {
        reapply_structural(`${what}.integrity is invalid`);
      }
      const scopePolicy = reapply_expectText(map.get("scope_policy")!, `${what}.scope_policy`);
      if (scopePolicy !== "same_scope" && scopePolicy !== "same_document") {
        reapply_structural(`${what}.scope_policy is invalid`);
      }
      const targets = reapply_expectArrayMin(
        map.get("target_definitions")!,
        1,
        `${what}.target_definitions`,
      );
      for (let i = 0; i < targets.length; i += 1) {
        reapply_validateDefinitionKeyShape(targets[i]!, `${what}.target_definitions[${i}]`);
      }
      return;
    }
    case "local": {
      reapply_expectExactKeys(map, ["kind", "required", "state_class"], what);
      if (map.get("required")!.kind !== "bool") {
        reapply_structural(`${what}.required must be bool`);
      }
      const sc = reapply_expectText(map.get("state_class")!, `${what}.state_class`);
      if (sc !== "derived" && sc !== "user_scoped" && sc !== "presence") {
        reapply_structural(`${what}.state_class is invalid`);
      }
      return;
    }
    default:
      reapply_structural(`${what}.kind is unknown`);
  }
}

function reapply_validateComponentDefinitionV1Shape(value: CborValue, what: string): void {
  const map = reapply_expectTextMap(value, what);
  for (const req of reapply_MANIFEST_REQUIRED_KEYS) {
    if (!map.has(req)) {
      reapply_structural(`${what} missing required key ${req}`);
    }
  }
  for (const key of map.keys()) {
    if (key !== "root_placeable" && !reapply_MANIFEST_REQUIRED_KEYS.includes(key)) {
      reapply_structural(`${what} has unknown key ${key}`);
    }
  }
  const mf = map.get("manifest_format")!;
  if (mf.kind !== "uint" || mf.value !== 1n) {
    reapply_structural(`${what}.manifest_format must equal 1`);
  }
  reapply_validateTypeId(reapply_expectText(map.get("type_id")!, `${what}.type_id`));
  const sv = map.get("schema_version")!;
  if (sv.kind !== "uint" || sv.value < 1n || sv.value > 0xffff_ffffn) {
    reapply_structural(`${what}.schema_version must be 1 to 4294967295`);
  }
  reapply_validateTypeId(reapply_expectText(map.get("state_profile")!, `${what}.state_profile`));

  const fieldsMap = reapply_expectTextMap(map.get("fields")!, `${what}.fields`);
  for (const [fname, fval] of fieldsMap) {
    reapply_validateFieldName(fname);
    reapply_validateComponentFieldShape(fval, `${what}.fields.${fname}`);
  }

  const slotsMap = reapply_expectTextMap(map.get("slots")!, `${what}.slots`);
  for (const [sname, sval] of slotsMap) {
    reapply_validateFieldName(sname);
    const smap = reapply_expectTextMap(sval, `${what}.slots.${sname}`);
    const hasFamily = smap.has("slot_family");
    const hasCaps = smap.has("allowed_capabilities");
    for (const req of ["allowed_definitions", "max", "min"]) {
      if (!smap.has(req)) {
        reapply_structural(`${what}.slots.${sname} missing required key ${req}`);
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
        reapply_structural(`${what}.slots.${sname} has unknown key ${k}`);
      }
    }
    const allowed = reapply_expectArray(
      smap.get("allowed_definitions")!,
      null,
      `${what}.slots.${sname}.allowed_definitions`,
    );
    if (allowed.length > 64) {
      reapply_structural(`${what}.slots.${sname}.allowed_definitions exceeds 64 entries`);
    }
    for (let i = 0; i < allowed.length; i += 1) {
      reapply_validateDefinitionKeyShape(
        allowed[i]!,
        `${what}.slots.${sname}.allowed_definitions[${i}]`,
      );
    }
    let capCount = 0;
    if (hasCaps) {
      const caps = reapply_expectArrayMin(
        smap.get("allowed_capabilities")!,
        1,
        `${what}.slots.${sname}.allowed_capabilities`,
      );
      if (caps.length > 64) {
        reapply_structural(`${what}.slots.${sname}.allowed_capabilities exceeds 64 entries`);
      }
      const seenCaps = new Set<string>();
      for (let i = 0; i < caps.length; i += 1) {
        const cap = reapply_expectText(
          caps[i]!,
          `${what}.slots.${sname}.allowed_capabilities[${i}]`,
        );
        reapply_validateTypeId(cap);
        if (seenCaps.has(cap)) {
          reapply_structural(`${what}.slots.${sname}.allowed_capabilities entries must be unique`);
        }
        seenCaps.add(cap);
      }
      capCount = caps.length;
    }
    if (allowed.length === 0 && capCount === 0) {
      reapply_structural(
        `${what}.slots.${sname} requires non-empty allowed_definitions or allowed_capabilities`,
      );
    }
    const minVal = smap.get("min")!;
    if (minVal.kind !== "uint" || minVal.value > 0xffff_ffff_ffff_ffffn) {
      reapply_structural(`${what}.slots.${sname}.min must be uint64`);
    }
    const maxVal = smap.get("max")!;
    if (maxVal.kind !== "null" && (maxVal.kind !== "uint" || maxVal.value > 0xffff_ffff_ffff_ffffn)) {
      reapply_structural(`${what}.slots.${sname}.max must be uint64 or null`);
    }
    if (hasFamily) {
      const fmap = reapply_expectTextMap(
        smap.get("slot_family")!,
        `${what}.slots.${sname}.slot_family`,
      );
      reapply_expectExactKeys(
        fmap,
        ["key_definition", "key_slot", "prefix"],
        `${what}.slots.${sname}.slot_family`,
      );
      if (reapply_expectText(fmap.get("prefix")!, `${what}.slot_family.prefix`) !== "cell") {
        reapply_structural(`${what}.slot_family.prefix must equal "cell"`);
      }
      reapply_validateFieldName(
        reapply_expectText(fmap.get("key_slot")!, `${what}.slot_family.key_slot`),
      );
      reapply_validateDefinitionKeyShape(
        fmap.get("key_definition")!,
        `${what}.slot_family.key_definition`,
      );
    }
  }

  const commands = reapply_expectArray(map.get("commands")!, null, `${what}.commands`);
  for (let i = 0; i < commands.length; i += 1) {
    const cmap = reapply_expectTextMap(commands[i]!, `${what}.commands[${i}]`);
    reapply_expectExactKeys(
      cmap,
      ["atomic", "name", "runtime_command"],
      `${what}.commands[${i}]`,
    );
    reapply_validateFieldName(
      reapply_expectText(cmap.get("name")!, `${what}.commands[${i}].name`),
    );
    reapply_expectText(cmap.get("runtime_command")!, `${what}.commands[${i}].runtime_command`);
    const atomicVal = cmap.get("atomic")!;
    if (atomicVal.kind !== "bool" || atomicVal.value !== true) {
      reapply_structural(`${what}.commands[${i}].atomic must equal true`);
    }
  }

  const anchors = reapply_expectArray(map.get("anchors")!, null, `${what}.anchors`);
  for (let i = 0; i < anchors.length; i += 1) {
    const anc = reapply_expectText(anchors[i]!, `${what}.anchors[${i}]`);
    if (anc !== "text_point" && anc !== "text_range") {
      reapply_structural(`${what}.anchors[${i}] is invalid`);
    }
  }

  const caps = reapply_expectArray(map.get("capabilities")!, null, `${what}.capabilities`);
  for (let i = 0; i < caps.length; i += 1) {
    reapply_expectText(caps[i]!, `${what}.capabilities[${i}]`);
  }

  if (
    reapply_expectText(map.get("migration_policy")!, `${what}.migration_policy`) !== "explicit_only"
  ) {
    reapply_structural(`${what}.migration_policy must equal "explicit_only"`);
  }
  const rp = map.get("root_placeable");
  if (rp !== undefined && rp.kind !== "bool") {
    reapply_structural(`${what}.root_placeable must be bool`);
  }
}

function reapply_validateMark(key: string, value: CborValue | null): void {
  const keyBytes = reapply_textEncoder.encode(key);
  if (keyBytes.byteLength === 0 || keyBytes.byteLength > reapply_MAX_MARK_KEY_BYTES) {
    reapply_invalidRange("invalid mark key length");
  }
  const isFlag = reapply_FLAG_MARK_KEYS.has(key);
  const asciiMax = Object.prototype.hasOwnProperty.call(reapply_ASCII_MARK_MAX_BYTES, key)
    ? reapply_ASCII_MARK_MAX_BYTES[key]
    : undefined;
  const isLink = key === "core.link";

  if (!isFlag && asciiMax === undefined && !isLink) {
    reapply_invalidRange(`mark key outside catalog or deferred: ${key}`);
  }
  if (value === null) {
    // ClearMark is valid for every active catalog key.
    return;
  }
  if (encodeCborValue(value).byteLength > reapply_MAX_MARK_VALUE_BYTES) {
    reapply_invalidRange("mark value exceeds 16 KiB canonical CBOR limit");
  }
  if (isFlag) {
    if (value.kind !== "bool" || value.value !== true) {
      reapply_invalidRange(`flag mark ${key} requires boolean true`);
    }
    return;
  }
  if (asciiMax !== undefined) {
    if (value.kind !== "text") {
      reapply_invalidRange(`mark ${key} requires ASCII text`);
    }
    const bytes = reapply_textEncoder.encode(value.value);
    if (
      bytes.byteLength < 1 ||
      bytes.byteLength > asciiMax ||
      bytes.some((b) => b < 0x20 || b > 0x7e)
    ) {
      reapply_invalidRange(`mark ${key} value violates ASCII text bounds`);
    }
    return;
  }
  // core.link
  if (value.kind !== "map") {
    reapply_invalidRange("core.link value must be a map");
  }
  let hasUrl = false;
  let hasTarget = false;
  for (const [mk, mv] of value.value) {
    if (mk.kind !== "text" || mv.kind !== "text") {
      reapply_invalidRange("core.link entries must have text keys and text values");
    }
    const entryBytes = reapply_textEncoder.encode(mv.value).byteLength;
    if (mk.value === "url") {
      if (hasUrl || entryBytes < 1 || entryBytes > reapply_LINK_URL_MAX_BYTES) {
        reapply_invalidRange("invalid core.link url");
      }
      hasUrl = true;
    } else if (mk.value === "target") {
      if (hasTarget || entryBytes < 1 || entryBytes > reapply_LINK_TARGET_MAX_BYTES) {
        reapply_invalidRange("invalid core.link target");
      }
      hasTarget = true;
    } else {
      reapply_invalidRange(`unknown core.link key ${mk.value}`);
    }
  }
  if (!hasUrl) {
    reapply_invalidRange("core.link requires url");
  }
}

function reapply_validateInline(inlineKind: string, value: CborValue): InlineKind {
  const kind = (INLINE_KINDS as readonly string[]).find((c) => c === inlineKind);
  if (kind === undefined) {
    reapply_invalidRange(`${inlineKind} is not a supported inline kind`);
  }
  const typedKind = kind as InlineKind;
  if (value.kind !== "map") {
    reapply_invalidRange(`${typedKind}: inline value must be a map`);
  }
  const specs = reapply_INLINE_FIELDS[typedKind];
  const seen = new Set<string>();
  for (const [k, v] of value.value) {
    if (k.kind !== "text" || v.kind !== "text") {
      reapply_invalidRange(`${typedKind}: inline value takes text keys and text values`);
    }
    const spec = specs.find((s) => s.name === k.value);
    if (spec === undefined || seen.has(k.value)) {
      reapply_invalidRange(`${typedKind}: unexpected or duplicate key ${k.value}`);
    }
    const bytes = reapply_textEncoder.encode(v.value);
    if (bytes.byteLength < spec.minBytes || bytes.byteLength > spec.maxBytes) {
      reapply_invalidRange(`${typedKind}: ${k.value} byte length out of bounds`);
    }
    if (spec.asciiToken === true && bytes.some((b) => b < 0x21 || b > 0x7e)) {
      reapply_invalidRange(`${typedKind}: identifier must be printable ASCII without whitespace`);
    }
    seen.add(k.value);
  }
  for (const spec of specs) {
    if (spec.required && !seen.has(spec.name)) {
      reapply_invalidRange(`${typedKind}: missing required key ${spec.name}`);
    }
  }
  return typedKind;
}

type reapply_ExpectedIdKind = "component" | "text" | "comment";
type reapply_StepCreation = "none" | "componentAndOwnedTexts" | "rootText" | "comment";

function reapply_idRefsEqual(a: ArcaReapplyIdRef, b: ArcaReapplyIdRef): boolean {
  if (a.kind !== b.kind) {
    return false;
  }
  if (a.kind === "concrete" && b.kind === "concrete") {
    return a.idHex.toLowerCase() === b.idHex.toLowerCase();
  }
  if (a.kind === "created" && b.kind === "created") {
    return a.stepIndex === b.stepIndex && a.slot === b.slot;
  }
  return false;
}

function reapply_blockRefsEqual(a: ArcaReapplyBlockRef, b: ArcaReapplyBlockRef): boolean {
  if (a.kind !== b.kind) {
    return false;
  }
  if (a.kind === "component" && b.kind === "component") {
    return reapply_idRefsEqual(a.component, b.component);
  }
  return true;
}

function reapply_validatePlanSemantics(plan: ArcaSuccessorReapplyPlan): void {
  if (plan.planFormatVersion !== SUCCESSOR_REAPPLY_PLAN_VERSION) {
    reapply_structural(`unsupported successor-reapply-plan version ${plan.planFormatVersion}`);
  }
  const predDoc = bytesToLowerHex(
    hexToFixedBytes(plan.predecessorDocumentIdHex, 16, "predecessor-document-id"),
  );
  const predScope = bytesToLowerHex(
    hexToFixedBytes(plan.predecessorScopeIdHex, 16, "predecessor-scope-id"),
  );
  hexToFixedBytes(plan.predecessorStateHashHex, 32, "predecessor-state-hash");
  const succDoc = bytesToLowerHex(
    hexToFixedBytes(plan.successorDocumentIdHex, 16, "successor-document-id"),
  );
  const succScope = bytesToLowerHex(
    hexToFixedBytes(plan.successorScopeIdHex, 16, "successor-scope-id"),
  );
  if (predDoc === succDoc && predScope === succScope) {
    reapply_invalidRange("predecessor and successor scope must differ");
  }
  for (const cid of plan.sourceChangeIdsHex) {
    hexToFixedBytes(cid, 32, "source-change-id");
  }

  const creations: reapply_StepCreation[] = [];

  for (let currentIdx = 0; currentIdx < plan.steps.length; currentIdx += 1) {
    const step = plan.steps[currentIdx]!;

    const checkId = (idRef: ArcaReapplyIdRef, expected: reapply_ExpectedIdKind): void => {
      if (idRef.kind === "concrete") {
        hexToFixedBytes(idRef.idHex, 16, "reapply-id16");
        return;
      }
      reapply_checkU32Input(idRef.stepIndex, "reapply-step-index");
      reapply_checkU32Input(idRef.slot, "reapply-slot");
      if (idRef.stepIndex >= currentIdx) {
        reapply_invalidRange("symbolic reapply-id-ref must reference an earlier step");
      }
      const targetCreation = creations[idRef.stepIndex]!;
      let actual: reapply_ExpectedIdKind;
      switch (targetCreation) {
        case "none":
          reapply_structural("symbolic reapply-id-ref points to a non-creating step");
          break;
        case "componentAndOwnedTexts":
          actual = idRef.slot === 0 ? "component" : "text";
          break;
        case "rootText":
          if (idRef.slot !== 0) {
            reapply_structural("CreateRootText symbolic slot must be 0");
          }
          actual = "text";
          break;
        case "comment":
          if (idRef.slot !== 0) {
            reapply_structural("CreateComment symbolic slot must be 0");
          }
          actual = "comment";
          break;
      }
      if (actual! !== expected) {
        reapply_structural("symbolic reapply-id-ref kind mismatch");
      }
    };

    const checkTextPos = (text: ArcaReapplyIdRef, pos: ArcaReapplyTextPos): void => {
      if (pos.kind === "scalar") {
        reapply_checkSafeUintInput(pos.scalarIndex, "scalar-index");
        return;
      }
      reapply_checkSafeUintInput(pos.intraGapOffset, "intra-gap-offset");
      if (text.kind !== "concrete") {
        reapply_invalidAnchor("SeedAnchor requires a concrete text identity");
      }
      const normalizedTextHex = bytesToLowerHex(
        hexToFixedBytes(text.idHex, 16, "reapply-text-id"),
      );
      const anchorTextHex = reapply_decodeTextAnchorTextIdHex(pos.anchorCbor);
      if (anchorTextHex !== normalizedTextHex) {
        reapply_invalidAnchor("SeedAnchor text_id does not match target text");
      }
    };

    const checkTextSpan = (
      text: ArcaReapplyIdRef,
      span: ArcaReapplyTextSpan,
      nonEmpty: boolean,
    ): void => {
      checkTextPos(text, span.start);
      checkTextPos(text, span.end);
      if (span.start.kind === "scalar" && span.end.kind === "scalar") {
        if (
          (nonEmpty && span.start.scalarIndex >= span.end.scalarIndex) ||
          (!nonEmpty && span.start.scalarIndex > span.end.scalarIndex)
        ) {
          reapply_invalidRange("invalid scalar text span bounds");
        }
      }
    };

    const checkPlacement = (
      component: ArcaReapplyIdRef,
      target: ArcaReapplyPlacementTarget,
      before: ArcaReapplyBlockRef,
      after: ArcaReapplyBlockRef,
    ): void => {
      checkId(component, "component");
      if (target.kind === "slot") {
        checkId(target.parent, "component");
        if (target.slot.length === 0) {
          reapply_invalidRange("placement slot must not be empty");
        }
      } else if (target.kind === "cellSlot") {
        checkId(target.parent, "component");
        checkId(target.key, "component");
      }
      if (before.kind === "component") {
        checkId(before.component, "component");
      }
      if (after.kind === "component") {
        checkId(after.component, "component");
      }
      if (reapply_blockRefsEqual(before, after)) {
        reapply_invalidRange("placement before and after must differ");
      }
    };

    let creation: reapply_StepCreation = "none";
    switch (step.kind) {
      case "insertText":
        checkId(step.text, "text");
        checkTextPos(step.text, step.pos);
        if (step.content.length === 0) {
          throw createArcaError("EmptyInsertRun", "insertText content must not be empty");
        }
        break;
      case "deleteText":
        checkId(step.text, "text");
        checkTextSpan(step.text, step.span, true);
        break;
      case "setMark":
        checkId(step.text, "text");
        checkTextSpan(step.text, step.span, false);
        if (!Object.prototype.hasOwnProperty.call(reapply_BOUNDARY_MODE_CODES, step.boundaryMode)) {
          reapply_structural("invalid mark boundary mode");
        }
        reapply_validateMark(step.key, step.value);
        break;
      case "clearMark":
        checkId(step.text, "text");
        checkTextSpan(step.text, step.span, false);
        if (!Object.prototype.hasOwnProperty.call(reapply_BOUNDARY_MODE_CODES, step.boundaryMode)) {
          reapply_structural("invalid mark boundary mode");
        }
        reapply_validateMark(step.key, null);
        break;
      case "createComment":
        checkId(step.text, "text");
        checkTextSpan(step.text, step.span, false);
        if (step.body.length === 0) {
          reapply_invalidRange("comment body must not be empty");
        }
        creation = "comment";
        break;
      case "createComponent": {
        reapply_validateTypeId(step.definition.typeId);
        if (
          !Number.isInteger(step.definition.schemaVersion) ||
          step.definition.schemaVersion < 1 ||
          step.definition.schemaVersion > 0xffff_ffff
        ) {
          reapply_structural("component-schema-version must be 1 to 4294967295");
        }
        hexToFixedBytes(step.definition.definitionHashHex, 32, "definition-hash");
        const seenInitial = new Set<string>();
        for (const [name] of step.initialFields) {
          reapply_validateFieldName(name);
          if (seenInitial.has(name)) {
            reapply_structural(`duplicate initial-fields key ${name}`);
          }
          seenInitial.add(name);
        }
        const seenRefs = new Set<string>();
        for (const [name, ref] of step.references) {
          reapply_validateFieldName(name);
          if (seenRefs.has(name)) {
            reapply_structural(`duplicate references key ${name}`);
          }
          seenRefs.add(name);
          hexToFixedBytes(ref.targetScopeIdHex, 16, "target-scope");
          checkId(ref.targetComponent, "component");
        }
        creation = "componentAndOwnedTexts";
        break;
      }
      case "setField":
        checkId(step.component, "component");
        reapply_validateFieldName(step.field);
        if (step.key.kind === "column") {
          checkId(step.key.column, "component");
        }
        break;
      case "appendRegistryDefinitions":
        if (step.definitions.length === 0) {
          reapply_structural("reapply registry-append requires at least one definition");
        }
        for (let dIdx = 0; dIdx < step.definitions.length; dIdx += 1) {
          reapply_validateComponentDefinitionV1Shape(
            step.definitions[dIdx]!,
            `steps[${currentIdx}].definitions[${dIdx}]`,
          );
        }
        break;
      case "attachComponent":
      case "moveComponent":
      case "restoreComponent":
        checkPlacement(step.component, step.target, step.before, step.after);
        break;
      case "detachComponent":
      case "tombstoneComponent":
        checkId(step.component, "component");
        break;
      case "createRootText":
        creation = "rootText";
        break;
      case "insertInline":
        checkId(step.text, "text");
        checkTextPos(step.text, step.pos);
        reapply_validateInline(step.inlineKind, step.value);
        break;
      case "appendComment":
        checkId(step.comment, "comment");
        if (step.body.length === 0) {
          reapply_invalidRange("comment reply body must not be empty");
        }
        break;
      case "setCommentStatus":
        checkId(step.comment, "comment");
        if (step.status !== "open" && step.status !== "resolved") {
          reapply_structural("comment status must be open or resolved");
        }
        break;
    }
    creations.push(creation);
  }

  for (const item of plan.skipped) {
    reapply_checkU32Input(item.sourceIndex, "source-index");
    if (item.operationIndex !== null) {
      reapply_checkU32Input(item.operationIndex, "operation-index");
    }
    if (!Object.prototype.hasOwnProperty.call(reapply_SKIP_REASON_CODES, item.reason)) {
      reapply_structural("invalid reapply-skip-reason");
    }
  }
}

function reapply_idRefToCbor(id: ArcaReapplyIdRef): CborValue {
  if (id.kind === "concrete") {
    return Cbor.array([Cbor.uint(0), reapply_encodeFixedId(id.idHex, 16, "reapply-id16")]);
  }
  return Cbor.array([
    Cbor.uint(1),
    Cbor.uint(reapply_checkU32Input(id.stepIndex, "reapply-step-index")),
    Cbor.uint(reapply_checkU32Input(id.slot, "reapply-slot")),
  ]);
}

function reapply_idRefFromCbor(value: CborValue): ArcaReapplyIdRef {
  const items = reapply_expectArrayMin(value, 1, "reapply-id-ref");
  const tag = reapply_expectSafeUint(items[0]!, "reapply-id-ref-tag");
  if (tag === 0 && items.length === 2) {
    return Object.freeze({
      kind: "concrete",
      idHex: reapply_expectFixedIdHex(items[1]!, 16, "reapply-id16"),
    });
  }
  if (tag === 1 && items.length === 3) {
    return Object.freeze({
      kind: "created",
      stepIndex: reapply_expectU32(items[1]!, "reapply-step-index"),
      slot: reapply_expectU32(items[2]!, "reapply-slot"),
    });
  }
  return reapply_structural("invalid reapply-id-ref");
}

function reapply_blockRefToCbor(block: ArcaReapplyBlockRef): CborValue {
  switch (block.kind) {
    case "start":
      return Cbor.array([Cbor.uint(0)]);
    case "end":
      return Cbor.array([Cbor.uint(1)]);
    case "component":
      return Cbor.array([Cbor.uint(2), reapply_idRefToCbor(block.component)]);
  }
}

function reapply_blockRefFromCbor(value: CborValue): ArcaReapplyBlockRef {
  const items = reapply_expectArrayMin(value, 1, "reapply-block-ref");
  const tag = reapply_expectSafeUint(items[0]!, "reapply-block-ref-tag");
  if (tag === 0 && items.length === 1) {
    return Object.freeze({ kind: "start" });
  }
  if (tag === 1 && items.length === 1) {
    return Object.freeze({ kind: "end" });
  }
  if (tag === 2 && items.length === 2) {
    return Object.freeze({
      kind: "component",
      component: reapply_idRefFromCbor(items[1]!),
    });
  }
  return reapply_structural("invalid reapply-block-ref");
}

function reapply_placementTargetToCbor(target: ArcaReapplyPlacementTarget): CborValue {
  switch (target.kind) {
    case "scopeRoot":
      return Cbor.array([Cbor.uint(0)]);
    case "slot":
      return Cbor.array([
        Cbor.uint(1),
        reapply_idRefToCbor(target.parent),
        Cbor.text(target.slot),
      ]);
    case "cellSlot":
      return Cbor.array([
        Cbor.uint(2),
        reapply_idRefToCbor(target.parent),
        Cbor.text("cell"),
        reapply_idRefToCbor(target.key),
      ]);
  }
}

function reapply_placementTargetFromCbor(value: CborValue): ArcaReapplyPlacementTarget {
  const items = reapply_expectArrayMin(value, 1, "reapply-placement-target");
  const tag = reapply_expectSafeUint(items[0]!, "reapply-placement-target-tag");
  if (tag === 0 && items.length === 1) {
    return Object.freeze({ kind: "scopeRoot" });
  }
  if (tag === 1 && items.length === 3) {
    const parent = reapply_idRefFromCbor(items[1]!);
    const slot = reapply_expectText(items[2]!, "reapply-slot-name");
    if (slot.length === 0) {
      reapply_invalidRange("reapply-slot-name must not be empty");
    }
    return Object.freeze({ kind: "slot", parent, slot });
  }
  if (tag === 2 && items.length === 4) {
    const parent = reapply_idRefFromCbor(items[1]!);
    const prefix = reapply_expectText(items[2]!, "reapply-cell-prefix");
    if (prefix !== "cell") {
      reapply_structural('reapply cell slot prefix must equal "cell"');
    }
    const key = reapply_idRefFromCbor(items[3]!);
    return Object.freeze({ kind: "cellSlot", parent, key });
  }
  return reapply_structural("invalid reapply-placement-target");
}

function reapply_fieldKeyToCbor(key: ArcaReapplyFieldKey): CborValue {
  switch (key.kind) {
    case "none":
      return Cbor.array([Cbor.uint(0)]);
    case "literal":
      return Cbor.array([Cbor.uint(1), Cbor.text(key.key)]);
    case "column":
      return Cbor.array([Cbor.uint(2), reapply_idRefToCbor(key.column)]);
  }
}

function reapply_fieldKeyFromCbor(value: CborValue): ArcaReapplyFieldKey {
  const items = reapply_expectArrayMin(value, 1, "reapply-field-key");
  const tag = reapply_expectSafeUint(items[0]!, "reapply-field-key-tag");
  if (tag === 0 && items.length === 1) {
    return Object.freeze({ kind: "none" });
  }
  if (tag === 1 && items.length === 2) {
    return Object.freeze({
      kind: "literal",
      key: reapply_expectText(items[1]!, "reapply-field-key-text"),
    });
  }
  if (tag === 2 && items.length === 2) {
    return Object.freeze({
      kind: "column",
      column: reapply_idRefFromCbor(items[1]!),
    });
  }
  return reapply_structural("invalid reapply-field-key");
}

function reapply_textPosToCbor(pos: ArcaReapplyTextPos): CborValue {
  if (pos.kind === "scalar") {
    return Cbor.array([
      Cbor.uint(0),
      Cbor.uint(reapply_checkSafeUintInput(pos.scalarIndex, "scalar-index")),
    ]);
  }
  return Cbor.array([
    Cbor.uint(1),
    Cbor.uint(reapply_checkSafeUintInput(pos.intraGapOffset, "intra-gap-offset")),
    Cbor.bytes(pos.anchorCbor),
  ]);
}

function reapply_textPosFromCbor(value: CborValue): ArcaReapplyTextPos {
  const items = reapply_expectArrayMin(value, 1, "reapply-text-pos");
  const tag = reapply_expectSafeUint(items[0]!, "reapply-text-pos-tag");
  if (tag === 0 && items.length === 2) {
    return Object.freeze({
      kind: "scalar",
      scalarIndex: reapply_expectSafeUint(items[1]!, "scalar-index"),
    });
  }
  if (tag === 1 && items.length === 3) {
    return Object.freeze({
      kind: "seedAnchor",
      intraGapOffset: reapply_expectSafeUint(items[1]!, "intra-gap-offset"),
      anchorCbor: reapply_expectBytes(items[2]!, "anchor-cbor"),
    });
  }
  return reapply_structural("invalid reapply-text-pos");
}

function reapply_textSpanToCbor(span: ArcaReapplyTextSpan): CborValue {
  return Cbor.array([reapply_textPosToCbor(span.start), reapply_textPosToCbor(span.end)]);
}

function reapply_textSpanFromCbor(value: CborValue): ArcaReapplyTextSpan {
  const items = reapply_expectArray(value, 2, "reapply-text-span");
  return Object.freeze({
    start: reapply_textPosFromCbor(items[0]!),
    end: reapply_textPosFromCbor(items[1]!),
  });
}

function reapply_boundaryModeFromCbor(value: CborValue): MarkBoundaryMode {
  const code = reapply_expectSafeUint(value, "mark-boundary-mode");
  if (code === 0) {
    return "Fixed";
  }
  if (code === 1) {
    return "Expanding";
  }
  if (code === 2) {
    return "Explicit";
  }
  return reapply_structural("mark-boundary-mode must be 0, 1, or 2");
}

function reapply_metadataValueToCbor(value: string | Uint8Array): CborValue {
  return typeof value === "string" ? Cbor.text(value) : Cbor.bytes(value);
}

function reapply_metadataValueFromCbor(value: CborValue, what: string): string | Uint8Array {
  if (value.kind === "text") {
    return value.value;
  }
  if (value.kind === "bytes") {
    return new Uint8Array(value.value);
  }
  return reapply_structural(`${what} must be text or byte string`);
}

function reapply_compareCanonicalTextKeys(a: string, b: string): number {
  const aBytes = reapply_textEncoder.encode(a);
  const bBytes = reapply_textEncoder.encode(b);
  if (aBytes.byteLength !== bBytes.byteLength) {
    return aBytes.byteLength - bBytes.byteLength;
  }
  for (let i = 0; i < aBytes.byteLength; i += 1) {
    const diff = aBytes[i]! - bBytes[i]!;
    if (diff !== 0) {
      return diff;
    }
  }
  return 0;
}

function reapply_stepToCbor(step: ArcaReapplyStep): CborValue {
  const tag = reapply_STEP_TAGS[step.kind];
  const env = (payload: readonly CborValue[]): CborValue =>
    Cbor.array([Cbor.uint(tag), Cbor.array(payload)]);

  switch (step.kind) {
    case "insertText":
      return env([
        reapply_idRefToCbor(step.text),
        reapply_textPosToCbor(step.pos),
        Cbor.text(step.content),
      ]);
    case "deleteText":
      return env([reapply_idRefToCbor(step.text), reapply_textSpanToCbor(step.span)]);
    case "setMark":
      return env([
        reapply_idRefToCbor(step.text),
        reapply_textSpanToCbor(step.span),
        Cbor.text(step.key),
        step.value,
        Cbor.uint(reapply_BOUNDARY_MODE_CODES[step.boundaryMode]),
      ]);
    case "clearMark":
      return env([
        reapply_idRefToCbor(step.text),
        reapply_textSpanToCbor(step.span),
        Cbor.text(step.key),
        Cbor.uint(reapply_BOUNDARY_MODE_CODES[step.boundaryMode]),
      ]);
    case "createComment":
      return env([
        reapply_idRefToCbor(step.text),
        reapply_textSpanToCbor(step.span),
        Cbor.text(step.body),
        reapply_metadataValueToCbor(step.createdBy),
        step.quotedContext === null ? Cbor.null() : Cbor.text(step.quotedContext),
      ]);
    case "createComponent": {
      const sortedFields = [...step.initialFields].sort(([a], [b]) =>
        reapply_compareCanonicalTextKeys(a, b),
      );
      const sortedRefs = [...step.references].sort(([a], [b]) =>
        reapply_compareCanonicalTextKeys(a, b),
      );
      return env([
        Cbor.array([
          Cbor.text(step.definition.typeId),
          Cbor.uint(step.definition.schemaVersion),
          reapply_encodeFixedId(step.definition.definitionHashHex, 32, "definition-hash"),
        ]),
        Cbor.map(sortedFields.map(([k, v]) => [Cbor.text(k), v] as const)),
        Cbor.map(
          sortedRefs.map(
            ([k, r]) =>
              [
                Cbor.text(k),
                Cbor.array([
                  reapply_encodeFixedId(r.targetScopeIdHex, 16, "target-scope"),
                  reapply_idRefToCbor(r.targetComponent),
                ]),
              ] as const,
          ),
        ),
      ]);
    }
    case "setField":
      return env([
        reapply_idRefToCbor(step.component),
        Cbor.text(step.field),
        reapply_fieldKeyToCbor(step.key),
        step.value.kind === "set"
          ? Cbor.array([Cbor.uint(1), step.value.value])
          : Cbor.array([Cbor.uint(0)]),
      ]);
    case "appendRegistryDefinitions":
      return env([Cbor.array(step.definitions)]);
    case "attachComponent":
    case "moveComponent":
    case "restoreComponent":
      return env([
        reapply_idRefToCbor(step.component),
        reapply_placementTargetToCbor(step.target),
        reapply_blockRefToCbor(step.before),
        reapply_blockRefToCbor(step.after),
      ]);
    case "detachComponent":
    case "tombstoneComponent":
      return env([reapply_idRefToCbor(step.component)]);
    case "createRootText":
      return env([]);
    case "insertInline":
      return env([
        reapply_idRefToCbor(step.text),
        reapply_textPosToCbor(step.pos),
        Cbor.text(step.inlineKind),
        step.value,
      ]);
    case "appendComment":
      return env([
        reapply_idRefToCbor(step.comment),
        Cbor.text(step.body),
        reapply_metadataValueToCbor(step.author),
      ]);
    case "setCommentStatus":
      return env([
        reapply_idRefToCbor(step.comment),
        Cbor.uint(step.status === "open" ? 0 : 1),
      ]);
  }
}

function reapply_stepFromCbor(value: CborValue): ArcaReapplyStep {
  const outer = reapply_expectArray(value, 2, "reapply-step");
  const tag = reapply_expectSafeUint(outer[0]!, "reapply-step-tag");
  const payloadVal = outer[1]!;

  switch (tag) {
    case 1: {
      const p = reapply_expectArray(payloadVal, 3, "reapply-insert-text");
      return Object.freeze({
        kind: "insertText",
        text: reapply_idRefFromCbor(p[0]!),
        pos: reapply_textPosFromCbor(p[1]!),
        content: reapply_expectText(p[2]!, "insert-content"),
      });
    }
    case 2: {
      const p = reapply_expectArray(payloadVal, 2, "reapply-delete-text");
      return Object.freeze({
        kind: "deleteText",
        text: reapply_idRefFromCbor(p[0]!),
        span: reapply_textSpanFromCbor(p[1]!),
      });
    }
    case 3: {
      const p = reapply_expectArray(payloadVal, 5, "reapply-set-mark");
      return Object.freeze({
        kind: "setMark",
        text: reapply_idRefFromCbor(p[0]!),
        span: reapply_textSpanFromCbor(p[1]!),
        key: reapply_expectText(p[2]!, "mark-key"),
        value: p[3]!,
        boundaryMode: reapply_boundaryModeFromCbor(p[4]!),
      });
    }
    case 4: {
      const p = reapply_expectArray(payloadVal, 4, "reapply-clear-mark");
      return Object.freeze({
        kind: "clearMark",
        text: reapply_idRefFromCbor(p[0]!),
        span: reapply_textSpanFromCbor(p[1]!),
        key: reapply_expectText(p[2]!, "mark-key"),
        boundaryMode: reapply_boundaryModeFromCbor(p[3]!),
      });
    }
    case 5: {
      const p = reapply_expectArray(payloadVal, 5, "reapply-create-comment");
      const q = p[4]!;
      return Object.freeze({
        kind: "createComment",
        text: reapply_idRefFromCbor(p[0]!),
        span: reapply_textSpanFromCbor(p[1]!),
        body: reapply_expectText(p[2]!, "comment-body"),
        createdBy: reapply_metadataValueFromCbor(p[3]!, "created-by"),
        quotedContext: q.kind === "null" ? null : reapply_expectText(q, "quoted-context"),
      });
    }
    case 6: {
      const p = reapply_expectArray(payloadVal, 3, "reapply-create-component");
      const defItems = reapply_expectArray(p[0]!, 3, "pinned-definition-key");
      const typeId = reapply_expectText(defItems[0]!, "type-id");
      reapply_validateTypeId(typeId);
      const schemaVersionVal = defItems[1]!;
      if (
        schemaVersionVal.kind !== "uint" ||
        schemaVersionVal.value < 1n ||
        schemaVersionVal.value > 0xffff_ffffn
      ) {
        reapply_structural("component-schema-version must be 1 to 4294967295");
      }
      const schemaVersion = Number(schemaVersionVal.value);
      const definitionHashHex = reapply_expectFixedIdHex(defItems[2]!, 32, "definition-hash");

      const fieldsMap = p[1]!;
      const refsMap = p[2]!;
      if (fieldsMap.kind !== "map" || refsMap.kind !== "map") {
        reapply_structural("initial-fields and references must be maps");
      }
      const initialFields: Array<readonly [string, CborValue]> = fieldsMap.value.map(([k, v]) => {
        const name = reapply_expectText(k, "field-name");
        reapply_validateFieldName(name);
        return [name, v] as const;
      });
      const references: Array<readonly [string, ArcaReapplyReference]> = refsMap.value.map(
        ([k, v]) => {
          const name = reapply_expectText(k, "reference-name");
          reapply_validateFieldName(name);
          const pair = reapply_expectArray(v, 2, "reapply-reference");
          return [
            name,
            Object.freeze({
              targetScopeIdHex: reapply_expectFixedIdHex(pair[0]!, 16, "target-scope"),
              targetComponent: reapply_idRefFromCbor(pair[1]!),
            }),
          ] as const;
        },
      );
      return Object.freeze({
        kind: "createComponent",
        definition: Object.freeze({ typeId, schemaVersion, definitionHashHex }),
        initialFields: Object.freeze(initialFields),
        references: Object.freeze(references),
      });
    }
    case 7: {
      const p = reapply_expectArray(payloadVal, 4, "reapply-set-field");
      const component = reapply_idRefFromCbor(p[0]!);
      const field = reapply_expectText(p[1]!, "field-name");
      reapply_validateFieldName(field);
      const key = reapply_fieldKeyFromCbor(p[2]!);
      const mv = reapply_expectArrayMin(p[3]!, 1, "mark-value");
      const mvTag = reapply_expectSafeUint(mv[0]!, "mark-value-tag");
      let fieldVal: FieldValueSpec;
      if (mvTag === 0 && mv.length === 1) {
        fieldVal = Object.freeze({ kind: "clear" });
      } else if (mvTag === 1 && mv.length === 2) {
        fieldVal = Object.freeze({ kind: "set", value: mv[1]! });
      } else {
        return reapply_structural("invalid mark-value in reapply-set-field");
      }
      return Object.freeze({ kind: "setField", component, field, key, value: fieldVal });
    }
    case 8: {
      const p = reapply_expectArray(payloadVal, 1, "reapply-append-registry-definitions");
      const defs = reapply_expectArrayMin(p[0]!, 1, "registry-definitions");
      for (let dIdx = 0; dIdx < defs.length; dIdx += 1) {
        reapply_validateComponentDefinitionV1Shape(defs[dIdx]!, `definitions[${dIdx}]`);
      }
      return Object.freeze({
        kind: "appendRegistryDefinitions",
        definitions: Object.freeze([...defs]),
      });
    }
    case 9:
    case 10:
    case 13: {
      const p = reapply_expectArray(payloadVal, 4, "reapply-placement");
      const kind =
        tag === 9 ? "attachComponent" : tag === 10 ? "moveComponent" : "restoreComponent";
      return Object.freeze({
        kind,
        component: reapply_idRefFromCbor(p[0]!),
        target: reapply_placementTargetFromCbor(p[1]!),
        before: reapply_blockRefFromCbor(p[2]!),
        after: reapply_blockRefFromCbor(p[3]!),
      });
    }
    case 11:
    case 12: {
      const p = reapply_expectArray(payloadVal, 1, "reapply-placement");
      return Object.freeze({
        kind: tag === 11 ? "detachComponent" : "tombstoneComponent",
        component: reapply_idRefFromCbor(p[0]!),
      });
    }
    case 15: {
      reapply_expectArray(payloadVal, 0, "reapply-create-root-text");
      return Object.freeze({ kind: "createRootText" });
    }
    case 16: {
      const p = reapply_expectArray(payloadVal, 4, "reapply-insert-inline");
      const text = reapply_idRefFromCbor(p[0]!);
      const pos = reapply_textPosFromCbor(p[1]!);
      const kindStr = reapply_expectText(p[2]!, "inline-kind");
      const inlineKind = reapply_validateInline(kindStr, p[3]!);
      return Object.freeze({
        kind: "insertInline",
        text,
        pos,
        inlineKind,
        value: p[3]!,
      });
    }
    case 17: {
      const p = reapply_expectArray(payloadVal, 3, "reapply-append-comment");
      return Object.freeze({
        kind: "appendComment",
        comment: reapply_idRefFromCbor(p[0]!),
        body: reapply_expectText(p[1]!, "comment-body"),
        author: reapply_metadataValueFromCbor(p[2]!, "author"),
      });
    }
    case 18: {
      const p = reapply_expectArray(payloadVal, 2, "reapply-set-comment-status");
      const comment = reapply_idRefFromCbor(p[0]!);
      const statusCode = reapply_expectSafeUint(p[1]!, "comment-status");
      if (statusCode !== 0 && statusCode !== 1) {
        reapply_structural("comment-status must be 0 or 1");
      }
      return Object.freeze({
        kind: "setCommentStatus",
        comment,
        status: statusCode === 0 ? "open" : "resolved",
      });
    }
    default:
      return reapply_structural(`unknown reapply-step tag ${tag}`);
  }
}

function reapply_skipReasonFromCode(code: number): ArcaReapplySkipReason {
  switch (code) {
    case 0:
      return "noOp";
    case 1:
      return "targetTombstoned";
    case 2:
      return "targetMissing";
    case 3:
      return "unresolvedDependencies";
    case 4:
      return "quarantinedFork";
    case 5:
      return "invalidInput";
    default:
      return reapply_structural("invalid reapply-skip-reason");
  }
}

function reapply_skippedItemToCbor(item: ArcaReapplySkippedItem): CborValue {
  return Cbor.array([
    Cbor.uint(reapply_checkU32Input(item.sourceIndex, "source-index")),
    item.operationIndex === null
      ? Cbor.null()
      : Cbor.uint(reapply_checkU32Input(item.operationIndex, "operation-index")),
    Cbor.uint(reapply_SKIP_REASON_CODES[item.reason]),
    Cbor.text(item.detail),
  ]);
}

function reapply_skippedItemFromCbor(value: CborValue): ArcaReapplySkippedItem {
  const items = reapply_expectArray(value, 4, "reapply-skipped-item");
  const sourceIndex = reapply_expectU32(items[0]!, "source-index");
  const opVal = items[1]!;
  const operationIndex =
    opVal.kind === "null" ? null : reapply_expectU32(opVal, "operation-index");
  const reason = reapply_skipReasonFromCode(
    reapply_expectSafeUint(items[2]!, "reapply-skip-reason"),
  );
  const detail = reapply_expectText(items[3]!, "reapply-skip-detail");
  return Object.freeze({
    sourceIndex,
    operationIndex,
    reason,
    detail,
  });
}

/**
 * Encodes an `ArcaSuccessorReapplyPlan` as canonical CBOR (`wire-protocol.cddl#successor-reapply-plan`).
 */
export function encodeSuccessorReapplyPlan(plan: ArcaSuccessorReapplyPlan): Uint8Array {
  reapply_validatePlanSemantics(plan);
  return encodeCborValue(
    Cbor.array([
      Cbor.uint(plan.planFormatVersion),
      reapply_encodeFixedId(plan.predecessorDocumentIdHex, 16, "predecessor-document-id"),
      reapply_encodeFixedId(plan.predecessorScopeIdHex, 16, "predecessor-scope-id"),
      reapply_encodeFixedId(plan.predecessorStateHashHex, 32, "predecessor-state-hash"),
      reapply_encodeFixedId(plan.successorDocumentIdHex, 16, "successor-document-id"),
      reapply_encodeFixedId(plan.successorScopeIdHex, 16, "successor-scope-id"),
      Cbor.array(
        plan.sourceChangeIdsHex.map((cid) => reapply_encodeFixedId(cid, 32, "source-change-id")),
      ),
      Cbor.array(plan.steps.map((s) => reapply_stepToCbor(s))),
      Cbor.array(plan.skipped.map((s) => reapply_skippedItemToCbor(s))),
    ]),
  );
}

/**
 * Decodes and validates a canonical `ArcaSuccessorReapplyPlan` (`wire-protocol.cddl#successor-reapply-plan`).
 */
export function decodeSuccessorReapplyPlan(bytes: Uint8Array): ArcaSuccessorReapplyPlan {
  if (bytes.byteLength > reapply_MAX_SNAPSHOT_BYTES_V1) {
    throw createArcaError(
      "LimitExceeded",
      `successor-reapply-plan exceeds maximum snapshot byte limit (${reapply_MAX_SNAPSHOT_BYTES_V1})`,
    );
  }
  const root = decodeCborRoot(bytes);
  const items = reapply_expectArray(root, 9, "successor-reapply-plan");
  const rawVersion = reapply_expectSafeUint(items[0]!, "plan-format-version");
  if (rawVersion !== SUCCESSOR_REAPPLY_PLAN_VERSION) {
    reapply_structural(`unsupported successor-reapply-plan version ${rawVersion}`);
  }
  const predecessorDocumentIdHex = reapply_expectFixedIdHex(
    items[1]!,
    16,
    "predecessor-document-id",
  );
  const predecessorScopeIdHex = reapply_expectFixedIdHex(items[2]!, 16, "predecessor-scope-id");
  const predecessorStateHashHex = reapply_expectFixedIdHex(
    items[3]!,
    32,
    "predecessor-state-hash",
  );
  const successorDocumentIdHex = reapply_expectFixedIdHex(items[4]!, 16, "successor-document-id");
  const successorScopeIdHex = reapply_expectFixedIdHex(items[5]!, 16, "successor-scope-id");

  const sourceChangeIdsHex = reapply_expectArray(items[6]!, null, "source-change-ids").map((c) =>
    reapply_expectFixedIdHex(c, 32, "source-change-id"),
  );
  const steps = reapply_expectArray(items[7]!, null, "steps").map((s) => reapply_stepFromCbor(s));
  const skipped = reapply_expectArray(items[8]!, null, "skipped").map((s) =>
    reapply_skippedItemFromCbor(s),
  );

  const plan: ArcaSuccessorReapplyPlan = Object.freeze({
    planFormatVersion: SUCCESSOR_REAPPLY_PLAN_VERSION,
    predecessorDocumentIdHex,
    predecessorScopeIdHex,
    predecessorStateHashHex,
    successorDocumentIdHex,
    successorScopeIdHex,
    sourceChangeIdsHex: Object.freeze(sourceChangeIdsHex),
    steps: Object.freeze(steps),
    skipped: Object.freeze(skipped),
  });
  reapply_validatePlanSemantics(plan);
  return plan;
}
