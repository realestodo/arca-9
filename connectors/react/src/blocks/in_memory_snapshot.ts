import {
  createArcaError,
  type CborValue,
  type CommentMessageView,
  type CommentStatus,
  type CommentView,
  type ComponentLifecycleView,
  type FieldView,
  type InlineView,
  type MarkRangeView,
  type PlacementTarget,
} from "@arca9/collab/client";

import {
  bytesToHex,
  cborToClipboardJson,
  clipboardJsonToCbor,
  hexToBytes,
  serializeDocumentRange,
  type ArcaClipboardCbor,
  type ArcaSerializableSlice,
} from "./clipboard_serializer";
import { orderedTraversalSlotNames } from "./derivations";
import { VALID_INLINE_KINDS } from "./editor_commands";
import {
  normalizeArcaHexId,
  readBlockPrimaryOwnedTextId,
  type ArcaBlockNodeSnapshot,
  type ArcaTextNodeSnapshot,
} from "./types";

/** Format version for standalone `ArcaInMemoryBlockDataSource` JSON persistence snapshots. */
export const ARCA_IN_MEMORY_DOCUMENT_VERSION = 1 as const;

const MAX_SNAPSHOT_JSON_CHARS = 16_000_000;
const MAX_SNAPSHOT_BLOCKS = 10_000;
const MAX_SNAPSHOT_TEXTS = 10_000;
const MAX_SNAPSHOT_FIELDS_PER_BLOCK = 128;
const MAX_SNAPSHOT_SLOTS_PER_BLOCK = 256;
const MAX_SNAPSHOT_SLOT_CHILDREN = 10_000;
const MAX_SNAPSHOT_MAP_ENTRIES = 1024;
const MAX_SNAPSHOT_TEXT_CHARS = 1_000_000;
const MAX_SNAPSHOT_MARKS_PER_TEXT = 10_000;
const MAX_SNAPSHOT_INLINES_PER_TEXT = 10_000;
const MAX_SNAPSHOT_COMMENTS_PER_TEXT = 2_000;
const MAX_SNAPSHOT_MESSAGES_PER_COMMENT = 500;
const MAX_IDENTIFIER_CHARS = 256;
const MAX_AUTHOR_BYTES_HEX_CHARS = 2048;

const HEX_32_PATTERN = /^[0-9a-fA-F]{32}$/;
const MAX_ADVANCEABLE_HEX_ID = 0xffff_ffff_ffff_ffff_ffff_ffff_ffff_0000n;

// ---------------------------------------------------------------------------
// Serializable JSON-safe snapshot schema (v1)
// ---------------------------------------------------------------------------

export type ArcaSerializedFieldView =
  | { readonly kind: "value"; readonly isSet: false }
  | { readonly kind: "value"; readonly isSet: true; readonly value: ArcaClipboardCbor }
  | { readonly kind: "map"; readonly entries: Readonly<Record<string, ArcaClipboardCbor>> }
  | { readonly kind: "ownedText"; readonly textIdHex: string }
  | {
      readonly kind: "reference";
      readonly reference: {
        readonly targetScopeIdHex: string;
        readonly targetComponentIdHex: string;
      };
    };

export type ArcaSerializedPlacementTarget =
  | { readonly kind: "scopeRoot" }
  | { readonly kind: "slot"; readonly parentIdHex: string; readonly slot: string };

export type ArcaSerializedLifecycle =
  | {
      readonly state: "attached";
      readonly target: ArcaSerializedPlacementTarget;
      readonly index: number;
    }
  | { readonly state: "detached" }
  | { readonly state: "tombstoned" };

export interface ArcaSerializedBlockNode {
  readonly id: string;
  readonly typeId: string;
  readonly schemaVersion: number;
  readonly lifecycle: ArcaSerializedLifecycle;
  readonly fields: Readonly<Record<string, ArcaSerializedFieldView>>;
  readonly slots: Readonly<Record<string, readonly string[]>>;
}

export interface ArcaSerializedMarkRange {
  readonly key: string;
  readonly start: number;
  readonly end: number;
  readonly value: ArcaClipboardCbor;
}

export interface ArcaSerializedInlineAtom {
  readonly index: number;
  readonly kind: string;
  readonly value: ArcaClipboardCbor;
}

export interface ArcaSerializedTextNode {
  readonly id: string;
  readonly visibleText: string;
  readonly marks: readonly ArcaSerializedMarkRange[];
  readonly inlines: readonly ArcaSerializedInlineAtom[];
}

export type ArcaSerializedAuthor =
  | { readonly kind: "text"; readonly value: string }
  | { readonly kind: "bytes"; readonly hex: string };

export interface ArcaSerializedCommentMessage {
  readonly operationId: {
    readonly actorIdHex: string;
    readonly actorSequence: number;
    readonly operationIndex: number;
  };
  readonly author: ArcaSerializedAuthor;
  readonly body: string;
}

export interface ArcaSerializedComment {
  readonly commentIdHex: string;
  readonly textIdHex: string;
  readonly start: number;
  readonly end: number;
  readonly status: CommentStatus;
  readonly messages: readonly ArcaSerializedCommentMessage[];
  readonly quotedContext: string | null;
  readonly createdBy: ArcaSerializedAuthor;
}

/**
 * Versioned, deterministic, `JSON.stringify`-safe standalone document snapshot for
 * `ArcaInMemoryBlockDataSource`. Distinct from canonical replicated `SPEC-011` CBOR snapshots.
 */
export interface ArcaInMemoryDocumentSnapshotV1 {
  readonly version: typeof ARCA_IN_MEMORY_DOCUMENT_VERSION;
  readonly rootChildren: readonly string[];
  readonly blocks: readonly ArcaSerializedBlockNode[];
  readonly texts: readonly ArcaSerializedTextNode[];
  readonly comments?: Readonly<Record<string, readonly ArcaSerializedComment[]>>;
}

/** In-memory state bundle accepted by `serializeInMemoryDocument` and returned by `deserializeInMemoryDocument`. */
export interface ArcaInMemoryDocumentState {
  readonly rootChildren: readonly string[];
  readonly blocks: ReadonlyMap<string, ArcaBlockNodeSnapshot>;
  readonly texts: ReadonlyMap<string, ArcaTextNodeSnapshot>;
  readonly comments: ReadonlyMap<string, readonly CommentView[]>;
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

function compareLex(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function setOwnDataProperty<T>(target: Record<string, T>, key: string, value: T): void {
  Object.defineProperty(target, key, {
    value,
    writable: false,
    enumerable: true,
    configurable: true,
  });
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function failSnapshot(message: string): never {
  throw createArcaError("InvalidRange", `Invalid in-memory document snapshot: ${message}`);
}

function requireHexId32(value: unknown, label: string): string {
  if (typeof value !== "string" || !HEX_32_PATTERN.test(value)) {
    failSnapshot(`${label} must be a 32-character hex identifier`);
  }
  return normalizeArcaHexId(value);
}

function requireIdentifier(value: unknown, label: string): string {
  if (typeof value !== "string" || value.length === 0 || value.length > MAX_IDENTIFIER_CHARS) {
    failSnapshot(`${label} must be a non-empty string up to ${MAX_IDENTIFIER_CHARS} characters`);
  }
  return value;
}

function requireNonNegativeInt(value: unknown, label: string): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    failSnapshot(`${label} must be a non-negative safe integer`);
  }
  return value;
}

function serializeAuthor(author: string | Uint8Array): ArcaSerializedAuthor {
  if (typeof author === "string") {
    return Object.freeze({ kind: "text", value: author });
  }
  return Object.freeze({ kind: "bytes", hex: bytesToHex(author) });
}

function deserializeAuthor(raw: unknown, label: string): string | Uint8Array {
  if (!isPlainRecord(raw)) {
    failSnapshot(`${label} must be an author object`);
  }
  if (raw["kind"] === "text") {
    const val = raw["value"];
    if (typeof val !== "string" || val.length > MAX_IDENTIFIER_CHARS * 4) {
      failSnapshot(`${label}.value must be a bounded string`);
    }
    return val;
  }
  if (raw["kind"] === "bytes") {
    const hex = raw["hex"];
    if (typeof hex !== "string" || hex.length > MAX_AUTHOR_BYTES_HEX_CHARS) {
      failSnapshot(`${label}.hex must be a bounded hex string`);
    }
    const bytes = hexToBytes(hex);
    if (bytes === null) {
      failSnapshot(`${label}.hex must be valid even-length hex`);
    }
    return bytes;
  }
  failSnapshot(`${label}.kind must be "text" or "bytes"`);
}

function serializeFieldView(field: FieldView): ArcaSerializedFieldView {
  switch (field.kind) {
    case "value":
      if (!field.isSet) {
        return Object.freeze({ kind: "value", isSet: false });
      }
      return Object.freeze({
        kind: "value",
        isSet: true,
        value: cborToClipboardJson(field.value),
      });
    case "map": {
      const entriesRecord: Record<string, ArcaClipboardCbor> = {};
      const sortedKeys = Array.from(field.entries.keys()).sort(compareLex);
      for (const key of sortedKeys) {
        setOwnDataProperty(entriesRecord, key, cborToClipboardJson(field.entries.get(key)!));
      }
      return Object.freeze({
        kind: "map",
        entries: Object.freeze(entriesRecord),
      });
    }
    case "ownedText":
      return Object.freeze({
        kind: "ownedText",
        textIdHex: normalizeArcaHexId(field.textIdHex),
      });
    case "reference":
      return Object.freeze({
        kind: "reference",
        reference: Object.freeze({
          targetScopeIdHex: normalizeArcaHexId(field.reference.targetScopeIdHex),
          targetComponentIdHex: normalizeArcaHexId(field.reference.targetComponentIdHex),
        }),
      });
  }
}

function deserializeFieldView(raw: unknown, label: string): FieldView {
  if (!isPlainRecord(raw)) {
    failSnapshot(`${label} must be an object`);
  }
  switch (raw["kind"]) {
    case "value": {
      const isSet = raw["isSet"];
      if (isSet === false) {
        return Object.freeze({ kind: "value", isSet: false });
      }
      if (isSet === true) {
        const decoded = clipboardJsonToCbor(raw["value"]);
        if (decoded === null) {
          failSnapshot(`${label}.value is not a valid lossless CBOR JSON value`);
        }
        return Object.freeze({ kind: "value", isSet: true, value: decoded });
      }
      failSnapshot(`${label}.isSet must be a boolean`);
    }
    case "map": {
      const rawEntries = raw["entries"];
      if (!isPlainRecord(rawEntries)) {
        failSnapshot(`${label}.entries must be an object`);
      }
      const keys = Object.keys(rawEntries);
      if (keys.length > MAX_SNAPSHOT_MAP_ENTRIES) {
        failSnapshot(`${label}.entries exceeds maximum entry limit (${MAX_SNAPSHOT_MAP_ENTRIES})`);
      }
      const entries = new Map<string, CborValue>();
      for (const key of keys) {
        if (key.length > MAX_IDENTIFIER_CHARS) {
          failSnapshot(`${label}.entries key exceeds ${MAX_IDENTIFIER_CHARS} characters`);
        }
        const decoded = clipboardJsonToCbor(rawEntries[key]);
        if (decoded === null) {
          failSnapshot(`${label}.entries["${key}"] is not a valid lossless CBOR JSON value`);
        }
        entries.set(key, decoded);
      }
      return Object.freeze({ kind: "map", entries });
    }
    case "ownedText":
      return Object.freeze({
        kind: "ownedText",
        textIdHex: requireHexId32(raw["textIdHex"], `${label}.textIdHex`),
      });
    case "reference": {
      const rawRef = raw["reference"];
      if (!isPlainRecord(rawRef)) {
        failSnapshot(`${label}.reference must be an object`);
      }
      return Object.freeze({
        kind: "reference",
        reference: Object.freeze({
          targetScopeIdHex: requireHexId32(
            rawRef["targetScopeIdHex"],
            `${label}.reference.targetScopeIdHex`,
          ),
          targetComponentIdHex: requireHexId32(
            rawRef["targetComponentIdHex"],
            `${label}.reference.targetComponentIdHex`,
          ),
        }),
      });
    }
    default:
      failSnapshot(`${label}.kind must be "value", "map", "ownedText", or "reference"`);
  }
}

function serializeLifecycle(lifecycle: ComponentLifecycleView): ArcaSerializedLifecycle {
  switch (lifecycle.state) {
    case "attached":
      return Object.freeze({
        state: "attached",
        target:
          lifecycle.target.kind === "scopeRoot"
            ? Object.freeze({ kind: "scopeRoot" })
            : Object.freeze({
                kind: "slot",
                parentIdHex: normalizeArcaHexId(lifecycle.target.parentIdHex),
                slot: lifecycle.target.slot,
              }),
        index: lifecycle.index,
      });
    case "detached":
      return Object.freeze({ state: "detached" });
    case "tombstoned":
      return Object.freeze({ state: "tombstoned" });
  }
}

function deserializeLifecycle(raw: unknown, label: string): ComponentLifecycleView {
  if (!isPlainRecord(raw)) {
    failSnapshot(`${label} must be an object`);
  }
  switch (raw["state"]) {
    case "detached":
      return Object.freeze({ state: "detached" });
    case "tombstoned":
      return Object.freeze({ state: "tombstoned" });
    case "attached": {
      const rawTarget = raw["target"];
      if (!isPlainRecord(rawTarget)) {
        failSnapshot(`${label}.target must be an object`);
      }
      let target: PlacementTarget;
      if (rawTarget["kind"] === "scopeRoot") {
        target = Object.freeze({ kind: "scopeRoot" });
      } else if (rawTarget["kind"] === "slot") {
        target = Object.freeze({
          kind: "slot",
          parentIdHex: requireHexId32(rawTarget["parentIdHex"], `${label}.target.parentIdHex`),
          slot: requireIdentifier(rawTarget["slot"], `${label}.target.slot`),
        });
      } else {
        failSnapshot(`${label}.target.kind must be "scopeRoot" or "slot"`);
      }
      const index = requireNonNegativeInt(raw["index"], `${label}.index`);
      return Object.freeze({ state: "attached", target, index });
    }
    default:
      failSnapshot(`${label}.state must be "attached", "detached", or "tombstoned"`);
  }
}

// ---------------------------------------------------------------------------
// Deterministic export (lossless, JSON-safe)
// ---------------------------------------------------------------------------

/**
 * Serializes the complete state of an `ArcaInMemoryBlockDataSource` into a deterministic,
 * `JSON.stringify`-safe `ArcaInMemoryDocumentSnapshotV1` preserving every block, slot, field
 * (including `profile_map` and references), text (marks + inlines), and comment.
 */
export function serializeInMemoryDocument(
  state: ArcaInMemoryDocumentState,
): ArcaInMemoryDocumentSnapshotV1 {
  const rootChildren = Object.freeze(state.rootChildren.map(normalizeArcaHexId));

  const sortedBlocks = Array.from(state.blocks.values()).sort((a, b) =>
    compareLex(normalizeArcaHexId(a.id), normalizeArcaHexId(b.id)),
  );
  const blocks: ArcaSerializedBlockNode[] = sortedBlocks.map((block) => {
    const fieldsRecord: Record<string, ArcaSerializedFieldView> = {};
    const sortedFieldKeys = Array.from(block.fields.keys()).sort(compareLex);
    for (const key of sortedFieldKeys) {
      setOwnDataProperty(fieldsRecord, key, serializeFieldView(block.fields.get(key)!));
    }

    const slotsRecord: Record<string, readonly string[]> = {};
    const sortedSlotKeys = Array.from(block.slots.keys()).sort(compareLex);
    for (const slot of sortedSlotKeys) {
      const children = block.slots.get(slot)!;
      setOwnDataProperty(
        slotsRecord,
        slot,
        Object.freeze(children.map(normalizeArcaHexId)),
      );
    }

    return Object.freeze({
      id: normalizeArcaHexId(block.id),
      typeId: block.typeId,
      schemaVersion: block.schemaVersion,
      lifecycle: serializeLifecycle(block.lifecycle),
      fields: Object.freeze(fieldsRecord),
      slots: Object.freeze(slotsRecord),
    });
  });

  const sortedTexts = Array.from(state.texts.values()).sort((a, b) =>
    compareLex(normalizeArcaHexId(a.id), normalizeArcaHexId(b.id)),
  );
  const texts: ArcaSerializedTextNode[] = sortedTexts.map((text) => {
    const sortedMarks = [...text.marks].sort(
      (a, b) => a.start - b.start || a.end - b.end || compareLex(a.key, b.key),
    );
    const marks: ArcaSerializedMarkRange[] = sortedMarks.map((mark) =>
      Object.freeze({
        key: mark.key,
        start: mark.start,
        end: mark.end,
        value: cborToClipboardJson(mark.value),
      }),
    );

    const sortedInlines = [...text.inlines].sort(
      (a, b) => a.index - b.index || compareLex(a.kind, b.kind),
    );
    const inlines: ArcaSerializedInlineAtom[] = sortedInlines.map((inline) =>
      Object.freeze({
        index: inline.index,
        kind: inline.kind,
        value: cborToClipboardJson(inline.value),
      }),
    );

    return Object.freeze({
      id: normalizeArcaHexId(text.id),
      visibleText: text.visibleText,
      marks: Object.freeze(marks),
      inlines: Object.freeze(inlines),
    });
  });

  const commentTextIds = Array.from(state.comments.keys())
    .map((key) => ({ raw: key, normalized: normalizeArcaHexId(key) }))
    .filter(({ raw }) => (state.comments.get(raw)?.length ?? 0) > 0)
    .sort((a, b) => compareLex(a.normalized, b.normalized));

  if (commentTextIds.length === 0) {
    return Object.freeze({
      version: ARCA_IN_MEMORY_DOCUMENT_VERSION,
      rootChildren,
      blocks: Object.freeze(blocks),
      texts: Object.freeze(texts),
    });
  }

  const commentsRecord: Record<string, readonly ArcaSerializedComment[]> = {};
  for (const { raw, normalized } of commentTextIds) {
    const list = state.comments.get(raw)!;
    const sortedComments = [...list].sort((a, b) =>
      compareLex(normalizeArcaHexId(a.commentIdHex), normalizeArcaHexId(b.commentIdHex)),
    );
    const serializedList: ArcaSerializedComment[] = sortedComments.map((comment) =>
      Object.freeze({
        commentIdHex: normalizeArcaHexId(comment.commentIdHex),
        textIdHex: normalizeArcaHexId(comment.textIdHex),
        start: comment.start,
        end: comment.end,
        status: comment.status,
        messages: Object.freeze(
          comment.messages.map((msg) =>
            Object.freeze({
              operationId: Object.freeze({
                actorIdHex: normalizeArcaHexId(msg.operationId.actorIdHex),
                actorSequence: msg.operationId.actorSequence,
                operationIndex: msg.operationId.operationIndex,
              }),
              author: serializeAuthor(msg.author),
              body: msg.body,
            }),
          ),
        ),
        quotedContext: comment.quotedContext,
        createdBy: serializeAuthor(comment.createdBy),
      }),
    );
    setOwnDataProperty(commentsRecord, normalized, Object.freeze(serializedList));
  }

  return Object.freeze({
    version: ARCA_IN_MEMORY_DOCUMENT_VERSION,
    rootChildren,
    blocks: Object.freeze(blocks),
    texts: Object.freeze(texts),
    comments: Object.freeze(commentsRecord),
  });
}

// ---------------------------------------------------------------------------
// Strict validated import
// ---------------------------------------------------------------------------

/**
 * Strictly validates and decodes a serialized `ArcaInMemoryDocumentSnapshotV1` (object or JSON
 * string), enforcing version, DoS bounds, hex ID normalization, and full referential consistency.
 * Throws a typed `ArcaError` (`InvalidRange`) on any malformed or inconsistent payload.
 */
export function deserializeInMemoryDocument(
  input: ArcaInMemoryDocumentSnapshotV1 | string,
): ArcaInMemoryDocumentState {
  let raw: unknown;
  if (typeof input === "string") {
    if (input.length === 0 || input.length > MAX_SNAPSHOT_JSON_CHARS) {
      failSnapshot(`JSON payload length must be between 1 and ${MAX_SNAPSHOT_JSON_CHARS} chars`);
    }
    try {
      raw = JSON.parse(input);
    } catch {
      failSnapshot("input is not valid JSON");
    }
  } else {
    raw = input;
  }

  if (!isPlainRecord(raw)) {
    failSnapshot("root must be a JSON object");
  }
  if (raw["version"] !== ARCA_IN_MEMORY_DOCUMENT_VERSION) {
    failSnapshot(`unsupported version ${String(raw["version"])}; expected ${ARCA_IN_MEMORY_DOCUMENT_VERSION}`);
  }

  // 1. rootChildren
  const rawRoots = raw["rootChildren"];
  if (!Array.isArray(rawRoots) || rawRoots.length > MAX_SNAPSHOT_SLOT_CHILDREN) {
    failSnapshot(`rootChildren must be an array of at most ${MAX_SNAPSHOT_SLOT_CHILDREN} IDs`);
  }
  const rootChildren: string[] = [];
  const rootSet = new Set<string>();
  for (let i = 0; i < rawRoots.length; i += 1) {
    const id = requireHexId32(rawRoots[i], `rootChildren[${i}]`);
    if (rootSet.has(id)) {
      failSnapshot(`duplicate block ID ${id} in rootChildren`);
    }
    rootSet.add(id);
    rootChildren.push(id);
  }

  // 2. texts
  const rawTexts = raw["texts"];
  if (!Array.isArray(rawTexts) || rawTexts.length > MAX_SNAPSHOT_TEXTS) {
    failSnapshot(`texts must be an array of at most ${MAX_SNAPSHOT_TEXTS} entries`);
  }
  const texts = new Map<string, ArcaTextNodeSnapshot>();
  const textScalarLengths = new Map<string, number>();
  for (let i = 0; i < rawTexts.length; i += 1) {
    const rawText = rawTexts[i];
    if (!isPlainRecord(rawText)) {
      failSnapshot(`texts[${i}] must be an object`);
    }
    const id = requireHexId32(rawText["id"], `texts[${i}].id`);
    if (texts.has(id)) {
      failSnapshot(`duplicate text ID ${id}`);
    }
    const visibleText = rawText["visibleText"];
    if (typeof visibleText !== "string" || visibleText.length > MAX_SNAPSHOT_TEXT_CHARS) {
      failSnapshot(`texts[${i}].visibleText must be a string up to ${MAX_SNAPSHOT_TEXT_CHARS} chars`);
    }
    const scalars = Array.from(visibleText);
    const scalarLen = scalars.length;
    textScalarLengths.set(id, scalarLen);

    const rawMarks = rawText["marks"];
    if (!Array.isArray(rawMarks) || rawMarks.length > MAX_SNAPSHOT_MARKS_PER_TEXT) {
      failSnapshot(`texts[${i}].marks must be an array of at most ${MAX_SNAPSHOT_MARKS_PER_TEXT} entries`);
    }
    const marks: MarkRangeView[] = [];
    for (let j = 0; j < rawMarks.length; j += 1) {
      const rawMark = rawMarks[j];
      if (!isPlainRecord(rawMark)) {
        failSnapshot(`texts[${i}].marks[${j}] must be an object`);
      }
      const key = requireIdentifier(rawMark["key"], `texts[${i}].marks[${j}].key`);
      const start = requireNonNegativeInt(rawMark["start"], `texts[${i}].marks[${j}].start`);
      const end = requireNonNegativeInt(rawMark["end"], `texts[${i}].marks[${j}].end`);
      if (end <= start || end > scalarLen) {
        failSnapshot(
          `texts[${i}].marks[${j}] range [${start}, ${end}) is out of bounds for scalar length ${scalarLen}`,
        );
      }
      const value = clipboardJsonToCbor(rawMark["value"]);
      if (value === null) {
        failSnapshot(`texts[${i}].marks[${j}].value is not a valid lossless CBOR JSON value`);
      }
      marks.push(Object.freeze({ key, start, end, value }));
    }

    const rawInlines = rawText["inlines"];
    if (!Array.isArray(rawInlines) || rawInlines.length > MAX_SNAPSHOT_INLINES_PER_TEXT) {
      failSnapshot(
        `texts[${i}].inlines must be an array of at most ${MAX_SNAPSHOT_INLINES_PER_TEXT} entries`,
      );
    }
    const inlines: InlineView[] = [];
    const seenInlineIndices = new Set<number>();
    for (let j = 0; j < rawInlines.length; j += 1) {
      const rawInline = rawInlines[j];
      if (!isPlainRecord(rawInline)) {
        failSnapshot(`texts[${i}].inlines[${j}] must be an object`);
      }
      const index = requireNonNegativeInt(rawInline["index"], `texts[${i}].inlines[${j}].index`);
      if (index >= scalarLen || scalars[index] !== "\uFFFC") {
        failSnapshot(
          `texts[${i}].inlines[${j}].index (${index}) must reference a U+FFFC placeholder scalar`,
        );
      }
      if (seenInlineIndices.has(index)) {
        failSnapshot(`texts[${i}].inlines has duplicate inline atom at scalar index ${index}`);
      }
      seenInlineIndices.add(index);
      const kind = requireIdentifier(rawInline["kind"], `texts[${i}].inlines[${j}].kind`);
      if (!VALID_INLINE_KINDS.has(kind)) {
        failSnapshot(`texts[${i}].inlines[${j}].kind "${kind}" is not a canonical inline kind`);
      }
      const value = clipboardJsonToCbor(rawInline["value"]);
      if (value === null) {
        failSnapshot(`texts[${i}].inlines[${j}].value is not a valid lossless CBOR JSON value`);
      }
      inlines.push(Object.freeze({ index, kind, value }));
    }
    inlines.sort((a, b) => a.index - b.index);

    texts.set(
      id,
      Object.freeze({
        id,
        visibleText,
        marks: Object.freeze(marks),
        inlines: Object.freeze(inlines),
      }),
    );
  }

  // 3. blocks
  const rawBlocks = raw["blocks"];
  if (!Array.isArray(rawBlocks) || rawBlocks.length > MAX_SNAPSHOT_BLOCKS) {
    failSnapshot(`blocks must be an array of at most ${MAX_SNAPSHOT_BLOCKS} entries`);
  }
  const blocks = new Map<string, ArcaBlockNodeSnapshot>();
  for (let i = 0; i < rawBlocks.length; i += 1) {
    const rawBlock = rawBlocks[i];
    if (!isPlainRecord(rawBlock)) {
      failSnapshot(`blocks[${i}] must be an object`);
    }
    const id = requireHexId32(rawBlock["id"], `blocks[${i}].id`);
    if (blocks.has(id)) {
      failSnapshot(`duplicate block ID ${id}`);
    }
    const typeId = requireIdentifier(rawBlock["typeId"], `blocks[${i}].typeId`);
    const schemaVersion = rawBlock["schemaVersion"];
    if (
      typeof schemaVersion !== "number" ||
      !Number.isSafeInteger(schemaVersion) ||
      schemaVersion < 1
    ) {
      failSnapshot(`blocks[${i}].schemaVersion must be a positive safe integer`);
    }
    const lifecycle = deserializeLifecycle(rawBlock["lifecycle"], `blocks[${i}].lifecycle`);

    const rawFields = rawBlock["fields"];
    if (!isPlainRecord(rawFields)) {
      failSnapshot(`blocks[${i}].fields must be an object`);
    }
    const fieldKeys = Object.keys(rawFields);
    if (fieldKeys.length > MAX_SNAPSHOT_FIELDS_PER_BLOCK) {
      failSnapshot(
        `blocks[${i}].fields exceeds maximum limit (${MAX_SNAPSHOT_FIELDS_PER_BLOCK})`,
      );
    }
    const fields = new Map<string, FieldView>();
    for (const fieldName of fieldKeys) {
      requireIdentifier(fieldName, `blocks[${i}].fields key`);
      const fieldView = deserializeFieldView(
        rawFields[fieldName],
        `blocks[${i}].fields["${fieldName}"]`,
      );
      if (fieldView.kind === "ownedText" && !texts.has(fieldView.textIdHex)) {
        failSnapshot(
          `blocks[${i}].fields["${fieldName}"] references missing text ${fieldView.textIdHex}`,
        );
      }
      fields.set(fieldName, fieldView);
    }

    const rawSlots = rawBlock["slots"];
    if (!isPlainRecord(rawSlots)) {
      failSnapshot(`blocks[${i}].slots must be an object`);
    }
    const slotKeys = Object.keys(rawSlots);
    if (slotKeys.length > MAX_SNAPSHOT_SLOTS_PER_BLOCK) {
      failSnapshot(`blocks[${i}].slots exceeds maximum limit (${MAX_SNAPSHOT_SLOTS_PER_BLOCK})`);
    }
    const slots = new Map<string, readonly string[]>();
    for (const slotName of slotKeys) {
      requireIdentifier(slotName, `blocks[${i}].slots key`);
      const rawChildren = rawSlots[slotName];
      if (!Array.isArray(rawChildren) || rawChildren.length > MAX_SNAPSHOT_SLOT_CHILDREN) {
        failSnapshot(
          `blocks[${i}].slots["${slotName}"] must be an array of at most ${MAX_SNAPSHOT_SLOT_CHILDREN} IDs`,
        );
      }
      const childIds: string[] = [];
      const seenSlotChildren = new Set<string>();
      for (let c = 0; c < rawChildren.length; c += 1) {
        const childId = requireHexId32(
          rawChildren[c],
          `blocks[${i}].slots["${slotName}"][${c}]`,
        );
        if (seenSlotChildren.has(childId)) {
          failSnapshot(`duplicate child ID ${childId} in blocks[${i}].slots["${slotName}"]`);
        }
        seenSlotChildren.add(childId);
        childIds.push(childId);
      }
      if (childIds.length > 0) {
        slots.set(slotName, Object.freeze(childIds));
      }
    }

    blocks.set(
      id,
      Object.freeze({
        id,
        typeId,
        schemaVersion,
        lifecycle,
        fields,
        slots,
      }),
    );
  }

  // 4. Referential consistency for rootChildren, slots, lifecycles, and acyclicity
  const attachedParentByChild = new Map<string, string>();
  for (let i = 0; i < rootChildren.length; i += 1) {
    const rootId = rootChildren[i]!;
    const block = blocks.get(rootId);
    if (block === undefined) {
      failSnapshot(`rootChildren references missing block ${rootId}`);
    }
    if (
      block.lifecycle.state !== "attached" ||
      block.lifecycle.target.kind !== "scopeRoot"
    ) {
      failSnapshot(`rootChildren entry ${rootId} must have attached scopeRoot lifecycle`);
    }
    if (block.lifecycle.index !== i) {
      failSnapshot(
        `rootChildren[${i}] block ${rootId} has lifecycle.index ${block.lifecycle.index}; expected ${i}`,
      );
    }
    attachedParentByChild.set(rootId, "scopeRoot");
  }

  for (const [parentId, parentBlock] of blocks) {
    if (parentBlock.lifecycle.state !== "attached") {
      if (parentBlock.slots.size > 0) {
        failSnapshot(
          `${parentBlock.lifecycle.state} block ${parentId} cannot hold children in slots`,
        );
      }
      continue;
    }
    for (const [slotName, children] of parentBlock.slots) {
      for (let i = 0; i < children.length; i += 1) {
        const childId = children[i]!;
        if (childId === parentId) {
          failSnapshot(`block ${parentId} cannot contain itself in slot "${slotName}"`);
        }
        const childBlock = blocks.get(childId);
        if (childBlock === undefined) {
          failSnapshot(`block ${parentId} slot "${slotName}" references missing child ${childId}`);
        }
        if (attachedParentByChild.has(childId)) {
          failSnapshot(`block ${childId} is attached in more than one parent container`);
        }
        if (
          childBlock.lifecycle.state !== "attached" ||
          childBlock.lifecycle.target.kind !== "slot" ||
          normalizeArcaHexId(childBlock.lifecycle.target.parentIdHex) !== parentId ||
          childBlock.lifecycle.target.slot !== slotName
        ) {
          failSnapshot(
            `child block ${childId} lifecycle does not match parent ${parentId} slot "${slotName}"`,
          );
        }
        if (childBlock.lifecycle.index !== i) {
          failSnapshot(
            `child block ${childId} in parent ${parentId} slot "${slotName}"[${i}] has lifecycle.index ${childBlock.lifecycle.index}; expected ${i}`,
          );
        }
        attachedParentByChild.set(childId, `${parentId}:${slotName}`);
      }
    }
  }

  for (const [blockId, block] of blocks) {
    if (block.lifecycle.state === "attached") {
      const target = block.lifecycle.target;
      if (target.kind === "scopeRoot") {
        if (!rootSet.has(blockId)) {
          failSnapshot(`attached scopeRoot block ${blockId} is missing from rootChildren`);
        }
      } else {
        const parent = blocks.get(normalizeArcaHexId(target.parentIdHex));
        const slotChildren = parent?.slots.get(target.slot);
        if (!slotChildren || !slotChildren.includes(blockId)) {
          failSnapshot(
            `attached block ${blockId} is missing from parent ${target.parentIdHex} slot "${target.slot}"`,
          );
        }
      }
    }
  }

  // Iterative acyclicity check across all slot edges (avoids JS call-stack overflow on deep chains)
  const visitState = new Map<string, 1 | 2>();
  const dfsStack: Array<{
    readonly id: string;
    readonly children: readonly string[];
    nextIdx: number;
  }> = [];

  const collectSlotChildren = (nodeId: string): readonly string[] => {
    const block = blocks.get(nodeId);
    if (block === undefined || block.slots.size === 0) {
      return [];
    }
    const out: string[] = [];
    for (const children of block.slots.values()) {
      for (const childId of children) {
        out.push(childId);
      }
    }
    return out;
  };

  for (const startId of blocks.keys()) {
    if (visitState.get(startId) === 2) {
      continue;
    }
    visitState.set(startId, 1);
    dfsStack.push({ id: startId, children: collectSlotChildren(startId), nextIdx: 0 });
    while (dfsStack.length > 0) {
      const top = dfsStack[dfsStack.length - 1]!;
      if (top.nextIdx < top.children.length) {
        const childId = top.children[top.nextIdx]!;
        top.nextIdx += 1;
        const childState = visitState.get(childId);
        if (childState === 1) {
          failSnapshot(`slot hierarchy contains a cycle involving block ${childId}`);
        }
        if (childState === 2) {
          continue;
        }
        visitState.set(childId, 1);
        dfsStack.push({ id: childId, children: collectSlotChildren(childId), nextIdx: 0 });
      } else {
        visitState.set(top.id, 2);
        dfsStack.pop();
      }
    }
  }

  // 5. Optional comments
  const comments = new Map<string, readonly CommentView[]>();
  const rawComments = raw["comments"];
  if (rawComments !== undefined) {
    if (!isPlainRecord(rawComments)) {
      failSnapshot("comments must be an object keyed by textId when present");
    }
    const rawCommentKeys = Object.keys(rawComments);
    if (rawCommentKeys.length > MAX_SNAPSHOT_TEXTS) {
      failSnapshot(`comments exceeds maximum text key limit (${MAX_SNAPSHOT_TEXTS})`);
    }
    const seenCommentIds = new Set<string>();
    for (const rawTextKey of rawCommentKeys) {
      const textId = requireHexId32(rawTextKey, `comments key "${rawTextKey}"`);
      if (comments.has(textId)) {
        failSnapshot(`duplicate comment key ${textId} after hex normalization`);
      }
      const targetScalarLen = textScalarLengths.get(textId);
      if (targetScalarLen === undefined) {
        failSnapshot(`comments key ${textId} references missing text`);
      }
      const rawList = rawComments[rawTextKey];
      if (!Array.isArray(rawList) || rawList.length > MAX_SNAPSHOT_COMMENTS_PER_TEXT) {
        failSnapshot(
          `comments["${rawTextKey}"] must be an array of at most ${MAX_SNAPSHOT_COMMENTS_PER_TEXT} entries`,
        );
      }
      const parsedList: CommentView[] = [];
      for (let i = 0; i < rawList.length; i += 1) {
        const rawComment = rawList[i];
        if (!isPlainRecord(rawComment)) {
          failSnapshot(`comments["${rawTextKey}"][${i}] must be an object`);
        }
        const commentIdHex = requireHexId32(
          rawComment["commentIdHex"],
          `comments["${rawTextKey}"][${i}].commentIdHex`,
        );
        if (seenCommentIds.has(commentIdHex)) {
          failSnapshot(`duplicate commentIdHex ${commentIdHex}`);
        }
        seenCommentIds.add(commentIdHex);
        const commentTextIdHex = requireHexId32(
          rawComment["textIdHex"],
          `comments["${rawTextKey}"][${i}].textIdHex`,
        );
        if (commentTextIdHex !== textId) {
          failSnapshot(
            `comments["${rawTextKey}"][${i}].textIdHex (${commentTextIdHex}) does not match map key ${textId}`,
          );
        }
        const start = requireNonNegativeInt(
          rawComment["start"],
          `comments["${rawTextKey}"][${i}].start`,
        );
        const end = requireNonNegativeInt(
          rawComment["end"],
          `comments["${rawTextKey}"][${i}].end`,
        );
        if (end < start || end > targetScalarLen) {
          failSnapshot(
            `comments["${rawTextKey}"][${i}] range [${start}, ${end}) exceeds text scalar length ${targetScalarLen}`,
          );
        }
        const rawStatus = rawComment["status"];
        if (rawStatus !== "open" && rawStatus !== "resolved") {
          failSnapshot(`comments["${rawTextKey}"][${i}].status must be "open" or "resolved"`);
        }
        const quotedContextRaw = rawComment["quotedContext"];
        if (
          quotedContextRaw !== null &&
          (typeof quotedContextRaw !== "string" ||
            quotedContextRaw.length > MAX_SNAPSHOT_TEXT_CHARS)
        ) {
          failSnapshot(`comments["${rawTextKey}"][${i}].quotedContext must be string or null`);
        }
        const createdBy = deserializeAuthor(
          rawComment["createdBy"],
          `comments["${rawTextKey}"][${i}].createdBy`,
        );
        const rawMessages = rawComment["messages"];
        if (
          !Array.isArray(rawMessages) ||
          rawMessages.length > MAX_SNAPSHOT_MESSAGES_PER_COMMENT
        ) {
          failSnapshot(
            `comments["${rawTextKey}"][${i}].messages must be an array of at most ${MAX_SNAPSHOT_MESSAGES_PER_COMMENT} entries`,
          );
        }
        const messages: CommentMessageView[] = [];
        for (let m = 0; m < rawMessages.length; m += 1) {
          const rawMsg = rawMessages[m];
          if (!isPlainRecord(rawMsg)) {
            failSnapshot(`comments["${rawTextKey}"][${i}].messages[${m}] must be an object`);
          }
          const rawOpId = rawMsg["operationId"];
          if (!isPlainRecord(rawOpId)) {
            failSnapshot(
              `comments["${rawTextKey}"][${i}].messages[${m}].operationId must be an object`,
            );
          }
          const operationId = Object.freeze({
            actorIdHex: requireHexId32(
              rawOpId["actorIdHex"],
              `comments["${rawTextKey}"][${i}].messages[${m}].operationId.actorIdHex`,
            ),
            actorSequence: requireNonNegativeInt(
              rawOpId["actorSequence"],
              `comments["${rawTextKey}"][${i}].messages[${m}].operationId.actorSequence`,
            ),
            operationIndex: requireNonNegativeInt(
              rawOpId["operationIndex"],
              `comments["${rawTextKey}"][${i}].messages[${m}].operationId.operationIndex`,
            ),
          });
          const author = deserializeAuthor(
            rawMsg["author"],
            `comments["${rawTextKey}"][${i}].messages[${m}].author`,
          );
          const body = rawMsg["body"];
          if (typeof body !== "string" || body.length > MAX_SNAPSHOT_TEXT_CHARS) {
            failSnapshot(
              `comments["${rawTextKey}"][${i}].messages[${m}].body must be a bounded string`,
            );
          }
          messages.push(Object.freeze({ operationId, author, body }));
        }
        parsedList.push(
          Object.freeze({
            commentIdHex,
            textIdHex: commentTextIdHex,
            start,
            end,
            status: rawStatus,
            messages: Object.freeze(messages),
            quotedContext: quotedContextRaw,
            createdBy,
          }),
        );
      }
      parsedList.sort((a, b) => compareLex(a.commentIdHex, b.commentIdHex));
      if (parsedList.length > 0) {
        comments.set(textId, Object.freeze(parsedList));
      }
    }
  }

  return Object.freeze({
    rootChildren: Object.freeze(rootChildren),
    blocks,
    texts,
    comments,
  });
}

/**
 * Advances a monotonic hex ID counter floor past the highest 32-hex ID in `hexIds`
 * (staying safely below `u128::MAX`) so subsequent `createBlock()` calls never collide.
 */
export function computeNextInMemoryIdCounter(
  currentCounter: bigint,
  hexIds: Iterable<string>,
): bigint {
  let highest = currentCounter;
  for (const rawId of hexIds) {
    if (!HEX_32_PATTERN.test(rawId)) {
      continue;
    }
    const value = BigInt(`0x${rawId}`);
    if (value <= MAX_ADVANCEABLE_HEX_ID && value > highest) {
      highest = value;
    }
  }
  return highest;
}

// ---------------------------------------------------------------------------
// Whole-document plain-text & semantic HTML convenience exporters
// ---------------------------------------------------------------------------

function collectDocumentTextSlices(
  rootChildren: readonly string[],
  getBlock: (id: string) => ArcaBlockNodeSnapshot | null,
  getText: (id: string) => ArcaTextNodeSnapshot | null,
): readonly ArcaSerializableSlice[] {
  const slices: ArcaSerializableSlice[] = [];
  const visited = new Set<string>();
  const stack: string[] = [];

  for (let i = rootChildren.length - 1; i >= 0; i -= 1) {
    stack.push(rootChildren[i]!);
  }

  while (stack.length > 0) {
    const id = normalizeArcaHexId(stack.pop()!);
    if (visited.has(id)) {
      continue;
    }
    visited.add(id);
    const block = getBlock(id);
    if (block === null) {
      continue;
    }
    const textId = readBlockPrimaryOwnedTextId(block);
    if (textId !== null) {
      const text = getText(textId);
      if (text !== null) {
        slices.push(
          Object.freeze({
            block,
            text,
            fromUtf16: 0,
            toUtf16: text.visibleText.length,
          }),
        );
      }
    }
    const slotNames = orderedTraversalSlotNames(block);
    for (let s = slotNames.length - 1; s >= 0; s -= 1) {
      const children = block.slots.get(slotNames[s]!);
      if (children !== undefined) {
        for (let c = children.length - 1; c >= 0; c -= 1) {
          stack.push(children[c]!);
        }
      }
    }
  }

  return slices;
}

/** Renders the full document's visible text (in canonical traversal order) via `serializeDocumentRange`. */
export function exportInMemoryDocumentPlainText(
  rootChildren: readonly string[],
  getBlock: (id: string) => ArcaBlockNodeSnapshot | null,
  getText: (id: string) => ArcaTextNodeSnapshot | null,
): string {
  const slices = collectDocumentTextSlices(rootChildren, getBlock, getText);
  if (slices.length === 0) {
    return "";
  }
  return serializeDocumentRange(slices).plain;
}

/** Renders the full document as escaped semantic HTML (in canonical traversal order) via `serializeDocumentRange`. */
export function exportInMemoryDocumentHtml(
  rootChildren: readonly string[],
  getBlock: (id: string) => ArcaBlockNodeSnapshot | null,
  getText: (id: string) => ArcaTextNodeSnapshot | null,
): string {
  const slices = collectDocumentTextSlices(rootChildren, getBlock, getText);
  if (slices.length === 0) {
    return "";
  }
  return serializeDocumentRange(slices).html;
}
