import {
  Cbor,
  encodeHostStep,
  encodeHostTransaction,
  type BlockRef,
  type CborValue,
  type CommentView,
  type ComponentLifecycleView,
  type ComponentView,
  type CreatedIdentity,
  type FieldView,
  type HostStepCommand,
  type InlineKind,
  type InlineView,
  type MarkBoundaryMode,
  type MarkRangeView,
  type Patch,
  type PlacementTarget,
  type RegistryKey,
  type TextView,
} from "@arca9/collab/client";

import {
  createArcaSerialQueue,
  createHostBackedBlockOps,
  type ArcaAtomicTxSession,
  type ArcaSerialQueue,
} from "./data_source_ops";
import {
  computeFlatListOrdinals,
  computeFootnoteIndex,
  computeTableOfContents,
  deriveDatasetChartProjection,
  deriveDatasetTableProjection,
  orderedTraversalSlotNames,
} from "./derivations";
import {
  blockTypeIdForSpec,
  computeMoveByDeltaNeighbors,
  countUnicodeScalars,
  inheritedSplitFields,
  initialFieldsForBlockSpec,
  isArcaMarkActiveAcrossRange,
  isTableRowHeader,
  resolveArcaPlacement,
  textPolicyForBlockType,
  withCellAttributeHeader,
  type ArcaBlockCreateSpec,
  type ArcaBlockPlacement,
  type ArcaColumnResult,
  type ArcaConvertBlockResult,
  type ArcaCreatedBlockResult,
  type ArcaDeleteBlockResult,
  type ArcaMergeBlockResult,
  type ArcaPendingMarkOp,
  type ArcaSplitBlockOptions,
  type ArcaSplitBlockResult,
  type ArcaTableColumnResult,
  type ArcaTableRowResult,
} from "./editor_commands";
import {
  applyInMemoryClearMark,
  applyInMemorySetMark,
  concatInMemoryTextSnapshots,
  makeInMemoryHeaderAttr,
  sliceInMemoryTextSnapshot,
  spliceInMemoryText,
} from "./in_memory_ops";
import {
  blockSnapshotFromComponentView,
  getBlockSlotChildren,
  normalizeArcaHexId,
  readBlockIntField,
  readBlockMapField,
  readBlockOwnedTextId,
  readBlockPrimaryOwnedTextId,
  readBlockReferenceField,
  readBlockStringField,
  textSnapshotFromTextView,
  type ArcaBlockChartProjection,
  type ArcaBlockNodeSnapshot,
  type ArcaBlockTableProjection,
  type ArcaFootnoteIndex,
  type ArcaListOrdinalEntry,
  type ArcaTextNodeSnapshot,
  type ArcaTocEntry,
} from "./types";

export type ArcaUnsubscribe = () => void;

/**
 * Granular block data source contract designed for React `useSyncExternalStore`.
 *
 * Every getter returns a referentially stable snapshot whenever its slice is unchanged,
 * and every per-key subscriber fires ONLY when its specific slice actually changes.
 */
export interface ArcaBlockDataSource {
  readonly canEditInline: boolean;
  canUndo(): boolean;
  canRedo(): boolean;

  getRootChildren(): readonly string[];
  subscribeRootChildren(listener: () => void): ArcaUnsubscribe;

  getBlock(blockId: string): ArcaBlockNodeSnapshot | null;
  subscribeBlock(blockId: string, listener: () => void): ArcaUnsubscribe;

  getSlotChildren(parentId: string, slot: string): readonly string[];

  getText(textId: string): ArcaTextNodeSnapshot | null;
  subscribeText(textId: string, listener: () => void): ArcaUnsubscribe;

  getListOrdinal(blockId: string): ArcaListOrdinalEntry | null;
  subscribeListOrdinal(blockId: string, listener: () => void): ArcaUnsubscribe;

  getTocEntries(): readonly ArcaTocEntry[];
  subscribeToc(listener: () => void): ArcaUnsubscribe;

  getFootnoteIndex(): ArcaFootnoteIndex;
  subscribeFootnotes(listener: () => void): ArcaUnsubscribe;

  getTableProjection(viewId: string): ArcaBlockTableProjection | null;
  subscribeTableProjection(viewId: string, listener: () => void): ArcaUnsubscribe;

  getChartProjection(viewId: string): ArcaBlockChartProjection | null;
  subscribeChartProjection(viewId: string, listener: () => void): ArcaUnsubscribe;

  getComments(textId: string): readonly CommentView[];
  subscribeComments(textId: string, listener: () => void): ArcaUnsubscribe;

  setBlockField(
    componentId: string,
    field: string,
    key: string | null,
    value: CborValue | null,
  ): Promise<void>;
  replaceTextUtf16Range(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
  ): Promise<void>;
  replaceTextUtf16RangeWithMarks(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
    markOps: readonly ArcaPendingMarkOp[],
  ): Promise<void>;

  setTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void>;
  clearTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void>;
  toggleTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value?: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean>;
  insertTextInline(
    textId: string,
    scalarIndex: number,
    inlineKind: InlineKind,
    value: CborValue,
    replaceEndScalar?: number,
  ): Promise<void>;

  createBlock(
    spec: ArcaBlockCreateSpec,
    placement?: ArcaBlockPlacement,
  ): Promise<ArcaCreatedBlockResult>;
  splitBlock(
    blockId: string,
    splitUtf16Offset: number,
    options?: ArcaSplitBlockOptions,
  ): Promise<ArcaSplitBlockResult>;
  mergeWithPreviousBlock(blockId: string): Promise<ArcaMergeBlockResult>;
  convertBlock(
    blockId: string,
    targetSpec: ArcaBlockCreateSpec,
  ): Promise<ArcaConvertBlockResult>;
  moveBlock(
    blockId: string,
    target: PlacementTarget,
    before: BlockRef,
    after: BlockRef,
  ): Promise<void>;
  moveBlockByDelta(blockId: string, delta: -1 | 1): Promise<boolean>;
  deleteBlock(blockId: string): Promise<ArcaDeleteBlockResult>;
  indentBlock(blockId: string, delta: -1 | 1): Promise<number>;

  addTableRow(tableId: string, afterRowId?: string): Promise<ArcaTableRowResult>;
  deleteTableRow(tableId: string, rowId: string): Promise<void>;
  addTableColumn(
    tableId: string,
    afterColumnId?: string,
  ): Promise<ArcaTableColumnResult>;
  deleteTableColumn(tableId: string, columnId: string): Promise<void>;
  toggleTableHeaderRow(tableId: string, rowId: string): Promise<boolean>;
  addColumn(groupId: string, afterColumnId?: string): Promise<ArcaColumnResult>;
  deleteColumn(groupId: string, columnId: string): Promise<void>;

  undo(): Promise<void>;
  redo(): Promise<void>;
  closeUndoGroup(): Promise<void>;

  dispose(): void;
}

/** Structural patch-event interface satisfied by `ArcaPatchStreamEvent` (WASM-free). */
export interface ArcaEmbeddedPatchEventLike {
  readonly revision: number;
  readonly source: string;
  readonly patches: readonly Patch[];
}

/** Structural snapshot interface satisfied by `ArcaReactStore.getSnapshot()`. */
export interface ArcaEmbeddedSnapshotLike {
  readonly revision: number;
}

/**
 * Structural interface matching `ArcaReactStore` so `src/blocks/` adapts embedded
 * stores without importing WASM or `src/index.tsx`.
 */
export interface ArcaEmbeddedStoreLike {
  subscribe(listener: () => void): () => void;
  subscribePatches(listener: (event: ArcaEmbeddedPatchEventLike) => void): () => void;
  getSnapshot?(): ArcaEmbeddedSnapshotLike;
  rootChildren(): readonly string[];
  readComponent(componentIdHex: string): ComponentView;
  readChildren(target: PlacementTarget): readonly string[];
  readText(textIdHex: string): TextView;
  readCommentIds(): readonly string[];
  readComment(commentIdHex: string): CommentView;
  registryKeys?(): readonly RegistryKey[];
  beginTransaction?(undoable?: boolean): bigint;
  executeHostCommand?(
    txHandle: number | bigint,
    command: Uint8Array,
  ): { readonly created: readonly CreatedIdentity[] };
  commitTransaction?(txHandle: number | bigint): unknown;
  abortTransaction?(txHandle: number | bigint): void;
  transactHostCommand(
    undoable: boolean,
    command: Uint8Array,
  ): { readonly created?: readonly CreatedIdentity[] } | unknown;
  replaceUtf16Range(
    textIdHex: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertStr: string,
  ): unknown;
  canUndo(): boolean;
  canRedo(): boolean;
  undoSession(): unknown;
  redoSession(): unknown;
  closeUndoGroup(): void;
}

/** Structural thin-store snapshot interface satisfied by `ArcaThinReactStore.getSnapshot()`. */
export interface ArcaThinSnapshotLike {
  readonly status: string;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  readonly reconnectCount?: number;
  readonly registryKeys?: readonly RegistryKey[];
}

/** Structural thin patch-event interface satisfied by `ArcaThinPatchEvent`. */
export interface ArcaThinPatchEventLike {
  readonly patches: readonly Patch[];
  readonly resynchronize?: boolean;
}

/** Structural command options satisfied by `ArcaThinCommandOptions`. */
export interface ArcaThinCommandOptionsLike {
  readonly undoable?: boolean;
  readonly undoGroup?: string | null;
}

/** Structural command outcome satisfied by `ArcaThinCommandOutcome`. */
export interface ArcaThinCommandOutcomeLike {
  readonly created?: readonly CreatedIdentity[];
}

/**
 * Structural interface matching `ArcaThinReactStore` (100% WASM-free).
 */
export interface ArcaThinStoreLike {
  subscribe(listener: () => void): () => void;
  subscribePatches(listener: (event: ArcaThinPatchEventLike) => void): () => void;
  getSnapshot(): ArcaThinSnapshotLike;
  rootChildren(): Promise<readonly string[]>;
  readComponent(componentIdHex: string): Promise<ComponentView>;
  readChildren(target: PlacementTarget): Promise<readonly string[]>;
  readText(textIdHex: string): Promise<TextView>;
  readCommentIds(): Promise<readonly string[]>;
  readComment(commentIdHex: string): Promise<CommentView>;
  readRegistryKeys?(): Promise<readonly RegistryKey[]>;
  executeStep(
    step: HostStepCommand,
    options?: ArcaThinCommandOptionsLike,
  ): Promise<ArcaThinCommandOutcomeLike | unknown>;
  executeTransaction?(
    steps: readonly HostStepCommand[],
    options?: ArcaThinCommandOptionsLike,
  ): Promise<ArcaThinCommandOutcomeLike | unknown>;
  undo(): Promise<unknown>;
  redo(): Promise<unknown>;
  closeUndoGroup(): Promise<unknown>;
}

// MARK: - Structural Equality Helpers (Guarantee Object.is Stability)

const EMPTY_STRING_ARRAY: readonly string[] = Object.freeze([]);
const EMPTY_COMMENTS: readonly CommentView[] = Object.freeze([]);
const EMPTY_TOC: readonly ArcaTocEntry[] = Object.freeze([]);
const EMPTY_FOOTNOTES: ArcaFootnoteIndex = Object.freeze({
  entries: Object.freeze([]),
  byIdentifier: new Map(),
});

const DERIVATION_RELEVANT_FIELDS = new Set<string>([
  "list_type",
  "list_style",
  "list_id",
  "list_start",
  "list_restart",
  "list_levels",
  "indent",
  "checked",
  "level",
  "identifier",
]);

function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a === b) {
    return true;
  }
  if (a.byteLength !== b.byteLength) {
    return false;
  }
  for (let i = 0; i < a.byteLength; i += 1) {
    if (a[i] !== b[i]) {
      return false;
    }
  }
  return true;
}

function cborEqual(a: CborValue, b: CborValue): boolean {
  if (a === b) {
    return true;
  }
  if (a.kind !== b.kind) {
    return false;
  }
  switch (a.kind) {
    case "null":
      return true;
    case "bool":
      return a.value === (b as typeof a).value;
    case "uint":
    case "nint":
      return a.value === (b as typeof a).value;
    case "text":
      return a.value === (b as typeof a).value;
    case "bytes":
      return bytesEqual(a.value, (b as typeof a).value);
    case "array": {
      const other = (b as typeof a).value;
      if (a.value.length !== other.length) {
        return false;
      }
      for (let i = 0; i < a.value.length; i += 1) {
        if (!cborEqual(a.value[i]!, other[i]!)) {
          return false;
        }
      }
      return true;
    }
    case "map": {
      const other = (b as typeof a).value;
      if (a.value.length !== other.length) {
        return false;
      }
      for (let i = 0; i < a.value.length; i += 1) {
        const [ak, av] = a.value[i]!;
        const [bk, bv] = other[i]!;
        if (!cborEqual(ak, bk) || !cborEqual(av, bv)) {
          return false;
        }
      }
      return true;
    }
  }
}

function stringArrayEqual(a: readonly string[], b: readonly string[]): boolean {
  if (a === b) {
    return true;
  }
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) {
      return false;
    }
  }
  return true;
}

function lifecycleEqual(
  a: ComponentLifecycleView,
  b: ComponentLifecycleView,
): boolean {
  if (a === b) {
    return true;
  }
  if (a.state !== b.state) {
    return false;
  }
  if (a.state === "attached" && b.state === "attached") {
    if (a.index !== b.index || a.target.kind !== b.target.kind) {
      return false;
    }
    if (a.target.kind === "slot" && b.target.kind === "slot") {
      return (
        a.target.parentIdHex === b.target.parentIdHex &&
        a.target.slot === b.target.slot
      );
    }
    return true;
  }
  return true;
}

function fieldViewEqual(a: FieldView, b: FieldView): boolean {
  if (a === b) {
    return true;
  }
  if (a.kind !== b.kind) {
    return false;
  }
  switch (a.kind) {
    case "value": {
      const other = b as typeof a;
      if (a.isSet !== other.isSet) {
        return false;
      }
      if (!a.isSet || !other.isSet) {
        return true;
      }
      return cborEqual(a.value, other.value);
    }
    case "map": {
      const other = (b as typeof a).entries;
      if (a.entries.size !== other.size) {
        return false;
      }
      for (const [k, v] of a.entries) {
        const ov = other.get(k);
        if (ov === undefined || !cborEqual(v, ov)) {
          return false;
        }
      }
      return true;
    }
    case "ownedText":
      return a.textIdHex === (b as typeof a).textIdHex;
    case "reference": {
      const other = (b as typeof a).reference;
      return (
        a.reference.targetScopeIdHex === other.targetScopeIdHex &&
        a.reference.targetComponentIdHex === other.targetComponentIdHex
      );
    }
  }
}

function blockSnapshotEqual(
  a: ArcaBlockNodeSnapshot,
  b: ArcaBlockNodeSnapshot,
): boolean {
  if (a === b) {
    return true;
  }
  if (
    a.id !== b.id ||
    a.typeId !== b.typeId ||
    a.schemaVersion !== b.schemaVersion ||
    !lifecycleEqual(a.lifecycle, b.lifecycle) ||
    a.fields.size !== b.fields.size ||
    a.slots.size !== b.slots.size
  ) {
    return false;
  }
  for (const [k, v] of a.fields) {
    const ov = b.fields.get(k);
    if (!ov || !fieldViewEqual(v, ov)) {
      return false;
    }
  }
  for (const [slot, children] of a.slots) {
    const otherChildren = b.slots.get(slot);
    if (!otherChildren || !stringArrayEqual(children, otherChildren)) {
      return false;
    }
  }
  return true;
}

function marksEqual(
  a: readonly MarkRangeView[],
  b: readonly MarkRangeView[],
): boolean {
  if (a === b) {
    return true;
  }
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    const ma = a[i]!;
    const mb = b[i]!;
    if (
      ma.key !== mb.key ||
      ma.start !== mb.start ||
      ma.end !== mb.end ||
      !cborEqual(ma.value, mb.value)
    ) {
      return false;
    }
  }
  return true;
}

function inlinesEqual(
  a: readonly InlineView[],
  b: readonly InlineView[],
): boolean {
  if (a === b) {
    return true;
  }
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    const ia = a[i]!;
    const ib = b[i]!;
    if (
      ia.index !== ib.index ||
      ia.kind !== ib.kind ||
      !cborEqual(ia.value, ib.value)
    ) {
      return false;
    }
  }
  return true;
}

function textSnapshotEqual(
  a: ArcaTextNodeSnapshot,
  b: ArcaTextNodeSnapshot,
): boolean {
  if (a === b) {
    return true;
  }
  return (
    a.id === b.id &&
    a.visibleText === b.visibleText &&
    marksEqual(a.marks, b.marks) &&
    inlinesEqual(a.inlines, b.inlines)
  );
}

function listOrdinalEqual(
  a: ArcaListOrdinalEntry | undefined,
  b: ArcaListOrdinalEntry | undefined,
): boolean {
  if (a === b) {
    return true;
  }
  if (!a || !b) {
    return false;
  }
  return (
    a.componentId === b.componentId &&
    a.kind === b.kind &&
    a.indent === b.indent &&
    a.ordinal === b.ordinal &&
    a.marker === b.marker &&
    a.checked === b.checked &&
    a.listId === b.listId &&
    a.listStyle === b.listStyle
  );
}

function tocEqual(a: readonly ArcaTocEntry[], b: readonly ArcaTocEntry[]): boolean {
  if (a === b) {
    return true;
  }
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    const ea = a[i]!;
    const eb = b[i]!;
    if (
      ea.componentId !== eb.componentId ||
      ea.level !== eb.level ||
      ea.title !== eb.title
    ) {
      return false;
    }
  }
  return true;
}

function footnoteIndexEqual(a: ArcaFootnoteIndex, b: ArcaFootnoteIndex): boolean {
  if (a === b) {
    return true;
  }
  if (a.entries.length !== b.entries.length) {
    return false;
  }
  for (let i = 0; i < a.entries.length; i += 1) {
    const ea = a.entries[i]!;
    const eb = b.entries[i]!;
    if (
      ea.componentId !== eb.componentId ||
      ea.identifier !== eb.identifier ||
      ea.ordinal !== eb.ordinal
    ) {
      return false;
    }
  }
  return true;
}

function tableProjectionEqual(
  a: ArcaBlockTableProjection | undefined,
  b: ArcaBlockTableProjection | undefined,
): boolean {
  if (a === b) {
    return true;
  }
  if (!a || !b) {
    return false;
  }
  if (
    a.componentId !== b.componentId ||
    a.datasetId !== b.datasetId ||
    a.fields.length !== b.fields.length ||
    a.rows.length !== b.rows.length
  ) {
    return false;
  }
  for (let i = 0; i < a.fields.length; i += 1) {
    if (
      a.fields[i]!.fieldId !== b.fields[i]!.fieldId ||
      a.fields[i]!.fieldType !== b.fields[i]!.fieldType
    ) {
      return false;
    }
  }
  for (let i = 0; i < a.rows.length; i += 1) {
    const ra = a.rows[i]!;
    const rb = b.rows[i]!;
    if (ra.rowId !== rb.rowId || ra.cells.length !== rb.cells.length) {
      return false;
    }
    for (let j = 0; j < ra.cells.length; j += 1) {
      const ca = ra.cells[j]!;
      const cb = rb.cells[j]!;
      if (ca.fieldId !== cb.fieldId) {
        return false;
      }
      if (ca.value === cb.value) {
        continue;
      }
      if (
        !ca.value ||
        !cb.value ||
        ca.value.kind !== cb.value.kind ||
        ca.value.value !== cb.value.value
      ) {
        return false;
      }
    }
  }
  return true;
}

function chartProjectionEqual(
  a: ArcaBlockChartProjection | undefined,
  b: ArcaBlockChartProjection | undefined,
): boolean {
  if (a === b) {
    return true;
  }
  if (!a || !b) {
    return false;
  }
  if (
    a.componentId !== b.componentId ||
    a.datasetId !== b.datasetId ||
    a.labelFieldId !== b.labelFieldId ||
    a.valueFieldId !== b.valueFieldId ||
    a.points.length !== b.points.length
  ) {
    return false;
  }
  for (let i = 0; i < a.points.length; i += 1) {
    const pa = a.points[i]!;
    const pb = b.points[i]!;
    if (pa.rowId !== pb.rowId || pa.label !== pb.label || pa.value !== pb.value) {
      return false;
    }
  }
  return true;
}

function authorEqual(a: string | Uint8Array, b: string | Uint8Array): boolean {
  if (typeof a === "string" && typeof b === "string") {
    return a === b;
  }
  if (a instanceof Uint8Array && b instanceof Uint8Array) {
    return bytesEqual(a, b);
  }
  return false;
}

function commentsEqual(
  a: readonly CommentView[],
  b: readonly CommentView[],
): boolean {
  if (a === b) {
    return true;
  }
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    const ca = a[i]!;
    const cb = b[i]!;
    if (
      ca.commentIdHex !== cb.commentIdHex ||
      ca.textIdHex !== cb.textIdHex ||
      ca.start !== cb.start ||
      ca.end !== cb.end ||
      ca.status !== cb.status ||
      ca.quotedContext !== cb.quotedContext ||
      !authorEqual(ca.createdBy, cb.createdBy) ||
      ca.messages.length !== cb.messages.length
    ) {
      return false;
    }
    for (let j = 0; j < ca.messages.length; j += 1) {
      const ma = ca.messages[j]!;
      const mb = cb.messages[j]!;
      if (
        ma.body !== mb.body ||
        !authorEqual(ma.author, mb.author) ||
        ma.operationId.actorIdHex !== mb.operationId.actorIdHex ||
        ma.operationId.actorSequence !== mb.operationId.actorSequence ||
        ma.operationId.operationIndex !== mb.operationId.operationIndex
      ) {
        return false;
      }
    }
  }
  return true;
}

/**
 * Converts a UTF-16 code unit offset in `text` to a Unicode scalar index without
 * splitting surrogate pairs.
 */
export function utf16OffsetToScalarIndex(text: string, utf16Offset: number): number {
  const target = Math.max(0, Math.min(utf16Offset, text.length));
  let pos = 0;
  let scalars = 0;
  while (pos < target) {
    const cp = text.codePointAt(pos)!;
    const step = cp > 0xffff ? 2 : 1;
    if (pos + step > target) {
      break;
    }
    pos += step;
    scalars += 1;
  }
  return scalars;
}

// MARK: - Shared Granular Cache Core

class GranularBlockCache {
  rootChildren: readonly string[] = EMPTY_STRING_ARRAY;
  readonly blocks = new Map<string, ArcaBlockNodeSnapshot>();
  readonly texts = new Map<string, ArcaTextNodeSnapshot>();
  readonly listOrdinals = new Map<string, ArcaListOrdinalEntry>();
  tocEntries: readonly ArcaTocEntry[] = EMPTY_TOC;
  footnoteIndex: ArcaFootnoteIndex = EMPTY_FOOTNOTES;
  readonly tableProjections = new Map<string, ArcaBlockTableProjection>();
  readonly chartProjections = new Map<string, ArcaBlockChartProjection>();
  readonly commentsByText = new Map<string, readonly CommentView[]>();
  headingTextIds = new Set<string>();

  private readonly rootListeners = new Set<() => void>();
  private readonly blockListeners = new Map<string, Set<() => void>>();
  private readonly textListeners = new Map<string, Set<() => void>>();
  private readonly ordinalListeners = new Map<string, Set<() => void>>();
  private readonly tocListeners = new Set<() => void>();
  private readonly footnoteListeners = new Set<() => void>();
  private readonly tableProjectionListeners = new Map<string, Set<() => void>>();
  private readonly chartProjectionListeners = new Map<string, Set<() => void>>();
  private readonly commentListeners = new Map<string, Set<() => void>>();

  private subscribeKeyed(
    map: Map<string, Set<() => void>>,
    rawKey: string,
    listener: () => void,
  ): ArcaUnsubscribe {
    const key = normalizeArcaHexId(rawKey);
    let set = map.get(key);
    if (!set) {
      set = new Set();
      map.set(key, set);
    }
    set.add(listener);
    return () => {
      const current = map.get(key);
      if (current) {
        current.delete(listener);
        if (current.size === 0) {
          map.delete(key);
        }
      }
    };
  }

  private collect(set: Set<() => void> | undefined, target: Set<() => void>): void {
    if (!set) {
      return;
    }
    for (const listener of set) {
      target.add(listener);
    }
  }

  subscribeRootChildren(listener: () => void): ArcaUnsubscribe {
    this.rootListeners.add(listener);
    return () => {
      this.rootListeners.delete(listener);
    };
  }

  subscribeBlock(blockId: string, listener: () => void): ArcaUnsubscribe {
    return this.subscribeKeyed(this.blockListeners, blockId, listener);
  }

  subscribeText(textId: string, listener: () => void): ArcaUnsubscribe {
    return this.subscribeKeyed(this.textListeners, textId, listener);
  }

  subscribeListOrdinal(blockId: string, listener: () => void): ArcaUnsubscribe {
    return this.subscribeKeyed(this.ordinalListeners, blockId, listener);
  }

  subscribeToc(listener: () => void): ArcaUnsubscribe {
    this.tocListeners.add(listener);
    return () => {
      this.tocListeners.delete(listener);
    };
  }

  subscribeFootnotes(listener: () => void): ArcaUnsubscribe {
    this.footnoteListeners.add(listener);
    return () => {
      this.footnoteListeners.delete(listener);
    };
  }

  subscribeTableProjection(viewId: string, listener: () => void): ArcaUnsubscribe {
    return this.subscribeKeyed(this.tableProjectionListeners, viewId, listener);
  }

  subscribeChartProjection(viewId: string, listener: () => void): ArcaUnsubscribe {
    return this.subscribeKeyed(this.chartProjectionListeners, viewId, listener);
  }

  subscribeComments(textId: string, listener: () => void): ArcaUnsubscribe {
    return this.subscribeKeyed(this.commentListeners, textId, listener);
  }

  getBlock(blockId: string): ArcaBlockNodeSnapshot | null {
    return this.blocks.get(normalizeArcaHexId(blockId)) ?? null;
  }

  getSlotChildren(parentId: string, slot: string): readonly string[] {
    return this.blocks.get(normalizeArcaHexId(parentId))?.slots.get(slot) ?? EMPTY_STRING_ARRAY;
  }

  getText(textId: string): ArcaTextNodeSnapshot | null {
    return this.texts.get(normalizeArcaHexId(textId)) ?? null;
  }

  getListOrdinal(blockId: string): ArcaListOrdinalEntry | null {
    return this.listOrdinals.get(normalizeArcaHexId(blockId)) ?? null;
  }

  getTableProjection(viewId: string): ArcaBlockTableProjection | null {
    return this.tableProjections.get(normalizeArcaHexId(viewId)) ?? null;
  }

  getChartProjection(viewId: string): ArcaBlockChartProjection | null {
    return this.chartProjections.get(normalizeArcaHexId(viewId)) ?? null;
  }

  getComments(textId: string): readonly CommentView[] {
    return this.commentsByText.get(normalizeArcaHexId(textId)) ?? EMPTY_COMMENTS;
  }

  setRootChildren(nextRaw: readonly string[], notify: Set<() => void>): boolean {
    const next = Object.freeze(nextRaw.map(normalizeArcaHexId));
    if (stringArrayEqual(this.rootChildren, next)) {
      return false;
    }
    this.rootChildren = next;
    this.collect(this.rootListeners, notify);
    return true;
  }

  upsertBlock(next: ArcaBlockNodeSnapshot, notify: Set<() => void>): boolean {
    const prev = this.blocks.get(next.id);
    if (prev && blockSnapshotEqual(prev, next)) {
      return false;
    }
    this.blocks.set(next.id, next);
    this.collect(this.blockListeners.get(next.id), notify);
    return true;
  }

  removeBlock(rawId: string, notify: Set<() => void>): boolean {
    const id = normalizeArcaHexId(rawId);
    if (!this.blocks.has(id)) {
      return false;
    }
    this.blocks.delete(id);
    this.collect(this.blockListeners.get(id), notify);
    return true;
  }

  upsertText(next: ArcaTextNodeSnapshot, notify: Set<() => void>): boolean {
    const prev = this.texts.get(next.id);
    if (prev && textSnapshotEqual(prev, next)) {
      return false;
    }
    this.texts.set(next.id, next);
    this.collect(this.textListeners.get(next.id), notify);
    return true;
  }

  removeText(rawId: string, notify: Set<() => void>): boolean {
    const id = normalizeArcaHexId(rawId);
    if (!this.texts.has(id)) {
      return false;
    }
    this.texts.delete(id);
    this.collect(this.textListeners.get(id), notify);
    return true;
  }

  replaceAllComments(
    nextByText: ReadonlyMap<string, readonly CommentView[]>,
    notify: Set<() => void>,
  ): void {
    const allTextIds = new Set<string>([
      ...this.commentsByText.keys(),
      ...nextByText.keys(),
    ]);
    for (const tid of allTextIds) {
      const prev = this.commentsByText.get(tid) ?? EMPTY_COMMENTS;
      const next = nextByText.get(tid) ?? EMPTY_COMMENTS;
      if (!commentsEqual(prev, next)) {
        if (next.length === 0) {
          this.commentsByText.delete(tid);
        } else {
          this.commentsByText.set(tid, next);
        }
        this.collect(this.commentListeners.get(tid), notify);
      }
    }
  }

  setCommentsForText(
    rawTextId: string,
    comments: readonly CommentView[],
    notify: Set<() => void>,
  ): void {
    const tid = normalizeArcaHexId(rawTextId);
    const sorted = Object.freeze(
      [...comments].sort((a, b) =>
        a.commentIdHex < b.commentIdHex
          ? -1
          : a.commentIdHex > b.commentIdHex
            ? 1
            : 0,
      ),
    );
    const prev = this.commentsByText.get(tid) ?? EMPTY_COMMENTS;
    if (!commentsEqual(prev, sorted)) {
      if (sorted.length === 0) {
        this.commentsByText.delete(tid);
      } else {
        this.commentsByText.set(tid, sorted);
      }
      this.collect(this.commentListeners.get(tid), notify);
    }
  }

  recomputeDocumentDerivations(notify: Set<() => void>): void {
    const blockLookup = (id: string) => this.blocks.get(id) ?? null;
    const slotLookup = (id: string, slot: string) =>
      this.blocks.get(id)?.slots.get(slot) ?? EMPTY_STRING_ARRAY;
    const textLookup = (id: string) => this.texts.get(id) ?? null;

    const nextOrdinals = computeFlatListOrdinals(
      this.rootChildren,
      blockLookup,
      slotLookup,
    );
    const allOrdinalIds = new Set<string>([
      ...this.listOrdinals.keys(),
      ...nextOrdinals.keys(),
    ]);
    for (const id of allOrdinalIds) {
      const prev = this.listOrdinals.get(id);
      const next = nextOrdinals.get(id);
      if (!listOrdinalEqual(prev, next)) {
        if (next) {
          this.listOrdinals.set(id, next);
        } else {
          this.listOrdinals.delete(id);
        }
        this.collect(this.ordinalListeners.get(id), notify);
      }
    }

    const nextToc = computeTableOfContents(
      this.rootChildren,
      blockLookup,
      slotLookup,
      textLookup,
    );
    const nextHeadingTexts = new Set<string>();
    for (const entry of nextToc) {
      const headingBlock = this.blocks.get(entry.componentId);
      const tid = headingBlock ? readBlockOwnedTextId(headingBlock, "text") : null;
      if (tid !== null) {
        nextHeadingTexts.add(tid);
      }
    }
    this.headingTextIds = nextHeadingTexts;
    if (!tocEqual(this.tocEntries, nextToc)) {
      this.tocEntries = nextToc;
      this.collect(this.tocListeners, notify);
    }

    const nextFootnotes = computeFootnoteIndex(
      this.rootChildren,
      blockLookup,
      slotLookup,
    );
    if (!footnoteIndexEqual(this.footnoteIndex, nextFootnotes)) {
      this.footnoteIndex = nextFootnotes;
      this.collect(this.footnoteListeners, notify);
    }
  }

  recomputeDatasetProjections(notify: Set<() => void>): void {
    const blockLookup = (id: string) => this.blocks.get(id) ?? null;
    const nextTables = new Map<string, ArcaBlockTableProjection>();
    const nextCharts = new Map<string, ArcaBlockChartProjection>();

    for (const block of this.blocks.values()) {
      if (block.typeId === "core.table-view") {
        const proj = deriveDatasetTableProjection(block.id, blockLookup);
        if (proj) {
          nextTables.set(block.id, proj);
        }
      } else if (block.typeId === "core.chart-view") {
        const proj = deriveDatasetChartProjection(block.id, blockLookup);
        if (proj) {
          nextCharts.set(block.id, proj);
        }
      }
    }

    const allTableIds = new Set<string>([
      ...this.tableProjections.keys(),
      ...nextTables.keys(),
    ]);
    for (const id of allTableIds) {
      const prev = this.tableProjections.get(id);
      const next = nextTables.get(id);
      if (!tableProjectionEqual(prev, next)) {
        if (next) {
          this.tableProjections.set(id, next);
        } else {
          this.tableProjections.delete(id);
        }
        this.collect(this.tableProjectionListeners.get(id), notify);
      }
    }

    const allChartIds = new Set<string>([
      ...this.chartProjections.keys(),
      ...nextCharts.keys(),
    ]);
    for (const id of allChartIds) {
      const prev = this.chartProjections.get(id);
      const next = nextCharts.get(id);
      if (!chartProjectionEqual(prev, next)) {
        if (next) {
          this.chartProjections.set(id, next);
        } else {
          this.chartProjections.delete(id);
        }
        this.collect(this.chartProjectionListeners.get(id), notify);
      }
    }
  }

  flush(notify: Set<() => void>): void {
    for (const listener of notify) {
      listener();
    }
  }

  clearListeners(): void {
    this.rootListeners.clear();
    this.blockListeners.clear();
    this.textListeners.clear();
    this.ordinalListeners.clear();
    this.tocListeners.clear();
    this.footnoteListeners.clear();
    this.tableProjectionListeners.clear();
    this.chartProjectionListeners.clear();
    this.commentListeners.clear();
  }
}

// MARK: - Embedded Block Data Source (Adapts ArcaReactStore without WASM imports)

export interface ArcaEmbeddedBlockDataSourceOptions {
  readonly canEditInline?: boolean;
  /** Attach store subscriptions immediately in constructor (default: `true`). Set `false` for React `useEffect`-managed lifecycle. */
  readonly autoAttach?: boolean;
}

export class ArcaEmbeddedBlockDataSource implements ArcaBlockDataSource {
  public readonly canEditInline: boolean;
  private readonly store: ArcaEmbeddedStoreLike;
  private readonly cache = new GranularBlockCache();
  private readonly enqueueOp: ArcaSerialQueue = createArcaSerialQueue();
  private readonly ops: ReturnType<typeof createHostBackedBlockOps>;
  private unsubPatches: (() => void) | null = null;
  private unsubState: (() => void) | null = null;
  private lastHandledPatchRevision: number | null = null;
  private attached = false;
  private disposed = false;

  constructor(
    store: ArcaEmbeddedStoreLike,
    options?: ArcaEmbeddedBlockDataSourceOptions,
  ) {
    this.store = store;
    this.canEditInline = options?.canEditInline ?? true;
    this.ops = createHostBackedBlockOps({
      getRootChildren: () => this.cache.rootChildren,
      getBlock: (id) => this.cache.getBlock(id),
      getSlotChildren: (parentId, slot) => this.cache.getSlotChildren(parentId, slot),
      getText: (tid) => this.cache.getText(tid),
      getRegistryKeys: async () => this.store.registryKeys?.() ?? [],
      runAtomic: async (fn) => this.runAtomicTransaction(fn),
      enqueueOp: this.enqueueOp,
    });
    this.fullSync(false);
    if (options?.autoAttach ?? true) {
      this.attach();
    }
  }

  private async runAtomicTransaction<T>(
    fn: (tx: ArcaAtomicTxSession) => Promise<T>,
  ): Promise<T> {
    if (
      typeof this.store.beginTransaction === "function" &&
      typeof this.store.executeHostCommand === "function" &&
      typeof this.store.commitTransaction === "function"
    ) {
      const txHandle = this.store.beginTransaction(true);
      let stepCount = 0;
      try {
        const result = await fn({
          step: async (cmd) => {
            const res = this.store.executeHostCommand!(
              txHandle,
              encodeHostStep(cmd),
            );
            stepCount += 1;
            return res?.created ?? [];
          },
          steps: async (cmds) => {
            const allCreated: CreatedIdentity[] = [];
            for (const cmd of cmds) {
              const res = this.store.executeHostCommand!(
                txHandle,
                encodeHostStep(cmd),
              );
              stepCount += 1;
              if (res?.created) {
                allCreated.push(...res.created);
              }
            }
            return allCreated;
          },
        });
        if (stepCount === 0) {
          this.store.abortTransaction?.(txHandle);
        } else {
          this.store.commitTransaction(txHandle);
        }
        return result;
      } catch (error) {
        try {
          this.store.abortTransaction?.(txHandle);
        } catch {
          // Ignore secondary abort failure
        }
        throw error;
      }
    }

    // Fallback when store does not expose executeHostCommand:
    // Creating steps run with undoable:false to obtain runtime-derived IDs without
    // pushing extra undo entries; all mutating steps buffer into ONE atomic undoable
    // encodeHostTransaction batch so 1 undo() reverts the entire operation cleanly.
    const buffered: HostStepCommand[] = [];
    const createdOnly: CreatedIdentity[] = [];
    const result = await fn({
      step: async (cmd) => {
        if (cmd.kind === "createComponent" || cmd.kind === "createRootText") {
          const res = this.store.transactHostCommand(
            false,
            encodeHostStep(cmd),
          ) as { readonly created?: readonly CreatedIdentity[] } | undefined;
          const list = res?.created ?? [];
          createdOnly.push(...list);
          return list;
        }
        buffered.push(cmd);
        return [];
      },
      steps: async (cmds) => {
        const list: CreatedIdentity[] = [];
        for (const cmd of cmds) {
          if (cmd.kind === "createComponent" || cmd.kind === "createRootText") {
            const res = this.store.transactHostCommand(
              false,
              encodeHostStep(cmd),
            ) as { readonly created?: readonly CreatedIdentity[] } | undefined;
            if (res?.created) {
              list.push(...res.created);
              createdOnly.push(...res.created);
            }
          } else {
            buffered.push(cmd);
          }
        }
        return list;
      },
    });
    if (buffered.length === 1) {
      this.store.transactHostCommand(true, encodeHostStep(buffered[0]!));
    } else if (buffered.length > 1) {
      this.store.transactHostCommand(true, encodeHostTransaction(buffered));
    }
    void createdOnly;
    return result;
  }

  /**
   * Idempotently attaches store listeners and reconciles cached snapshots with the
   * store's current state. Safe across React `<StrictMode>` detach/re-attach cycles.
   */
  attach(): void {
    if (this.disposed || this.attached) {
      return;
    }
    this.attached = true;
    this.unsubPatches = this.store.subscribePatches((event) => {
      if (this.disposed || !this.attached) {
        return;
      }
      this.lastHandledPatchRevision = event.revision;
      this.handlePatchEvent(event);
    });

    this.unsubState = this.store.subscribe(() => {
      if (this.disposed || !this.attached) {
        return;
      }
      const currentRev = this.store.getSnapshot?.().revision;
      if (
        currentRev !== undefined &&
        currentRev === this.lastHandledPatchRevision
      ) {
        return;
      }
      this.fullSync(true);
    });

    // Reconcile any mutations that occurred while detached (no-op if unchanged).
    this.fullSync(true);
  }

  /**
   * Idempotently detaches store listeners without wiping `useSyncExternalStore`
   * subscribers on the granular cache.
   */
  detach(): void {
    if (!this.attached) {
      return;
    }
    this.attached = false;
    const unsubPatches = this.unsubPatches;
    const unsubState = this.unsubState;
    this.unsubPatches = null;
    this.unsubState = null;
    unsubPatches?.();
    unsubState?.();
  }

  canUndo(): boolean {
    return this.store.canUndo();
  }

  canRedo(): boolean {
    return this.store.canRedo();
  }

  getRootChildren(): readonly string[] {
    return this.cache.rootChildren;
  }

  subscribeRootChildren = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeRootChildren(listener);

  getBlock(blockId: string): ArcaBlockNodeSnapshot | null {
    return this.cache.getBlock(blockId);
  }

  subscribeBlock = (blockId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeBlock(blockId, listener);

  getSlotChildren(parentId: string, slot: string): readonly string[] {
    return this.cache.getSlotChildren(parentId, slot);
  }

  getText(textId: string): ArcaTextNodeSnapshot | null {
    return this.cache.getText(textId);
  }

  subscribeText = (textId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeText(textId, listener);

  getListOrdinal(blockId: string): ArcaListOrdinalEntry | null {
    return this.cache.getListOrdinal(blockId);
  }

  subscribeListOrdinal = (blockId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeListOrdinal(blockId, listener);

  getTocEntries(): readonly ArcaTocEntry[] {
    return this.cache.tocEntries;
  }

  subscribeToc = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeToc(listener);

  getFootnoteIndex(): ArcaFootnoteIndex {
    return this.cache.footnoteIndex;
  }

  subscribeFootnotes = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeFootnotes(listener);

  getTableProjection(viewId: string): ArcaBlockTableProjection | null {
    return this.cache.getTableProjection(viewId);
  }

  subscribeTableProjection = (
    viewId: string,
    listener: () => void,
  ): ArcaUnsubscribe => this.cache.subscribeTableProjection(viewId, listener);

  getChartProjection(viewId: string): ArcaBlockChartProjection | null {
    return this.cache.getChartProjection(viewId);
  }

  subscribeChartProjection = (
    viewId: string,
    listener: () => void,
  ): ArcaUnsubscribe => this.cache.subscribeChartProjection(viewId, listener);

  getComments(textId: string): readonly CommentView[] {
    return this.cache.getComments(textId);
  }

  subscribeComments = (textId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeComments(textId, listener);

  setBlockField(
    componentId: string,
    field: string,
    key: string | null,
    value: CborValue | null,
  ): Promise<void> {
    return this.enqueueOp(() => {
      const stepBytes = encodeHostStep({
        kind: "setField",
        componentIdHex: normalizeArcaHexId(componentId),
        field,
        key,
        value: value !== null ? { kind: "set", value } : { kind: "clear" },
      });
      this.store.transactHostCommand(true, stepBytes);
    });
  }

  replaceTextUtf16Range(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
  ): Promise<void> {
    return this.enqueueOp(() => {
      this.store.replaceUtf16Range(
        normalizeArcaHexId(textId),
        startUtf16,
        deleteLenUtf16,
        insertedText,
      );
    });
  }

  async replaceTextUtf16RangeWithMarks(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
    markOps: readonly ArcaPendingMarkOp[],
  ): Promise<void> {
    if (markOps.length === 0) {
      await this.replaceTextUtf16Range(
        textId,
        startUtf16,
        deleteLenUtf16,
        insertedText,
      );
      return;
    }
    await this.ops.replaceTextUtf16RangeWithMarks(
      textId,
      startUtf16,
      deleteLenUtf16,
      insertedText,
      markOps,
    );
  }

  setTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    return this.ops.setTextMark(
      textId,
      startScalar,
      endScalar,
      key,
      value,
      boundaryMode,
    );
  }

  clearTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    return this.ops.clearTextMark(
      textId,
      startScalar,
      endScalar,
      key,
      boundaryMode,
    );
  }

  toggleTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value?: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean> {
    return this.ops.toggleTextMark(
      textId,
      startScalar,
      endScalar,
      key,
      value,
      boundaryMode,
    );
  }

  insertTextInline(
    textId: string,
    scalarIndex: number,
    inlineKind: InlineKind,
    value: CborValue,
    replaceEndScalar?: number,
  ): Promise<void> {
    return this.ops.insertTextInline(
      textId,
      scalarIndex,
      inlineKind,
      value,
      replaceEndScalar,
    );
  }

  createBlock(
    spec: ArcaBlockCreateSpec,
    placement?: ArcaBlockPlacement,
  ): Promise<ArcaCreatedBlockResult> {
    return this.ops.createBlock(spec, placement);
  }

  splitBlock(
    blockId: string,
    splitUtf16Offset: number,
    options?: ArcaSplitBlockOptions,
  ): Promise<ArcaSplitBlockResult> {
    return this.ops.splitBlock(blockId, splitUtf16Offset, options);
  }

  mergeWithPreviousBlock(blockId: string): Promise<ArcaMergeBlockResult> {
    return this.ops.mergeWithPreviousBlock(blockId);
  }

  convertBlock(
    blockId: string,
    targetSpec: ArcaBlockCreateSpec,
  ): Promise<ArcaConvertBlockResult> {
    return this.ops.convertBlock(blockId, targetSpec);
  }

  moveBlock(
    blockId: string,
    target: PlacementTarget,
    before: BlockRef,
    after: BlockRef,
  ): Promise<void> {
    return this.ops.moveBlock(blockId, target, before, after);
  }

  moveBlockByDelta(blockId: string, delta: -1 | 1): Promise<boolean> {
    return this.ops.moveBlockByDelta(blockId, delta);
  }

  deleteBlock(blockId: string): Promise<ArcaDeleteBlockResult> {
    return this.ops.deleteBlock(blockId);
  }

  indentBlock(blockId: string, delta: -1 | 1): Promise<number> {
    return this.ops.indentBlock(blockId, delta);
  }

  addTableRow(tableId: string, afterRowId?: string): Promise<ArcaTableRowResult> {
    return this.ops.addTableRow(tableId, afterRowId);
  }

  deleteTableRow(tableId: string, rowId: string): Promise<void> {
    return this.ops.deleteTableRow(tableId, rowId);
  }

  addTableColumn(
    tableId: string,
    afterColumnId?: string,
  ): Promise<ArcaTableColumnResult> {
    return this.ops.addTableColumn(tableId, afterColumnId);
  }

  deleteTableColumn(tableId: string, columnId: string): Promise<void> {
    return this.ops.deleteTableColumn(tableId, columnId);
  }

  toggleTableHeaderRow(tableId: string, rowId: string): Promise<boolean> {
    return this.ops.toggleTableHeaderRow(tableId, rowId);
  }

  addColumn(groupId: string, afterColumnId?: string): Promise<ArcaColumnResult> {
    return this.ops.addColumn(groupId, afterColumnId);
  }

  deleteColumn(groupId: string, columnId: string): Promise<void> {
    return this.ops.deleteColumn(groupId, columnId);
  }

  undo(): Promise<void> {
    return this.enqueueOp(() => {
      this.store.undoSession();
    });
  }

  redo(): Promise<void> {
    return this.enqueueOp(() => {
      this.store.redoSession();
    });
  }

  closeUndoGroup(): Promise<void> {
    return this.enqueueOp(() => {
      this.store.closeUndoGroup();
    });
  }

  dispose(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.detach();
    this.cache.clearListeners();
  }

  private readSubtreeRecursive(
    componentIds: readonly string[],
    visited: Set<string>,
    seenBlocks: Set<string>,
    seenTexts: Set<string>,
    notify: Set<() => void>,
  ): void {
    const queue: string[] = componentIds.map(normalizeArcaHexId);
    while (queue.length > 0) {
      const cid = queue.shift()!;
      if (visited.has(cid)) {
        continue;
      }
      visited.add(cid);
      let view: ComponentView;
      try {
        view = this.store.readComponent(cid);
      } catch {
        continue;
      }
      const snap = blockSnapshotFromComponentView(view);
      seenBlocks.add(snap.id);
      this.cache.upsertBlock(snap, notify);

      for (const field of snap.fields.values()) {
        if (field.kind === "ownedText") {
          const tid = normalizeArcaHexId(field.textIdHex);
          if (!seenTexts.has(tid)) {
            seenTexts.add(tid);
            try {
              const tv = this.store.readText(tid);
              this.cache.upsertText(textSnapshotFromTextView(tv), notify);
            } catch {
              // Ignore missing/tombstoned text reads
            }
          }
        }
      }

      const sourceRef = readBlockReferenceField(snap, "source");
      if (sourceRef && !visited.has(sourceRef.targetComponentIdHex)) {
        queue.push(sourceRef.targetComponentIdHex);
      }

      for (const slotName of orderedTraversalSlotNames(snap)) {
        const children = snap.slots.get(slotName);
        if (children) {
          for (const childId of children) {
            if (!visited.has(childId)) {
              queue.push(childId);
            }
          }
        }
      }
    }
  }

  private readAllComments(notify: Set<() => void>): void {
    const grouped = new Map<string, CommentView[]>();
    let ids: readonly string[];
    try {
      ids = this.store.readCommentIds();
    } catch {
      return;
    }
    for (const commentId of ids) {
      try {
        const view = this.store.readComment(commentId);
        const tid = normalizeArcaHexId(view.textIdHex);
        let list = grouped.get(tid);
        if (!list) {
          list = [];
          grouped.set(tid, list);
        }
        list.push(view);
      } catch {
        // Ignore stale comment read
      }
    }
    const frozenMap = new Map<string, readonly CommentView[]>();
    for (const [tid, list] of grouped) {
      list.sort((a, b) =>
        a.commentIdHex < b.commentIdHex
          ? -1
          : a.commentIdHex > b.commentIdHex
            ? 1
            : 0,
      );
      frozenMap.set(tid, Object.freeze(list));
    }
    this.cache.replaceAllComments(frozenMap, notify);
  }

  private fullSync(emitNotifications: boolean): void {
    const notify = new Set<() => void>();
    const roots = this.store.rootChildren();
    this.cache.setRootChildren(roots, notify);

    const visited = new Set<string>();
    const seenBlocks = new Set<string>();
    const seenTexts = new Set<string>();
    this.readSubtreeRecursive(roots, visited, seenBlocks, seenTexts, notify);

    for (const existingBlockId of Array.from(this.cache.blocks.keys())) {
      if (!seenBlocks.has(existingBlockId)) {
        this.cache.removeBlock(existingBlockId, notify);
      }
    }
    for (const existingTextId of Array.from(this.cache.texts.keys())) {
      if (!seenTexts.has(existingTextId)) {
        this.cache.removeText(existingTextId, notify);
      }
    }

    this.readAllComments(notify);
    this.cache.recomputeDocumentDerivations(notify);
    this.cache.recomputeDatasetProjections(notify);

    if (emitNotifications) {
      this.cache.flush(notify);
    }
  }

  private handlePatchEvent(event: ArcaEmbeddedPatchEventLike): void {
    if (event.source === "resync" || event.patches.length === 0) {
      this.fullSync(true);
      return;
    }

    let needsFullSync = false;
    let dirtyRoot = false;
    let dirtyComments = false;
    let needsDerivations = false;
    let needsProjections = false;
    const dirtyComponents = new Set<string>();
    const dirtyTexts = new Set<string>();

    for (const patch of event.patches) {
      switch (patch.kind) {
        case "ComponentInserted":
        case "ComponentRemoved":
        case "ComponentMoved":
          needsDerivations = true;
          needsProjections = true;
          if (patch.componentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.componentIdHex));
          }
          if (patch.placement?.targetKind === "ScopeRoot") {
            dirtyRoot = true;
          } else if (patch.placement?.parentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.placement.parentIdHex));
          }
          if (patch.oldPlacement?.targetKind === "ScopeRoot") {
            dirtyRoot = true;
          } else if (patch.oldPlacement?.parentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.oldPlacement.parentIdHex));
          }
          break;
        case "ComponentChanged":
          if (patch.componentIdHex) {
            const cid = normalizeArcaHexId(patch.componentIdHex);
            dirtyComponents.add(cid);
            const existing = this.cache.blocks.get(cid);
            if (
              existing &&
              (existing.typeId === "core.dataset" ||
                existing.typeId === "core.table-view" ||
                existing.typeId === "core.chart-view")
            ) {
              needsProjections = true;
            }
          }
          if (!patch.fieldPaths || patch.fieldPaths.length === 0) {
            needsDerivations = true;
            needsProjections = true;
          } else {
            for (const path of patch.fieldPaths) {
              if (DERIVATION_RELEVANT_FIELDS.has(path.field)) {
                needsDerivations = true;
              }
              if (
                path.field === "cells" ||
                path.field === "columns" ||
                path.field === "label_field" ||
                path.field === "value_field"
              ) {
                needsProjections = true;
              }
            }
          }
          break;
        case "DerivedChanged":
          needsProjections = true;
          if (patch.componentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.componentIdHex));
          }
          break;
        case "TextInserted":
        case "TextDeleted":
          if (patch.textIdHex) {
            const tid = normalizeArcaHexId(patch.textIdHex);
            dirtyTexts.add(tid);
            if (this.cache.headingTextIds.has(tid)) {
              needsDerivations = true;
            }
          }
          break;
        case "MarksChanged":
        case "InlineChanged":
          if (patch.textIdHex) {
            dirtyTexts.add(normalizeArcaHexId(patch.textIdHex));
          }
          break;
        case "CommentChanged":
          dirtyComments = true;
          break;
        case "RegistryChanged":
          break;
        case "Unrecognized":
          if (patch.targetIdHex) {
            const tid = normalizeArcaHexId(patch.targetIdHex);
            dirtyComponents.add(tid);
            dirtyTexts.add(tid);
            needsDerivations = true;
            needsProjections = true;
          } else {
            needsFullSync = true;
          }
          break;
      }
    }

    if (needsFullSync) {
      this.fullSync(true);
      return;
    }

    const notify = new Set<() => void>();
    const newlyDiscovered = new Set<string>();

    if (dirtyRoot) {
      const roots = this.store.rootChildren();
      this.cache.setRootChildren(roots, notify);
      for (const rawId of roots) {
        const cid = normalizeArcaHexId(rawId);
        if (!this.cache.blocks.has(cid)) {
          newlyDiscovered.add(cid);
        }
      }
    }

    for (const cid of dirtyComponents) {
      try {
        const view = this.store.readComponent(cid);
        const snap = blockSnapshotFromComponentView(view);
        if (
          snap.typeId === "core.dataset" ||
          snap.typeId === "core.table-view" ||
          snap.typeId === "core.chart-view"
        ) {
          needsProjections = true;
        }
        this.cache.upsertBlock(snap, notify);
        for (const field of snap.fields.values()) {
          if (field.kind === "ownedText") {
            const tid = normalizeArcaHexId(field.textIdHex);
            if (!this.cache.texts.has(tid)) {
              dirtyTexts.add(tid);
            }
          }
        }
        const sourceRef = readBlockReferenceField(snap, "source");
        if (sourceRef && !this.cache.blocks.has(sourceRef.targetComponentIdHex)) {
          newlyDiscovered.add(sourceRef.targetComponentIdHex);
        }
        for (const children of snap.slots.values()) {
          for (const childId of children) {
            if (!this.cache.blocks.has(childId)) {
              newlyDiscovered.add(childId);
            }
          }
        }
      } catch {
        this.cache.removeBlock(cid, notify);
      }
    }

    if (newlyDiscovered.size > 0) {
      const visited = new Set<string>();
      const seenBlocks = new Set<string>();
      const seenTexts = new Set<string>();
      this.readSubtreeRecursive(
        Array.from(newlyDiscovered),
        visited,
        seenBlocks,
        seenTexts,
        notify,
      );
    }

    for (const tid of dirtyTexts) {
      try {
        const tv = this.store.readText(tid);
        this.cache.upsertText(textSnapshotFromTextView(tv), notify);
      } catch {
        // Ignore if target wasn't a text resource
      }
    }

    if (dirtyComments) {
      this.readAllComments(notify);
    }
    if (needsDerivations) {
      this.cache.recomputeDocumentDerivations(notify);
    }
    if (needsProjections) {
      this.cache.recomputeDatasetProjections(notify);
    }

    this.cache.flush(notify);
  }
}

/** Creates a granular `ArcaBlockDataSource` adapting any `ArcaReactStore`-compatible store. */
export function createArcaEmbeddedBlockDataSource(
  store: ArcaEmbeddedStoreLike,
  options?: ArcaEmbeddedBlockDataSourceOptions,
): ArcaEmbeddedBlockDataSource {
  return new ArcaEmbeddedBlockDataSource(store, options);
}

// MARK: - Thin-Client Block Data Source (100% WASM-free)

const TRANSIENT_DISCONNECT_ERROR_PATTERN =
  /\b(?:disconnect|disconnected|connection[_\s-]?lost|not[_\s-]?connected|timeout|timed[_\s-]?out|transport|network|offline|closed|abort|aborted|unavailable|reset)\b/i;

const EXPLICIT_NOT_FOUND_OR_TOMBSTONED_PATTERN =
  /\b(?:not[_\s-]?found|component[_\s-]?not[_\s-]?found|unknown[_\s-]?component|tombstoned|tombstone|deleted|missing[_\s-]?component|no[_\s-]?such[_\s-]?component)\b/i;

function extractErrorDiagnosticText(error: unknown): string {
  if (error === null || error === undefined) {
    return "";
  }
  if (typeof error === "string") {
    return error;
  }
  if (typeof error === "object") {
    const rec = error as { name?: unknown; code?: unknown; message?: unknown };
    const parts: string[] = [];
    if (typeof rec.name === "string") {
      parts.push(rec.name);
    }
    if (typeof rec.code === "string" || typeof rec.code === "number") {
      parts.push(String(rec.code));
    }
    if (typeof rec.message === "string") {
      parts.push(rec.message);
    }
    if (parts.length > 0) {
      return parts.join(" ");
    }
  }
  return String(error);
}

function isTransientDisconnectError(error: unknown): boolean {
  const text = extractErrorDiagnosticText(error);
  return TRANSIENT_DISCONNECT_ERROR_PATTERN.test(text);
}

function isExplicitNotFoundOrTombstonedError(error: unknown): boolean {
  const text = extractErrorDiagnosticText(error);
  if (TRANSIENT_DISCONNECT_ERROR_PATTERN.test(text)) {
    return false;
  }
  return EXPLICIT_NOT_FOUND_OR_TOMBSTONED_PATTERN.test(text);
}

export interface ArcaThinBlockDataSourceOptions {
  readonly canEditInline?: boolean;
  readonly autoHydrateOnConnect?: boolean;
  /** Attach store subscriptions immediately in constructor (default: `true`). Set `false` for React `useEffect`-managed lifecycle. */
  readonly autoAttach?: boolean;
}

export interface ArcaThinAttachOptions {
  readonly hydrateIfConnected?: boolean;
}

export class ArcaThinBlockDataSource implements ArcaBlockDataSource {
  public readonly canEditInline: boolean;
  private readonly store: ArcaThinStoreLike;
  private readonly autoHydrateOnConnect: boolean;
  private readonly cache = new GranularBlockCache();
  private readonly ops: ReturnType<typeof createHostBackedBlockOps>;
  private unsubPatches: (() => void) | null = null;
  private unsubState: (() => void) | null = null;
  private lastStatus: string;
  private lastReconnectCount: number;
  private undoGroupSeq = 0;
  private hydrateGeneration = 0;
  private workQueue: Promise<void> = Promise.resolve();
  private readonly enqueueOp: ArcaSerialQueue = createArcaSerialQueue();
  private attached = false;
  private disposed = false;

  constructor(
    store: ArcaThinStoreLike,
    options?: ArcaThinBlockDataSourceOptions,
  ) {
    this.store = store;
    this.canEditInline = options?.canEditInline ?? true;
    this.autoHydrateOnConnect = options?.autoHydrateOnConnect ?? true;
    const initSnap = store.getSnapshot();
    this.lastStatus = initSnap.status;
    this.lastReconnectCount = initSnap.reconnectCount ?? 0;
    this.ops = createHostBackedBlockOps({
      getRootChildren: () => this.cache.rootChildren,
      getBlock: (id) => this.cache.getBlock(id),
      getSlotChildren: (parentId, slot) => this.cache.getSlotChildren(parentId, slot),
      getText: (tid) => this.cache.getText(tid),
      getRegistryKeys: async () => {
        const cached = this.store.getSnapshot().registryKeys;
        if (cached && cached.length > 0) {
          return cached;
        }
        return (await this.store.readRegistryKeys?.()) ?? [];
      },
      runAtomic: async (fn) => this.runAtomicThinGroup(fn),
      enqueueOp: this.enqueueOp,
      afterMutate: async () => {
        await this.enqueueWork(async () => {});
      },
    });
    if (options?.autoAttach ?? true) {
      this.attach({ hydrateIfConnected: false });
    }
  }

  private async runAtomicThinGroup<T>(
    fn: (tx: ArcaAtomicTxSession) => Promise<T>,
  ): Promise<T> {
    const undoGroup = `arca-thin-op-${++this.undoGroupSeq}-${Date.now()}`;
    const opts: ArcaThinCommandOptionsLike = { undoable: true, undoGroup };
    await this.store.closeUndoGroup();
    const buffered: HostStepCommand[] = [];

    const flushBuffered = async (): Promise<readonly CreatedIdentity[]> => {
      if (buffered.length === 0) {
        return [];
      }
      const batch = buffered.splice(0, buffered.length);
      if (batch.length === 1) {
        const res = (await this.store.executeStep(batch[0]!, opts)) as
          | ArcaThinCommandOutcomeLike
          | undefined;
        return res?.created ?? [];
      }
      if (this.store.executeTransaction) {
        const res = (await this.store.executeTransaction(batch, opts)) as
          | ArcaThinCommandOutcomeLike
          | undefined;
        return res?.created ?? [];
      }
      const created: CreatedIdentity[] = [];
      for (const s of batch) {
        const res = (await this.store.executeStep(s, opts)) as
          | ArcaThinCommandOutcomeLike
          | undefined;
        if (res?.created) {
          created.push(...res.created);
        }
      }
      return created;
    };

    try {
      const result = await fn({
        step: async (cmd) => {
          if (cmd.kind === "createComponent" || cmd.kind === "createRootText") {
            await flushBuffered();
            const res = (await this.store.executeStep(cmd, opts)) as
              | ArcaThinCommandOutcomeLike
              | undefined;
            return res?.created ?? [];
          }
          buffered.push(cmd);
          return [];
        },
        steps: async (cmds) => {
          const created: CreatedIdentity[] = [];
          for (const cmd of cmds) {
            if (cmd.kind === "createComponent" || cmd.kind === "createRootText") {
              await flushBuffered();
              const res = (await this.store.executeStep(cmd, opts)) as
                | ArcaThinCommandOutcomeLike
                | undefined;
              if (res?.created) {
                created.push(...res.created);
              }
            } else {
              buffered.push(cmd);
            }
          }
          return created;
        },
      });
      await flushBuffered();
      return result;
    } finally {
      try {
        await this.store.closeUndoGroup();
      } catch {
        // Ignore closeUndoGroup errors if disconnected
      }
    }
  }

  /**
   * Idempotently attaches thin-store listeners and optionally triggers hydration
   * when already connected. Safe across React `<StrictMode>` detach/re-attach cycles.
   */
  attach(options?: ArcaThinAttachOptions): void {
    if (this.disposed || this.attached) {
      return;
    }
    this.attached = true;
    const curSnap = this.store.getSnapshot();
    this.lastStatus = curSnap.status;
    this.lastReconnectCount = curSnap.reconnectCount ?? 0;

    this.unsubPatches = this.store.subscribePatches((event) => {
      if (this.disposed || !this.attached) {
        return;
      }
      void this.enqueueWork(() => this.handlePatchEvent(event)).catch(() => {});
    });

    this.unsubState = this.store.subscribe(() => {
      if (this.disposed || !this.attached) {
        return;
      }
      const snap = this.store.getSnapshot();
      const nextStatus = snap.status;
      const nextReconnectCount = snap.reconnectCount ?? 0;
      const becameConnected =
        this.lastStatus !== "connected" && nextStatus === "connected";
      const reconnected =
        nextStatus === "connected" && nextReconnectCount > this.lastReconnectCount;
      this.lastStatus = nextStatus;
      this.lastReconnectCount = nextReconnectCount;
      if (this.autoHydrateOnConnect && (becameConnected || reconnected)) {
        void this.hydrate().catch(() => {});
      }
    });

    if (options?.hydrateIfConnected && this.lastStatus === "connected") {
      void this.hydrate().catch(() => {});
    }
  }

  /**
   * Idempotently detaches thin-store listeners and invalidates in-flight async
   * reads without wiping `useSyncExternalStore` subscribers on the granular cache.
   */
  detach(): void {
    if (!this.attached) {
      return;
    }
    this.attached = false;
    this.hydrateGeneration += 1;
    const unsubPatches = this.unsubPatches;
    const unsubState = this.unsubState;
    this.unsubPatches = null;
    this.unsubState = null;
    unsubPatches?.();
    unsubState?.();
  }

  private enqueueWork(task: () => Promise<void>): Promise<void> {
    const run = async (): Promise<void> => {
      if (this.disposed) {
        return;
      }
      await task();
    };
    const next = this.workQueue.then(run, run);
    this.workQueue = next.catch(() => {});
    return next;
  }

  canUndo(): boolean {
    return this.store.getSnapshot().canUndo;
  }

  canRedo(): boolean {
    return this.store.getSnapshot().canRedo;
  }

  getRootChildren(): readonly string[] {
    return this.cache.rootChildren;
  }

  subscribeRootChildren = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeRootChildren(listener);

  getBlock(blockId: string): ArcaBlockNodeSnapshot | null {
    return this.cache.getBlock(blockId);
  }

  subscribeBlock = (blockId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeBlock(blockId, listener);

  getSlotChildren(parentId: string, slot: string): readonly string[] {
    return this.cache.getSlotChildren(parentId, slot);
  }

  getText(textId: string): ArcaTextNodeSnapshot | null {
    return this.cache.getText(textId);
  }

  subscribeText = (textId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeText(textId, listener);

  getListOrdinal(blockId: string): ArcaListOrdinalEntry | null {
    return this.cache.getListOrdinal(blockId);
  }

  subscribeListOrdinal = (blockId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeListOrdinal(blockId, listener);

  getTocEntries(): readonly ArcaTocEntry[] {
    return this.cache.tocEntries;
  }

  subscribeToc = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeToc(listener);

  getFootnoteIndex(): ArcaFootnoteIndex {
    return this.cache.footnoteIndex;
  }

  subscribeFootnotes = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeFootnotes(listener);

  getTableProjection(viewId: string): ArcaBlockTableProjection | null {
    return this.cache.getTableProjection(viewId);
  }

  subscribeTableProjection = (
    viewId: string,
    listener: () => void,
  ): ArcaUnsubscribe => this.cache.subscribeTableProjection(viewId, listener);

  getChartProjection(viewId: string): ArcaBlockChartProjection | null {
    return this.cache.getChartProjection(viewId);
  }

  subscribeChartProjection = (
    viewId: string,
    listener: () => void,
  ): ArcaUnsubscribe => this.cache.subscribeChartProjection(viewId, listener);

  getComments(textId: string): readonly CommentView[] {
    return this.cache.getComments(textId);
  }

  subscribeComments = (textId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeComments(textId, listener);

  /**
   * Hydrates the full document tree (root children, nested slots, owned texts,
   * dataset references, and comment threads) into the granular cache.
   * Returns cleanly without calling `rootChildren()` when not connected.
   */
  async hydrate(): Promise<void> {
    if (this.disposed || this.store.getSnapshot().status !== "connected") {
      return;
    }
    const gen = ++this.hydrateGeneration;
    return this.enqueueWork(() => this.runHydrate(gen));
  }

  private async runHydrate(gen: number): Promise<void> {
    if (
      this.disposed ||
      gen !== this.hydrateGeneration ||
      this.store.getSnapshot().status !== "connected"
    ) {
      return;
    }
    let roots: readonly string[];
    try {
      roots = await this.store.rootChildren();
    } catch (error) {
      if (
        this.disposed ||
        gen !== this.hydrateGeneration ||
        this.store.getSnapshot().status !== "connected" ||
        isTransientDisconnectError(error)
      ) {
        return;
      }
      throw error;
    }
    if (this.disposed || gen !== this.hydrateGeneration) {
      return;
    }

    const visited = new Set<string>();
    const fetchedBlocks = new Map<string, ArcaBlockNodeSnapshot>();
    const fetchedTexts = new Map<string, ArcaTextNodeSnapshot>();
    const queue: string[] = roots.map(normalizeArcaHexId);

    while (queue.length > 0) {
      const cid = queue.shift()!;
      if (visited.has(cid)) {
        continue;
      }
      visited.add(cid);
      let view: ComponentView;
      try {
        view = await this.store.readComponent(cid);
      } catch {
        continue;
      }
      if (this.disposed || gen !== this.hydrateGeneration) {
        return;
      }
      const snap = blockSnapshotFromComponentView(view);
      fetchedBlocks.set(snap.id, snap);

      for (const field of snap.fields.values()) {
        if (field.kind === "ownedText") {
          const tid = normalizeArcaHexId(field.textIdHex);
          if (!fetchedTexts.has(tid)) {
            try {
              const tv = await this.store.readText(tid);
              if (this.disposed || gen !== this.hydrateGeneration) {
                return;
              }
              fetchedTexts.set(tid, textSnapshotFromTextView(tv));
            } catch {
              // Ignore missing text read
            }
          }
        }
      }

      const sourceRef = readBlockReferenceField(snap, "source");
      if (sourceRef && !visited.has(sourceRef.targetComponentIdHex)) {
        queue.push(sourceRef.targetComponentIdHex);
      }

      for (const slotName of orderedTraversalSlotNames(snap)) {
        const children = snap.slots.get(slotName);
        if (children) {
          for (const childId of children) {
            if (!visited.has(childId)) {
              queue.push(childId);
            }
          }
        }
      }
    }

    const groupedComments = new Map<string, CommentView[]>();
    try {
      const commentIds = await this.store.readCommentIds();
      if (this.disposed || gen !== this.hydrateGeneration) {
        return;
      }
      for (const commentId of commentIds) {
        try {
          const comment = await this.store.readComment(commentId);
          if (this.disposed || gen !== this.hydrateGeneration) {
            return;
          }
          const tid = normalizeArcaHexId(comment.textIdHex);
          let list = groupedComments.get(tid);
          if (!list) {
            list = [];
            groupedComments.set(tid, list);
          }
          list.push(comment);
        } catch {
          // Ignore stale comment read
        }
      }
    } catch {
      // Ignore comment read failures if unsupported
    }

    if (this.disposed || gen !== this.hydrateGeneration) {
      return;
    }

    const notify = new Set<() => void>();
    this.cache.setRootChildren(roots, notify);
    for (const snap of fetchedBlocks.values()) {
      this.cache.upsertBlock(snap, notify);
    }
    for (const existingId of Array.from(this.cache.blocks.keys())) {
      if (!fetchedBlocks.has(existingId)) {
        this.cache.removeBlock(existingId, notify);
      }
    }
    for (const textSnap of fetchedTexts.values()) {
      this.cache.upsertText(textSnap, notify);
    }
    for (const existingTextId of Array.from(this.cache.texts.keys())) {
      if (!fetchedTexts.has(existingTextId)) {
        this.cache.removeText(existingTextId, notify);
      }
    }

    const frozenComments = new Map<string, readonly CommentView[]>();
    for (const [tid, list] of groupedComments) {
      list.sort((a, b) =>
        a.commentIdHex < b.commentIdHex
          ? -1
          : a.commentIdHex > b.commentIdHex
            ? 1
            : 0,
      );
      frozenComments.set(tid, Object.freeze(list));
    }
    this.cache.replaceAllComments(frozenComments, notify);
    this.cache.recomputeDocumentDerivations(notify);
    this.cache.recomputeDatasetProjections(notify);
    this.cache.flush(notify);
  }

  setBlockField(
    componentId: string,
    field: string,
    key: string | null,
    value: CborValue | null,
  ): Promise<void> {
    return this.enqueueOp(async () => {
      const cid = normalizeArcaHexId(componentId);
      await this.store.executeStep({
        kind: "setField",
        componentIdHex: cid,
        field,
        key,
        value: value !== null ? { kind: "set", value } : { kind: "clear" },
      });
      if (this.disposed) {
        return;
      }
      await this.refreshComponent(cid);
    });
  }

  replaceTextUtf16Range(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
  ): Promise<void> {
    return this.enqueueOp(async () => {
      const tid = normalizeArcaHexId(textId);
      const current = this.cache.getText(tid)?.visibleText ?? "";
      const startScalar = utf16OffsetToScalarIndex(current, startUtf16);
      const endScalar = utf16OffsetToScalarIndex(current, startUtf16 + deleteLenUtf16);

      const steps: HostStepCommand[] = [];
      if (endScalar > startScalar) {
        steps.push({
          kind: "deleteText",
          textIdHex: tid,
          startScalar,
          endScalar,
        });
      }
      if (insertedText.length > 0) {
        steps.push({
          kind: "insertText",
          textIdHex: tid,
          scalarIndex: startScalar,
          text: insertedText,
        });
      }
      if (steps.length === 0) {
        return;
      }
      if (steps.length > 1 && this.store.executeTransaction) {
        await this.store.executeTransaction(steps);
      } else {
        for (const step of steps) {
          await this.store.executeStep(step);
        }
      }
      if (this.disposed) {
        return;
      }
      await this.refreshText(tid);
    });
  }

  async replaceTextUtf16RangeWithMarks(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
    markOps: readonly ArcaPendingMarkOp[],
  ): Promise<void> {
    if (markOps.length === 0) {
      await this.replaceTextUtf16Range(
        textId,
        startUtf16,
        deleteLenUtf16,
        insertedText,
      );
      return;
    }
    await this.ops.replaceTextUtf16RangeWithMarks(
      textId,
      startUtf16,
      deleteLenUtf16,
      insertedText,
      markOps,
    );
  }

  setTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    return this.ops.setTextMark(
      textId,
      startScalar,
      endScalar,
      key,
      value,
      boundaryMode,
    );
  }

  clearTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    return this.ops.clearTextMark(
      textId,
      startScalar,
      endScalar,
      key,
      boundaryMode,
    );
  }

  toggleTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value?: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean> {
    return this.ops.toggleTextMark(
      textId,
      startScalar,
      endScalar,
      key,
      value,
      boundaryMode,
    );
  }

  insertTextInline(
    textId: string,
    scalarIndex: number,
    inlineKind: InlineKind,
    value: CborValue,
    replaceEndScalar?: number,
  ): Promise<void> {
    return this.ops.insertTextInline(
      textId,
      scalarIndex,
      inlineKind,
      value,
      replaceEndScalar,
    );
  }

  createBlock(
    spec: ArcaBlockCreateSpec,
    placement?: ArcaBlockPlacement,
  ): Promise<ArcaCreatedBlockResult> {
    return this.ops.createBlock(spec, placement);
  }

  splitBlock(
    blockId: string,
    splitUtf16Offset: number,
    options?: ArcaSplitBlockOptions,
  ): Promise<ArcaSplitBlockResult> {
    return this.ops.splitBlock(blockId, splitUtf16Offset, options);
  }

  mergeWithPreviousBlock(blockId: string): Promise<ArcaMergeBlockResult> {
    return this.ops.mergeWithPreviousBlock(blockId);
  }

  convertBlock(
    blockId: string,
    targetSpec: ArcaBlockCreateSpec,
  ): Promise<ArcaConvertBlockResult> {
    return this.ops.convertBlock(blockId, targetSpec);
  }

  moveBlock(
    blockId: string,
    target: PlacementTarget,
    before: BlockRef,
    after: BlockRef,
  ): Promise<void> {
    return this.ops.moveBlock(blockId, target, before, after);
  }

  moveBlockByDelta(blockId: string, delta: -1 | 1): Promise<boolean> {
    return this.ops.moveBlockByDelta(blockId, delta);
  }

  deleteBlock(blockId: string): Promise<ArcaDeleteBlockResult> {
    return this.ops.deleteBlock(blockId);
  }

  indentBlock(blockId: string, delta: -1 | 1): Promise<number> {
    return this.ops.indentBlock(blockId, delta);
  }

  addTableRow(tableId: string, afterRowId?: string): Promise<ArcaTableRowResult> {
    return this.ops.addTableRow(tableId, afterRowId);
  }

  deleteTableRow(tableId: string, rowId: string): Promise<void> {
    return this.ops.deleteTableRow(tableId, rowId);
  }

  addTableColumn(
    tableId: string,
    afterColumnId?: string,
  ): Promise<ArcaTableColumnResult> {
    return this.ops.addTableColumn(tableId, afterColumnId);
  }

  deleteTableColumn(tableId: string, columnId: string): Promise<void> {
    return this.ops.deleteTableColumn(tableId, columnId);
  }

  toggleTableHeaderRow(tableId: string, rowId: string): Promise<boolean> {
    return this.ops.toggleTableHeaderRow(tableId, rowId);
  }

  addColumn(groupId: string, afterColumnId?: string): Promise<ArcaColumnResult> {
    return this.ops.addColumn(groupId, afterColumnId);
  }

  deleteColumn(groupId: string, columnId: string): Promise<void> {
    return this.ops.deleteColumn(groupId, columnId);
  }

  undo(): Promise<void> {
    return this.enqueueOp(async () => {
      await this.store.undo();
      await this.enqueueWork(async () => {});
    });
  }

  redo(): Promise<void> {
    return this.enqueueOp(async () => {
      await this.store.redo();
      await this.enqueueWork(async () => {});
    });
  }

  closeUndoGroup(): Promise<void> {
    return this.enqueueOp(async () => {
      await this.store.closeUndoGroup();
    });
  }

  dispose(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.hydrateGeneration += 1;
    this.detach();
    this.cache.clearListeners();
  }

  private async refreshComponent(cid: string): Promise<void> {
    return this.enqueueWork(async () => {
      const gen = this.hydrateGeneration;
      if (this.disposed || this.store.getSnapshot().status !== "connected") {
        return;
      }
      try {
        const view = await this.store.readComponent(cid);
        if (this.disposed || gen !== this.hydrateGeneration) {
          return;
        }
        const snap = blockSnapshotFromComponentView(view);
        const notify = new Set<() => void>();
        const changed = this.cache.upsertBlock(snap, notify);
        if (changed) {
          this.cache.recomputeDocumentDerivations(notify);
          this.cache.recomputeDatasetProjections(notify);
          this.cache.flush(notify);
        }
      } catch {
        // Ignore refresh failure if component was removed or disconnected concurrently
      }
    });
  }

  private async refreshText(tid: string): Promise<void> {
    return this.enqueueWork(async () => {
      const gen = this.hydrateGeneration;
      if (this.disposed || this.store.getSnapshot().status !== "connected") {
        return;
      }
      try {
        const tv = await this.store.readText(tid);
        if (this.disposed || gen !== this.hydrateGeneration) {
          return;
        }
        const notify = new Set<() => void>();
        const changed = this.cache.upsertText(textSnapshotFromTextView(tv), notify);
        if (changed) {
          if (this.cache.headingTextIds.has(tid)) {
            this.cache.recomputeDocumentDerivations(notify);
          }
          this.cache.flush(notify);
        }
      } catch {
        // Ignore refresh failure
      }
    });
  }

  private async handlePatchEvent(event: ArcaThinPatchEventLike): Promise<void> {
    if (this.disposed || this.store.getSnapshot().status !== "connected") {
      return;
    }
    if (event.resynchronize || event.patches.length === 0) {
      const gen = ++this.hydrateGeneration;
      await this.runHydrate(gen);
      return;
    }

    let needsFullHydrate = false;
    let dirtyRoot = false;
    let dirtyComments = false;
    let needsDerivations = false;
    let needsProjections = false;
    const dirtyComponents = new Set<string>();
    const dirtyTexts = new Set<string>();

    for (const patch of event.patches) {
      switch (patch.kind) {
        case "ComponentInserted":
        case "ComponentRemoved":
        case "ComponentMoved":
          needsDerivations = true;
          needsProjections = true;
          if (patch.componentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.componentIdHex));
          }
          if (patch.placement?.targetKind === "ScopeRoot") {
            dirtyRoot = true;
          } else if (patch.placement?.parentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.placement.parentIdHex));
          }
          if (patch.oldPlacement?.targetKind === "ScopeRoot") {
            dirtyRoot = true;
          } else if (patch.oldPlacement?.parentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.oldPlacement.parentIdHex));
          }
          break;
        case "ComponentChanged":
          if (patch.componentIdHex) {
            const cid = normalizeArcaHexId(patch.componentIdHex);
            dirtyComponents.add(cid);
            const existing = this.cache.blocks.get(cid);
            if (
              existing &&
              (existing.typeId === "core.dataset" ||
                existing.typeId === "core.table-view" ||
                existing.typeId === "core.chart-view")
            ) {
              needsProjections = true;
            }
          }
          if (!patch.fieldPaths || patch.fieldPaths.length === 0) {
            needsDerivations = true;
            needsProjections = true;
          } else {
            for (const path of patch.fieldPaths) {
              if (DERIVATION_RELEVANT_FIELDS.has(path.field)) {
                needsDerivations = true;
              }
              if (
                path.field === "cells" ||
                path.field === "columns" ||
                path.field === "label_field" ||
                path.field === "value_field"
              ) {
                needsProjections = true;
              }
            }
          }
          break;
        case "DerivedChanged":
          needsProjections = true;
          if (patch.componentIdHex) {
            dirtyComponents.add(normalizeArcaHexId(patch.componentIdHex));
          }
          break;
        case "TextInserted":
        case "TextDeleted":
          if (patch.textIdHex) {
            const tid = normalizeArcaHexId(patch.textIdHex);
            dirtyTexts.add(tid);
            if (this.cache.headingTextIds.has(tid)) {
              needsDerivations = true;
            }
          }
          break;
        case "MarksChanged":
        case "InlineChanged":
          if (patch.textIdHex) {
            dirtyTexts.add(normalizeArcaHexId(patch.textIdHex));
          }
          break;
        case "CommentChanged":
          dirtyComments = true;
          break;
        case "RegistryChanged":
          break;
        case "Unrecognized":
          if (patch.targetIdHex) {
            const tid = normalizeArcaHexId(patch.targetIdHex);
            dirtyComponents.add(tid);
            dirtyTexts.add(tid);
            needsDerivations = true;
            needsProjections = true;
          } else {
            needsFullHydrate = true;
          }
          break;
      }
    }

    if (needsFullHydrate) {
      const gen = ++this.hydrateGeneration;
      await this.runHydrate(gen);
      return;
    }

    const gen = this.hydrateGeneration;
    const notify = new Set<() => void>();

    if (dirtyRoot) {
      try {
        const roots = await this.store.rootChildren();
        if (this.disposed || gen !== this.hydrateGeneration) {
          return;
        }
        this.cache.setRootChildren(roots, notify);
        for (const rawId of roots) {
          const cid = normalizeArcaHexId(rawId);
          if (!this.cache.blocks.has(cid)) {
            dirtyComponents.add(cid);
          }
        }
      } catch {
        // Ignore transient disconnect
      }
    }

    const pendingComponents = Array.from(dirtyComponents);
    const visited = new Set<string>();
    while (pendingComponents.length > 0) {
      const cid = pendingComponents.shift()!;
      if (visited.has(cid)) {
        continue;
      }
      visited.add(cid);
      try {
        const view = await this.store.readComponent(cid);
        if (this.disposed || gen !== this.hydrateGeneration) {
          return;
        }
        const snap = blockSnapshotFromComponentView(view);
        if (
          snap.typeId === "core.dataset" ||
          snap.typeId === "core.table-view" ||
          snap.typeId === "core.chart-view"
        ) {
          needsProjections = true;
        }
        this.cache.upsertBlock(snap, notify);
        for (const field of snap.fields.values()) {
          if (field.kind === "ownedText") {
            const tid = normalizeArcaHexId(field.textIdHex);
            if (!this.cache.texts.has(tid)) {
              dirtyTexts.add(tid);
            }
          }
        }
        const sourceRef = readBlockReferenceField(snap, "source");
        if (sourceRef && !this.cache.blocks.has(sourceRef.targetComponentIdHex)) {
          pendingComponents.push(sourceRef.targetComponentIdHex);
        }
        for (const children of snap.slots.values()) {
          for (const childId of children) {
            if (!this.cache.blocks.has(childId)) {
              pendingComponents.push(childId);
            }
          }
        }
      } catch (error) {
        if (isExplicitNotFoundOrTombstonedError(error)) {
          this.cache.removeBlock(cid, notify);
        }
      }
    }

    for (const tid of dirtyTexts) {
      try {
        const tv = await this.store.readText(tid);
        if (this.disposed || gen !== this.hydrateGeneration) {
          return;
        }
        this.cache.upsertText(textSnapshotFromTextView(tv), notify);
      } catch {
        // Ignore if target wasn't a text resource
      }
    }

    if (dirtyComments) {
      try {
        const ids = await this.store.readCommentIds();
        if (this.disposed || gen !== this.hydrateGeneration) {
          return;
        }
        const grouped = new Map<string, CommentView[]>();
        for (const id of ids) {
          try {
            const c = await this.store.readComment(id);
            if (this.disposed || gen !== this.hydrateGeneration) {
              return;
            }
            const tid = normalizeArcaHexId(c.textIdHex);
            let list = grouped.get(tid);
            if (!list) {
              list = [];
              grouped.set(tid, list);
            }
            list.push(c);
          } catch {
            // Ignore stale comment
          }
        }
        const frozen = new Map<string, readonly CommentView[]>();
        for (const [tid, list] of grouped) {
          list.sort((a, b) =>
            a.commentIdHex < b.commentIdHex
              ? -1
              : a.commentIdHex > b.commentIdHex
                ? 1
                : 0,
          );
          frozen.set(tid, Object.freeze(list));
        }
        this.cache.replaceAllComments(frozen, notify);
      } catch {
        // Ignore comment refresh failure
      }
    }

    if (this.disposed || gen !== this.hydrateGeneration) {
      return;
    }

    if (needsDerivations) {
      this.cache.recomputeDocumentDerivations(notify);
    }
    if (needsProjections) {
      this.cache.recomputeDatasetProjections(notify);
    }
    this.cache.flush(notify);
  }
}

/** Creates a WASM-free granular `ArcaBlockDataSource` adapting any `ArcaThinReactStore`-compatible store. */
export function createArcaThinBlockDataSource(
  store: ArcaThinStoreLike,
  options?: ArcaThinBlockDataSourceOptions,
): ArcaThinBlockDataSource {
  return new ArcaThinBlockDataSource(store, options);
}

// MARK: - In-Memory Block Data Source (SSR, Tests, Custom Hosts)

export interface ArcaInMemoryBlockDataSourceInit {
  readonly rootChildren?: readonly string[];
  readonly blocks?: readonly ArcaBlockNodeSnapshot[];
  readonly texts?: readonly ArcaTextNodeSnapshot[];
  readonly comments?: ReadonlyMap<string, readonly CommentView[]>;
  readonly canEditInline?: boolean;
}

interface InMemoryHistorySnapshot {
  readonly rootChildren: readonly string[];
  readonly blocks: ReadonlyMap<string, ArcaBlockNodeSnapshot>;
  readonly texts: ReadonlyMap<string, ArcaTextNodeSnapshot>;
}

export class ArcaInMemoryBlockDataSource implements ArcaBlockDataSource {
  public readonly canEditInline: boolean;
  private readonly cache = new GranularBlockCache();
  private idCounter = 0x1000_0000;
  private readonly undoStack: InMemoryHistorySnapshot[] = [];
  private readonly redoStack: InMemoryHistorySnapshot[] = [];

  constructor(init?: ArcaInMemoryBlockDataSourceInit) {
    this.canEditInline = init?.canEditInline ?? true;
    const silent = new Set<() => void>();
    if (init?.rootChildren) {
      this.cache.setRootChildren(init.rootChildren, silent);
    }
    if (init?.blocks) {
      for (const block of init.blocks) {
        this.cache.upsertBlock(block, silent);
      }
    }
    if (init?.texts) {
      for (const text of init.texts) {
        this.cache.upsertText(text, silent);
      }
    }
    if (init?.comments) {
      this.cache.replaceAllComments(init.comments, silent);
    }
    this.cache.recomputeDocumentDerivations(silent);
    this.cache.recomputeDatasetProjections(silent);
  }

  private nextHexId(): string {
    this.idCounter += 1;
    return this.idCounter.toString(16).padStart(32, "0");
  }

  private captureHistorySnapshot(): InMemoryHistorySnapshot {
    return {
      rootChildren: [...this.cache.rootChildren],
      blocks: new Map(this.cache.blocks),
      texts: new Map(this.cache.texts),
    };
  }

  private pushUndoPoint(): void {
    this.undoStack.push(this.captureHistorySnapshot());
    if (this.undoStack.length > 200) {
      this.undoStack.shift();
    }
    this.redoStack.length = 0;
  }

  private restoreHistorySnapshot(snap: InMemoryHistorySnapshot): void {
    const notify = new Set<() => void>();
    this.cache.setRootChildren(snap.rootChildren, notify);
    for (const block of snap.blocks.values()) {
      this.cache.upsertBlock(block, notify);
    }
    for (const id of Array.from(this.cache.blocks.keys())) {
      if (!snap.blocks.has(id)) {
        this.cache.removeBlock(id, notify);
      }
    }
    for (const text of snap.texts.values()) {
      this.cache.upsertText(text, notify);
    }
    for (const id of Array.from(this.cache.texts.keys())) {
      if (!snap.texts.has(id)) {
        this.cache.removeText(id, notify);
      }
    }
    this.cache.recomputeDocumentDerivations(notify);
    this.cache.recomputeDatasetProjections(notify);
    this.cache.flush(notify);
  }

  canUndo(): boolean {
    return this.undoStack.length > 0;
  }

  canRedo(): boolean {
    return this.redoStack.length > 0;
  }

  getRootChildren(): readonly string[] {
    return this.cache.rootChildren;
  }

  subscribeRootChildren = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeRootChildren(listener);

  getBlock(blockId: string): ArcaBlockNodeSnapshot | null {
    return this.cache.getBlock(blockId);
  }

  subscribeBlock = (blockId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeBlock(blockId, listener);

  getSlotChildren(parentId: string, slot: string): readonly string[] {
    return this.cache.getSlotChildren(parentId, slot);
  }

  getText(textId: string): ArcaTextNodeSnapshot | null {
    return this.cache.getText(textId);
  }

  subscribeText = (textId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeText(textId, listener);

  getListOrdinal(blockId: string): ArcaListOrdinalEntry | null {
    return this.cache.getListOrdinal(blockId);
  }

  subscribeListOrdinal = (blockId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeListOrdinal(blockId, listener);

  getTocEntries(): readonly ArcaTocEntry[] {
    return this.cache.tocEntries;
  }

  subscribeToc = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeToc(listener);

  getFootnoteIndex(): ArcaFootnoteIndex {
    return this.cache.footnoteIndex;
  }

  subscribeFootnotes = (listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeFootnotes(listener);

  getTableProjection(viewId: string): ArcaBlockTableProjection | null {
    return this.cache.getTableProjection(viewId);
  }

  subscribeTableProjection = (
    viewId: string,
    listener: () => void,
  ): ArcaUnsubscribe => this.cache.subscribeTableProjection(viewId, listener);

  getChartProjection(viewId: string): ArcaBlockChartProjection | null {
    return this.cache.getChartProjection(viewId);
  }

  subscribeChartProjection = (
    viewId: string,
    listener: () => void,
  ): ArcaUnsubscribe => this.cache.subscribeChartProjection(viewId, listener);

  getComments(textId: string): readonly CommentView[] {
    return this.cache.getComments(textId);
  }

  subscribeComments = (textId: string, listener: () => void): ArcaUnsubscribe =>
    this.cache.subscribeComments(textId, listener);

  setRootChildren(ids: readonly string[]): void {
    const notify = new Set<() => void>();
    if (this.cache.setRootChildren(ids, notify)) {
      this.cache.recomputeDocumentDerivations(notify);
      this.cache.flush(notify);
    }
  }

  upsertBlock(block: ArcaBlockNodeSnapshot): void {
    const notify = new Set<() => void>();
    if (this.cache.upsertBlock(block, notify)) {
      this.cache.recomputeDocumentDerivations(notify);
      this.cache.recomputeDatasetProjections(notify);
      this.cache.flush(notify);
    }
  }

  removeBlock(blockId: string): void {
    const notify = new Set<() => void>();
    if (this.cache.removeBlock(blockId, notify)) {
      this.cache.recomputeDocumentDerivations(notify);
      this.cache.recomputeDatasetProjections(notify);
      this.cache.flush(notify);
    }
  }

  upsertText(text: ArcaTextNodeSnapshot): void {
    const notify = new Set<() => void>();
    if (this.cache.upsertText(text, notify)) {
      if (this.cache.headingTextIds.has(normalizeArcaHexId(text.id))) {
        this.cache.recomputeDocumentDerivations(notify);
      }
      this.cache.flush(notify);
    }
  }

  removeText(textId: string): void {
    const notify = new Set<() => void>();
    if (this.cache.removeText(textId, notify)) {
      this.cache.recomputeDocumentDerivations(notify);
      this.cache.flush(notify);
    }
  }

  setComments(textId: string, comments: readonly CommentView[]): void {
    const notify = new Set<() => void>();
    this.cache.setCommentsForText(textId, comments, notify);
    this.cache.flush(notify);
  }

  private getChildrenForTarget(target: PlacementTarget): readonly string[] {
    return target.kind === "scopeRoot"
      ? this.cache.rootChildren
      : this.cache.getSlotChildren(target.parentIdHex, target.slot);
  }

  private setChildrenForTarget(
    target: PlacementTarget,
    nextChildren: readonly string[],
    notify: Set<() => void>,
  ): void {
    const normalized = Object.freeze(nextChildren.map(normalizeArcaHexId));
    if (target.kind === "scopeRoot") {
      this.cache.setRootChildren(normalized, notify);
    } else {
      const parent = this.cache.getBlock(target.parentIdHex);
      if (parent) {
        const nextSlots = new Map(parent.slots);
        if (normalized.length === 0) {
          nextSlots.delete(target.slot);
        } else {
          nextSlots.set(target.slot, normalized);
        }
        this.cache.upsertBlock(
          Object.freeze({ ...parent, slots: nextSlots }),
          notify,
        );
      }
    }
    for (let i = 0; i < normalized.length; i += 1) {
      const child = this.cache.getBlock(normalized[i]!);
      if (child) {
        this.cache.upsertBlock(
          Object.freeze({
            ...child,
            lifecycle: Object.freeze({ state: "attached", target, index: i }),
          }),
          notify,
        );
      }
    }
  }

  private attachInMemory(
    blockId: string,
    target: PlacementTarget,
    before: BlockRef,
    after: BlockRef,
    notify: Set<() => void>,
  ): void {
    const bid = normalizeArcaHexId(blockId);
    const current = [...this.getChildrenForTarget(target)].map(normalizeArcaHexId).filter((id) => id !== bid);
    let insertIdx = current.length;
    if (before.kind === "start") {
      insertIdx = 0;
    } else if (before.kind === "component") {
      const idx = current.indexOf(normalizeArcaHexId(before.componentIdHex));
      insertIdx = idx >= 0 ? idx + 1 : current.length;
    } else if (after.kind === "component") {
      const idx = current.indexOf(normalizeArcaHexId(after.componentIdHex));
      insertIdx = idx >= 0 ? idx : current.length;
    }
    current.splice(insertIdx, 0, bid);
    this.setChildrenForTarget(target, current, notify);
  }

  private detachAndRemoveInMemory(blockId: string, notify: Set<() => void>): void {
    const bid = normalizeArcaHexId(blockId);
    const existing = this.cache.getBlock(bid);
    if (!existing) {
      return;
    }
    if (existing.lifecycle.state === "attached") {
      const target = existing.lifecycle.target;
      const nextSiblings = this.getChildrenForTarget(target)
        .map(normalizeArcaHexId)
        .filter((id) => id !== bid);
      this.setChildrenForTarget(target, nextSiblings, notify);
    }
    const queue: string[] = [bid];
    while (queue.length > 0) {
      const cid = queue.shift()!;
      const block = this.cache.getBlock(cid);
      if (!block) continue;
      for (const children of block.slots.values()) {
        for (const childId of children) {
          queue.push(childId);
        }
      }
      this.cache.removeBlock(cid, notify);
    }
  }

  private createOwnedTextBlockInMemory(
    typeId: string,
    textFieldName: string | null,
    fieldsList: ReadonlyArray<readonly [string, CborValue]>,
    initialText: string | ArcaTextNodeSnapshot | null,
    notify: Set<() => void>,
    schemaVersion = 1,
  ): { readonly blockId: string; readonly textId: string | null } {
    const blockId = this.nextHexId();
    const fields = new Map<string, FieldView>();
    for (const [k, v] of fieldsList) {
      fields.set(k, Object.freeze({ kind: "value", isSet: true, value: v }));
    }
    let textId: string | null = null;
    if (textFieldName) {
      textId = this.nextHexId();
      fields.set(textFieldName, Object.freeze({ kind: "ownedText", textIdHex: textId }));
      const plainOnly = textPolicyForBlockType(typeId) === "plain";
      let textSnap: ArcaTextNodeSnapshot;
      if (initialText && typeof initialText !== "string") {
        textSnap = sliceInMemoryTextSnapshot(
          initialText,
          0,
          countUnicodeScalars(initialText.visibleText),
          textId,
          0,
          plainOnly,
        );
      } else {
        textSnap = Object.freeze({
          id: textId,
          visibleText: typeof initialText === "string" ? initialText : "",
          marks: Object.freeze([]),
          inlines: Object.freeze([]),
        });
      }
      this.cache.upsertText(textSnap, notify);
    }
    const block: ArcaBlockNodeSnapshot = Object.freeze({
      id: blockId,
      typeId,
      schemaVersion,
      lifecycle: Object.freeze({ state: "detached" }),
      fields,
      slots: new Map(),
    });
    this.cache.upsertBlock(block, notify);
    return { blockId, textId };
  }

  private createSpecInMemory(
    spec: ArcaBlockCreateSpec,
    placement: { readonly target: PlacementTarget; readonly before: BlockRef; readonly after: BlockRef },
    copyFrom: ArcaTextNodeSnapshot | null,
    notify: Set<() => void>,
  ): ArcaCreatedBlockResult {
    const typeId = blockTypeIdForSpec(spec);
    if (
      spec.kind === "blockquote" ||
      spec.kind === "callout" ||
      spec.kind === "footnote-definition"
    ) {
      const container = this.createOwnedTextBlockInMemory(
        typeId,
        null,
        initialFieldsForBlockSpec(spec),
        null,
        notify,
      );
      const child = this.createOwnedTextBlockInMemory(
        "core.paragraph",
        "text",
        [],
        copyFrom ?? spec.text ?? "",
        notify,
      );
      this.attachInMemory(container.blockId, placement.target, placement.before, placement.after, notify);
      this.attachInMemory(
        child.blockId,
        { kind: "slot", parentIdHex: container.blockId, slot: "content" },
        { kind: "start" },
        { kind: "end" },
        notify,
      );
      return Object.freeze({
        blockId: container.blockId,
        textId: child.textId,
        childBlockIds: Object.freeze([child.blockId]),
      });
    }

    if (spec.kind === "details") {
      const details = this.createOwnedTextBlockInMemory("core.details", null, [], null, notify);
      const summary = this.createOwnedTextBlockInMemory(
        "core.paragraph",
        "text",
        [],
        copyFrom ?? spec.summaryText ?? "",
        notify,
      );
      const content = this.createOwnedTextBlockInMemory(
        "core.paragraph",
        "text",
        [],
        spec.contentText ?? "",
        notify,
      );
      this.attachInMemory(details.blockId, placement.target, placement.before, placement.after, notify);
      this.attachInMemory(
        summary.blockId,
        { kind: "slot", parentIdHex: details.blockId, slot: "summary" },
        { kind: "start" },
        { kind: "end" },
        notify,
      );
      this.attachInMemory(
        content.blockId,
        { kind: "slot", parentIdHex: details.blockId, slot: "content" },
        { kind: "start" },
        { kind: "end" },
        notify,
      );
      return Object.freeze({
        blockId: details.blockId,
        textId: summary.textId,
        secondaryTextId: content.textId,
        childBlockIds: Object.freeze([summary.blockId, content.blockId]),
      });
    }

    if (spec.kind === "column-group") {
      const count = Math.max(1, Math.min(6, Math.trunc(spec.columnCount ?? 2)));
      const group = this.createOwnedTextBlockInMemory("core.column-group", null, [], null, notify);
      this.attachInMemory(group.blockId, placement.target, placement.before, placement.after, notify);
      const colIds: string[] = [];
      let firstTextId: string | null = null;
      let prevCol: BlockRef = { kind: "start" };
      for (let i = 0; i < count; i += 1) {
        const explicitWidth = spec.widths?.[i]?.trim();
        const widthStr = explicitWidth
          ? (explicitWidth.endsWith("%") ? explicitWidth : `${explicitWidth}%`)
          : `${(100 / count).toFixed(2).replace(/\.?0+$/, "")}%`;
        const col = this.createOwnedTextBlockInMemory("core.column", null, [["width", Cbor.text(widthStr)]], null, notify);
        const para = this.createOwnedTextBlockInMemory("core.paragraph", "text", [], i === 0 ? copyFrom ?? "" : "", notify);
        this.attachInMemory(col.blockId, { kind: "slot", parentIdHex: group.blockId, slot: "columns" }, prevCol, { kind: "end" }, notify);
        this.attachInMemory(para.blockId, { kind: "slot", parentIdHex: col.blockId, slot: "content" }, { kind: "start" }, { kind: "end" }, notify);
        colIds.push(col.blockId);
        if (i === 0) firstTextId = para.textId;
        prevCol = { kind: "component", componentIdHex: col.blockId };
      }
      return Object.freeze({ blockId: group.blockId, textId: firstTextId, childBlockIds: Object.freeze(colIds) });
    }

    if (spec.kind === "table") {
      const rowCount = Math.max(1, Math.min(50, Math.trunc(spec.rows ?? 2)));
      const colCount = Math.max(1, Math.min(12, Math.trunc(spec.columns ?? 3)));
      const headerRow = spec.headerRow ?? true;
      const table = this.createOwnedTextBlockInMemory("core.table", null, [], null, notify);
      this.attachInMemory(table.blockId, placement.target, placement.before, placement.after, notify);
      const colIds: string[] = [];
      let prevCol: BlockRef = { kind: "start" };
      for (let c = 0; c < colCount; c += 1) {
        const col = this.createOwnedTextBlockInMemory("core.table-column", null, [], null, notify);
        this.attachInMemory(col.blockId, { kind: "slot", parentIdHex: table.blockId, slot: "columns" }, prevCol, { kind: "end" }, notify);
        colIds.push(col.blockId);
        prevCol = { kind: "component", componentIdHex: col.blockId };
      }
      const rowIds: string[] = [];
      let firstTextId: string | null = null;
      let prevRow: BlockRef = { kind: "start" };
      for (let r = 0; r < rowCount; r += 1) {
        const row = this.createOwnedTextBlockInMemory("core.table-row", null, [], null, notify);
        this.attachInMemory(row.blockId, { kind: "slot", parentIdHex: table.blockId, slot: "rows" }, prevRow, { kind: "end" }, notify);
        rowIds.push(row.blockId);
        if (r === 0 && headerRow) {
          const curRow = this.cache.getBlock(row.blockId)!;
          const nextFields = new Map(curRow.fields);
          const attrEntries = new Map<string, CborValue>();
          for (const colId of colIds) {
            attrEntries.set(colId, makeInMemoryHeaderAttr());
          }
          nextFields.set("cell_attributes", Object.freeze({ kind: "map", entries: attrEntries }));
          this.cache.upsertBlock(Object.freeze({ ...curRow, fields: nextFields }), notify);
        }
        for (let c = 0; c < colIds.length; c += 1) {
          const colId = colIds[c]!;
          const cell = this.createOwnedTextBlockInMemory(
            "core.paragraph",
            "text",
            [],
            r === 0 && c === 0 ? copyFrom ?? "" : "",
            notify,
          );
          this.attachInMemory(
            cell.blockId,
            { kind: "slot", parentIdHex: row.blockId, slot: `cell:${colId}` },
            { kind: "start" },
            { kind: "end" },
            notify,
          );
          if (r === 0 && c === 0) firstTextId = cell.textId;
        }
        prevRow = { kind: "component", componentIdHex: row.blockId };
      }
      return Object.freeze({ blockId: table.blockId, textId: firstTextId, childBlockIds: Object.freeze(rowIds) });
    }

    const textFieldName =
      typeId === "core.paragraph" || typeId === "core.heading"
        ? "text"
        : typeId === "core.code-block"
          ? "code"
          : typeId === "core.equation"
            ? "tex"
            : typeId === "core.image" ||
                typeId === "core.video" ||
                typeId === "core.audio" ||
                typeId === "core.file" ||
                typeId === "core.media-embed"
              ? "caption"
              : spec.kind === "custom" && spec.initialText !== undefined
                ? "text"
                : null;
    const initStr =
      spec.kind === "paragraph" ||
      spec.kind === "heading" ||
      spec.kind === "bulleted-list" ||
      spec.kind === "numbered-list" ||
      spec.kind === "task-list"
        ? (spec.text ?? "")
        : spec.kind === "code-block"
          ? (spec.code ?? "")
          : spec.kind === "equation"
            ? (spec.tex ?? "")
            : spec.kind === "image" ||
                spec.kind === "video" ||
                spec.kind === "audio" ||
                spec.kind === "file" ||
                spec.kind === "media-embed"
              ? (spec.caption ?? "")
              : spec.kind === "custom"
                ? (spec.initialText ?? "")
                : "";
    const created = this.createOwnedTextBlockInMemory(
      typeId,
      textFieldName,
      initialFieldsForBlockSpec(spec),
      copyFrom ?? initStr,
      notify,
      spec.kind === "custom" ? (spec.schemaVersion ?? 1) : 1,
    );
    this.attachInMemory(created.blockId, placement.target, placement.before, placement.after, notify);
    return Object.freeze({ blockId: created.blockId, textId: created.textId });
  }

  private finalizeInMemoryMutation(notify: Set<() => void>): void {
    this.cache.recomputeDocumentDerivations(notify);
    this.cache.recomputeDatasetProjections(notify);
    this.cache.flush(notify);
  }

  async setBlockField(
    componentId: string,
    field: string,
    key: string | null,
    value: CborValue | null,
  ): Promise<void> {
    const existing = this.cache.getBlock(componentId);
    if (!existing) {
      return;
    }
    this.pushUndoPoint();
    const nextFields = new Map<string, FieldView>(existing.fields);
    if (key === null) {
      if (value === null) {
        nextFields.set(field, Object.freeze({ kind: "value", isSet: false }));
      } else {
        nextFields.set(field, Object.freeze({ kind: "value", isSet: true, value }));
      }
    } else {
      const currentField = nextFields.get(field);
      const nextMap = new Map<string, CborValue>(
        currentField && currentField.kind === "map" ? currentField.entries : [],
      );
      if (value === null) {
        nextMap.delete(key);
      } else {
        nextMap.set(key, value);
      }
      nextFields.set(field, Object.freeze({ kind: "map", entries: nextMap }));
    }
    this.upsertBlock(
      Object.freeze({
        ...existing,
        fields: nextFields,
      }),
    );
  }

  async replaceTextUtf16Range(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
  ): Promise<void> {
    const existing = this.cache.getText(textId);
    if (!existing) {
      return;
    }
    this.pushUndoPoint();
    const startScalar = utf16OffsetToScalarIndex(existing.visibleText, startUtf16);
    const endScalar = utf16OffsetToScalarIndex(
      existing.visibleText,
      startUtf16 + deleteLenUtf16,
    );
    this.upsertText(spliceInMemoryText(existing, startScalar, endScalar, insertedText));
  }

  async replaceTextUtf16RangeWithMarks(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
    markOps: readonly ArcaPendingMarkOp[],
  ): Promise<void> {
    const existing = this.cache.getText(textId);
    if (!existing) {
      return;
    }
    this.pushUndoPoint();
    const startScalar = utf16OffsetToScalarIndex(existing.visibleText, startUtf16);
    const endScalar = utf16OffsetToScalarIndex(
      existing.visibleText,
      startUtf16 + deleteLenUtf16,
    );
    let next = spliceInMemoryText(existing, startScalar, endScalar, insertedText);
    const insertedScalars = countUnicodeScalars(insertedText);
    let nextMarks = next.marks;
    for (const op of markOps) {
      const relStart = Math.max(0, Math.min(insertedScalars, op.startOffsetScalar ?? 0));
      const relEnd = Math.max(
        relStart,
        Math.min(insertedScalars, op.endOffsetScalar ?? insertedScalars),
      );
      if (relEnd <= relStart) continue;
      if (op.value === null) {
        nextMarks = applyInMemoryClearMark(
          nextMarks,
          startScalar + relStart,
          startScalar + relEnd,
          op.key,
        );
      } else {
        nextMarks = applyInMemorySetMark(
          nextMarks,
          startScalar + relStart,
          startScalar + relEnd,
          op.key,
          op.value,
        );
      }
    }
    next = Object.freeze({ ...next, marks: nextMarks });
    this.upsertText(next);
  }

  async setTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: CborValue | boolean | string,
    _boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    const existing = this.cache.getText(textId);
    if (!existing || endScalar <= startScalar) {
      return;
    }
    this.pushUndoPoint();
    this.upsertText(
      Object.freeze({
        ...existing,
        marks: applyInMemorySetMark(existing.marks, startScalar, endScalar, key, value),
      }),
    );
  }

  async clearTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    _boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    const existing = this.cache.getText(textId);
    if (!existing || endScalar <= startScalar) {
      return;
    }
    this.pushUndoPoint();
    this.upsertText(
      Object.freeze({
        ...existing,
        marks: applyInMemoryClearMark(existing.marks, startScalar, endScalar, key),
      }),
    );
  }

  async toggleTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value?: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean> {
    const existing = this.cache.getText(textId);
    if (!existing || endScalar <= startScalar) {
      return false;
    }
    const active = isArcaMarkActiveAcrossRange(existing.marks, startScalar, endScalar, key);
    if (active) {
      await this.clearTextMark(textId, startScalar, endScalar, key, boundaryMode);
      return false;
    }
    await this.setTextMark(textId, startScalar, endScalar, key, value ?? Cbor.bool(true), boundaryMode);
    return true;
  }

  async insertTextInline(
    textId: string,
    scalarIndex: number,
    inlineKind: InlineKind,
    value: CborValue,
    replaceEndScalar?: number,
  ): Promise<void> {
    const existing = this.cache.getText(textId);
    if (!existing) {
      return;
    }
    this.pushUndoPoint();
    const endScalar =
      replaceEndScalar !== undefined && replaceEndScalar > scalarIndex
        ? replaceEndScalar
        : scalarIndex;
    this.upsertText(
      spliceInMemoryText(existing, scalarIndex, endScalar, "", {
        kind: inlineKind,
        value,
      }),
    );
  }

  async createBlock(
    spec: ArcaBlockCreateSpec,
    placement?: ArcaBlockPlacement,
  ): Promise<ArcaCreatedBlockResult> {
    this.pushUndoPoint();
    const resolved = resolveArcaPlacement(
      placement,
      (id) => this.cache.getBlock(id),
      (target) => this.getChildrenForTarget(target),
    );
    const notify = new Set<() => void>();
    const created = this.createSpecInMemory(spec, resolved, null, notify);
    this.finalizeInMemoryMutation(notify);
    return created;
  }

  async splitBlock(
    blockId: string,
    splitUtf16Offset: number,
    options?: ArcaSplitBlockOptions,
  ): Promise<ArcaSplitBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = this.cache.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      return Object.freeze({
        newBlockId: null,
        newTextId: null,
        focusBlockId: bid,
        focusTextId: null,
        focusUtf16Offset: 0,
        action: "noop",
      });
    }
    const textId = readBlockPrimaryOwnedTextId(block);
    const textSnap = textId ? this.cache.getText(textId) : null;
    const visible = textSnap?.visibleText ?? "";
    const clampedUtf16 = Math.max(0, Math.min(visible.length, Math.trunc(splitUtf16Offset)));

    if (block.typeId === "core.code-block" || block.typeId === "core.equation") {
      if (!options?.exitCodeBlock && textId) {
        await this.replaceTextUtf16Range(textId, clampedUtf16, 0, "\n");
        return Object.freeze({
          newBlockId: null,
          newTextId: null,
          focusBlockId: bid,
          focusTextId: textId,
          focusUtf16Offset: clampedUtf16 + 1,
          action: "newline",
        });
      }
      const created = await this.createBlock({ kind: "paragraph" }, { afterBlockId: bid });
      return Object.freeze({
        newBlockId: created.blockId,
        newTextId: created.textId,
        focusBlockId: created.blockId,
        focusTextId: created.textId,
        focusUtf16Offset: 0,
        action: "split",
      });
    }

    const listType = readBlockStringField(block, "list_type");
    const indent = readBlockIntField(block, "indent") ?? 0;
    if (visible.length === 0 && listType !== null) {
      if (indent > 0) {
        await this.indentBlock(bid, -1);
        return Object.freeze({
          newBlockId: null,
          newTextId: null,
          focusBlockId: bid,
          focusTextId: textId,
          focusUtf16Offset: 0,
          action: "outdent",
        });
      }
      this.pushUndoPoint();
      const nextFields = new Map(block.fields);
      for (const f of ["list_type", "checked", "list_id", "list_style"] as const) {
        nextFields.set(f, Object.freeze({ kind: "value", isSet: false }));
      }
      this.upsertBlock(Object.freeze({ ...block, fields: nextFields }));
      return Object.freeze({
        newBlockId: null,
        newTextId: null,
        focusBlockId: bid,
        focusTextId: textId,
        focusUtf16Offset: 0,
        action: "exit-list",
      });
    }

    if (block.typeId === "core.heading" && clampedUtf16 >= visible.length) {
      const created = await this.createBlock({ kind: "paragraph" }, { afterBlockId: bid });
      return Object.freeze({
        newBlockId: created.blockId,
        newTextId: created.textId,
        focusBlockId: created.blockId,
        focusTextId: created.textId,
        focusUtf16Offset: 0,
        action: "paragraph-after-heading",
      });
    }

    this.pushUndoPoint();
    const notify = new Set<() => void>();
    const resolved = resolveArcaPlacement(
      { afterBlockId: bid },
      (id) => this.cache.getBlock(id),
      (target) => this.getChildrenForTarget(target),
    );
    const splitScalar = utf16OffsetToScalarIndex(visible, clampedUtf16);
    const totalScalars = countUnicodeScalars(visible);
    const tailSnap =
      textSnap && splitScalar < totalScalars
        ? sliceInMemoryTextSnapshot(textSnap, splitScalar, totalScalars, "tmp", 0, false)
        : null;
    const created = this.createOwnedTextBlockInMemory(
      "core.paragraph",
      "text",
      inheritedSplitFields(block),
      tailSnap ?? "",
      notify,
    );
    this.attachInMemory(created.blockId, resolved.target, resolved.before, resolved.after, notify);
    if (textSnap && splitScalar < totalScalars) {
      this.cache.upsertText(
        sliceInMemoryTextSnapshot(textSnap, 0, splitScalar, textSnap.id, 0, false),
        notify,
      );
    }
    this.finalizeInMemoryMutation(notify);
    return Object.freeze({
      newBlockId: created.blockId,
      newTextId: created.textId,
      focusBlockId: created.blockId,
      focusTextId: created.textId,
      focusUtf16Offset: 0,
      action: "split",
    });
  }

  async mergeWithPreviousBlock(blockId: string): Promise<ArcaMergeBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = this.cache.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      return Object.freeze({
        targetBlockId: bid,
        targetTextId: null,
        joinUtf16Offset: 0,
        action: "noop",
      });
    }
    const curTextId = readBlockPrimaryOwnedTextId(block);
    const indent = readBlockIntField(block, "indent") ?? 0;
    if (indent > 0) {
      await this.indentBlock(bid, -1);
      return Object.freeze({
        targetBlockId: bid,
        targetTextId: curTextId,
        joinUtf16Offset: 0,
        action: "outdent",
      });
    }
    const listType = readBlockStringField(block, "list_type");
    if (listType !== null) {
      this.pushUndoPoint();
      const nextFields = new Map(block.fields);
      for (const f of ["list_type", "checked", "list_id", "list_style"] as const) {
        nextFields.set(f, Object.freeze({ kind: "value", isSet: false }));
      }
      this.upsertBlock(Object.freeze({ ...block, fields: nextFields }));
      return Object.freeze({
        targetBlockId: bid,
        targetTextId: curTextId,
        joinUtf16Offset: 0,
        action: "clear-list",
      });
    }
    if (block.typeId === "core.heading") {
      const converted = await this.convertBlock(bid, { kind: "paragraph" });
      return Object.freeze({
        targetBlockId: converted.blockId,
        targetTextId: converted.textId,
        joinUtf16Offset: 0,
        action: "convert-heading",
      });
    }
    const siblings = this.getChildrenForTarget(block.lifecycle.target).map(normalizeArcaHexId);
    const idx = siblings.indexOf(bid);
    if (idx > 0 && curTextId) {
      const prevId = siblings[idx - 1]!;
      const prevBlock = this.cache.getBlock(prevId);
      const prevTextId = prevBlock ? readBlockPrimaryOwnedTextId(prevBlock) : null;
      if (prevBlock && prevTextId) {
        const prevText = this.cache.getText(prevTextId);
        const curText = this.cache.getText(curTextId);
        const joinUtf16Offset = prevText?.visibleText.length ?? 0;
        this.pushUndoPoint();
        const notify = new Set<() => void>();
        if (prevText && curText && curText.visibleText.length > 0) {
          const merged = concatInMemoryTextSnapshots(
            prevText,
            curText,
            textPolicyForBlockType(prevBlock.typeId) === "plain",
          );
          this.cache.upsertText(merged, notify);
        }
        this.detachAndRemoveInMemory(bid, notify);
        this.finalizeInMemoryMutation(notify);
        return Object.freeze({
          targetBlockId: prevId,
          targetTextId: prevTextId,
          joinUtf16Offset,
          action: "merged",
        });
      }
    }
    return Object.freeze({
      targetBlockId: bid,
      targetTextId: curTextId,
      joinUtf16Offset: 0,
      action: "noop",
    });
  }

  async convertBlock(
    blockId: string,
    targetSpec: ArcaBlockCreateSpec,
  ): Promise<ArcaConvertBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = this.cache.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      return Object.freeze({ blockId: bid, textId: null, replaced: false });
    }
    const targetTypeId = blockTypeIdForSpec(targetSpec);
    if (block.typeId === targetTypeId) {
      this.pushUndoPoint();
      const nextFields = new Map(block.fields);
      if (targetTypeId === "core.paragraph") {
        let lt: string | null = null;
        let chk: boolean | null = null;
        if (targetSpec.kind === "bulleted-list") lt = "bulleted";
        else if (targetSpec.kind === "numbered-list") lt = "numbered";
        else if (targetSpec.kind === "task-list") {
          lt = "task";
          chk = targetSpec.checked ?? false;
        } else if (targetSpec.kind === "paragraph") {
          lt = targetSpec.listType ?? null;
          chk = lt === "task" ? (targetSpec.checked ?? false) : null;
        }
        nextFields.set(
          "list_type",
          lt
            ? Object.freeze({ kind: "value", isSet: true, value: Cbor.text(lt) })
            : Object.freeze({ kind: "value", isSet: false }),
        );
        nextFields.set(
          "checked",
          chk !== null
            ? Object.freeze({ kind: "value", isSet: true, value: Cbor.bool(chk) })
            : Object.freeze({ kind: "value", isSet: false }),
        );
      } else if (targetTypeId === "core.heading" && targetSpec.kind === "heading") {
        nextFields.set(
          "level",
          Object.freeze({ kind: "value", isSet: true, value: Cbor.int(targetSpec.level) }),
        );
      } else if (targetTypeId === "core.callout" && targetSpec.kind === "callout") {
        if (targetSpec.icon !== undefined) {
          nextFields.set(
            "icon",
            targetSpec.icon
              ? Object.freeze({ kind: "value", isSet: true, value: Cbor.text(targetSpec.icon) })
              : Object.freeze({ kind: "value", isSet: false }),
          );
        }
        if (targetSpec.variant !== undefined) {
          nextFields.set(
            "variant",
            targetSpec.variant
              ? Object.freeze({ kind: "value", isSet: true, value: Cbor.text(targetSpec.variant) })
              : Object.freeze({ kind: "value", isSet: false }),
          );
        }
      } else if (targetTypeId === "core.code-block" && targetSpec.kind === "code-block") {
        if (targetSpec.language !== undefined) {
          nextFields.set(
            "language",
            targetSpec.language
              ? Object.freeze({ kind: "value", isSet: true, value: Cbor.text(targetSpec.language) })
              : Object.freeze({ kind: "value", isSet: false }),
          );
        }
      }
      this.upsertBlock(Object.freeze({ ...block, fields: nextFields }));
      return Object.freeze({
        blockId: bid,
        textId: readBlockPrimaryOwnedTextId(block),
        replaced: false,
      });
    }

    this.pushUndoPoint();
    const notify = new Set<() => void>();
    const directTextId = readBlockPrimaryOwnedTextId(block);
    const sourceText = directTextId ? this.cache.getText(directTextId) : null;
    const resolved = resolveArcaPlacement(
      { afterBlockId: bid },
      (id) => this.cache.getBlock(id),
      (target) => this.getChildrenForTarget(target),
    );
    const created = this.createSpecInMemory(targetSpec, resolved, sourceText, notify);
    this.detachAndRemoveInMemory(bid, notify);
    this.finalizeInMemoryMutation(notify);
    return Object.freeze({
      blockId: created.blockId,
      textId: created.textId,
      replaced: true,
    });
  }

  async moveBlock(
    blockId: string,
    target: PlacementTarget,
    before: BlockRef,
    after: BlockRef,
  ): Promise<void> {
    const bid = normalizeArcaHexId(blockId);
    const block = this.cache.getBlock(bid);
    if (!block) return;
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    if (block.lifecycle.state === "attached") {
      const oldTarget = block.lifecycle.target;
      const oldSiblings = this.getChildrenForTarget(oldTarget)
        .map(normalizeArcaHexId)
        .filter((id) => id !== bid);
      this.setChildrenForTarget(oldTarget, oldSiblings, notify);
    }
    this.attachInMemory(bid, target, before, after, notify);
    this.finalizeInMemoryMutation(notify);
  }

  async moveBlockByDelta(blockId: string, delta: -1 | 1): Promise<boolean> {
    const bid = normalizeArcaHexId(blockId);
    const block = this.cache.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") return false;
    const target = block.lifecycle.target;
    const neighbors = computeMoveByDeltaNeighbors(this.getChildrenForTarget(target), bid, delta);
    if (!neighbors) return false;
    await this.moveBlock(bid, target, neighbors.before, neighbors.after);
    return true;
  }

  async deleteBlock(blockId: string): Promise<ArcaDeleteBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = this.cache.getBlock(bid);
    if (!block) {
      return Object.freeze({ deleted: false, focusBlockId: null, focusTextId: null });
    }
    let focusBlockId: string | null = null;
    let focusTextId: string | null = null;
    if (block.lifecycle.state === "attached") {
      const siblings = this.getChildrenForTarget(block.lifecycle.target).map(normalizeArcaHexId);
      const idx = siblings.indexOf(bid);
      const candidate =
        idx > 0
          ? siblings[idx - 1]!
          : idx + 1 < siblings.length
            ? siblings[idx + 1]!
            : null;
      if (candidate) {
        const candBlock = this.cache.getBlock(candidate);
        focusBlockId = candidate;
        focusTextId = candBlock ? readBlockPrimaryOwnedTextId(candBlock) : null;
      }
    }
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    this.detachAndRemoveInMemory(bid, notify);
    this.finalizeInMemoryMutation(notify);
    return Object.freeze({ deleted: true, focusBlockId, focusTextId });
  }

  async indentBlock(blockId: string, delta: -1 | 1): Promise<number> {
    const bid = normalizeArcaHexId(blockId);
    const block = this.cache.getBlock(bid);
    if (!block) return 0;
    const cur = readBlockIntField(block, "indent") ?? 0;
    const next = Math.max(0, Math.min(8, cur + delta));
    if (next === cur) return cur;
    await this.setBlockField(bid, "indent", null, next > 0 ? Cbor.int(next) : null);
    return next;
  }

  async addTableRow(tableId: string, afterRowId?: string): Promise<ArcaTableRowResult> {
    const tid = normalizeArcaHexId(tableId);
    const cols = this.cache.getSlotChildren(tid, "columns").map(normalizeArcaHexId);
    const rows = this.cache.getSlotChildren(tid, "rows").map(normalizeArcaHexId);
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    const row = this.createOwnedTextBlockInMemory("core.table-row", null, [], null, notify);
    const before: BlockRef = afterRowId
      ? { kind: "component", componentIdHex: normalizeArcaHexId(afterRowId) }
      : rows.length > 0
        ? { kind: "component", componentIdHex: rows[rows.length - 1]! }
        : { kind: "start" };
    this.attachInMemory(row.blockId, { kind: "slot", parentIdHex: tid, slot: "rows" }, before, { kind: "end" }, notify);
    const cellBlockIds: string[] = [];
    let firstTextId: string | null = null;
    for (let i = 0; i < cols.length; i += 1) {
      const cell = this.createOwnedTextBlockInMemory("core.paragraph", "text", [], "", notify);
      this.attachInMemory(cell.blockId, { kind: "slot", parentIdHex: row.blockId, slot: `cell:${cols[i]!}` }, { kind: "start" }, { kind: "end" }, notify);
      cellBlockIds.push(cell.blockId);
      if (i === 0) firstTextId = cell.textId;
    }
    this.finalizeInMemoryMutation(notify);
    return Object.freeze({ rowId: row.blockId, cellBlockIds: Object.freeze(cellBlockIds), firstTextId });
  }

  async deleteTableRow(tableId: string, rowId: string): Promise<void> {
    const tid = normalizeArcaHexId(tableId);
    const rid = normalizeArcaHexId(rowId);
    if (!this.cache.getSlotChildren(tid, "rows").map(normalizeArcaHexId).includes(rid)) return;
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    this.detachAndRemoveInMemory(rid, notify);
    this.finalizeInMemoryMutation(notify);
  }

  async addTableColumn(tableId: string, afterColumnId?: string): Promise<ArcaTableColumnResult> {
    const tid = normalizeArcaHexId(tableId);
    const cols = this.cache.getSlotChildren(tid, "columns").map(normalizeArcaHexId);
    const rows = this.cache.getSlotChildren(tid, "rows").map(normalizeArcaHexId);
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    const col = this.createOwnedTextBlockInMemory("core.table-column", null, [], null, notify);
    const before: BlockRef = afterColumnId
      ? { kind: "component", componentIdHex: normalizeArcaHexId(afterColumnId) }
      : cols.length > 0
        ? { kind: "component", componentIdHex: cols[cols.length - 1]! }
        : { kind: "start" };
    this.attachInMemory(col.blockId, { kind: "slot", parentIdHex: tid, slot: "columns" }, before, { kind: "end" }, notify);
    const cellBlockIds: string[] = [];
    let firstTextId: string | null = null;
    for (let i = 0; i < rows.length; i += 1) {
      const rowId = rows[i]!;
      const cell = this.createOwnedTextBlockInMemory("core.paragraph", "text", [], "", notify);
      this.attachInMemory(cell.blockId, { kind: "slot", parentIdHex: rowId, slot: `cell:${col.blockId}` }, { kind: "start" }, { kind: "end" }, notify);
      cellBlockIds.push(cell.blockId);
      if (i === 0) firstTextId = cell.textId;
    }
    this.finalizeInMemoryMutation(notify);
    return Object.freeze({ columnId: col.blockId, cellBlockIds: Object.freeze(cellBlockIds), firstTextId });
  }

  async deleteTableColumn(tableId: string, columnId: string): Promise<void> {
    const tid = normalizeArcaHexId(tableId);
    const cid = normalizeArcaHexId(columnId);
    if (!this.cache.getSlotChildren(tid, "columns").map(normalizeArcaHexId).includes(cid)) return;
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    for (const rowId of this.cache.getSlotChildren(tid, "rows").map(normalizeArcaHexId)) {
      const rowBlock = this.cache.getBlock(rowId);
      if (!rowBlock) continue;
      for (const childId of getBlockSlotChildren(rowBlock, `cell:${cid}`)) {
        this.detachAndRemoveInMemory(childId, notify);
      }
    }
    this.detachAndRemoveInMemory(cid, notify);
    this.finalizeInMemoryMutation(notify);
  }

  async toggleTableHeaderRow(tableId: string, rowId: string): Promise<boolean> {
    const tid = normalizeArcaHexId(tableId);
    const rid = normalizeArcaHexId(rowId);
    const cols = this.cache.getSlotChildren(tid, "columns").map(normalizeArcaHexId);
    const rowBlock = this.cache.getBlock(rid);
    if (!rowBlock || cols.length === 0) return false;
    const nextHeader = !isTableRowHeader(rowBlock, cols);
    this.pushUndoPoint();
    const attrs = new Map(readBlockMapField(rowBlock, "cell_attributes"));
    for (const colId of cols) {
      attrs.set(colId, withCellAttributeHeader(attrs.get(colId), nextHeader));
    }
    const nextFields = new Map(rowBlock.fields);
    nextFields.set("cell_attributes", Object.freeze({ kind: "map", entries: attrs }));
    this.upsertBlock(Object.freeze({ ...rowBlock, fields: nextFields }));
    return nextHeader;
  }

  async addColumn(groupId: string, afterColumnId?: string): Promise<ArcaColumnResult> {
    const gid = normalizeArcaHexId(groupId);
    const cols = this.cache.getSlotChildren(gid, "columns").map(normalizeArcaHexId);
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    const widthStr = `${(100 / Math.max(1, cols.length + 1)).toFixed(2).replace(/\.?0+$/, "")}%`;
    const col = this.createOwnedTextBlockInMemory("core.column", null, [["width", Cbor.text(widthStr)]], null, notify);
    const para = this.createOwnedTextBlockInMemory("core.paragraph", "text", [], "", notify);
    const before: BlockRef = afterColumnId
      ? { kind: "component", componentIdHex: normalizeArcaHexId(afterColumnId) }
      : cols.length > 0
        ? { kind: "component", componentIdHex: cols[cols.length - 1]! }
        : { kind: "start" };
    this.attachInMemory(col.blockId, { kind: "slot", parentIdHex: gid, slot: "columns" }, before, { kind: "end" }, notify);
    this.attachInMemory(para.blockId, { kind: "slot", parentIdHex: col.blockId, slot: "content" }, { kind: "start" }, { kind: "end" }, notify);
    this.finalizeInMemoryMutation(notify);
    return Object.freeze({ columnId: col.blockId, contentBlockId: para.blockId, textId: para.textId });
  }

  async deleteColumn(groupId: string, columnId: string): Promise<void> {
    const gid = normalizeArcaHexId(groupId);
    const cid = normalizeArcaHexId(columnId);
    if (!this.cache.getSlotChildren(gid, "columns").map(normalizeArcaHexId).includes(cid)) return;
    this.pushUndoPoint();
    const notify = new Set<() => void>();
    this.detachAndRemoveInMemory(cid, notify);
    this.finalizeInMemoryMutation(notify);
  }

  async undo(): Promise<void> {
    const prev = this.undoStack.pop();
    if (!prev) return;
    this.redoStack.push(this.captureHistorySnapshot());
    this.restoreHistorySnapshot(prev);
  }

  async redo(): Promise<void> {
    const next = this.redoStack.pop();
    if (!next) return;
    this.undoStack.push(this.captureHistorySnapshot());
    this.restoreHistorySnapshot(next);
  }

  async closeUndoGroup(): Promise<void> {}

  dispose(): void {
    this.cache.clearListeners();
  }
}

// MARK: - Ephemeral Local-Only Block UI State (ADR-0023: details.open)

/**
 * Granular per-block ephemeral UI state (`ADR-0023` decision 1: `core.details@1`
 * `open` state is strictly local/personal and NEVER emits durable CRDT mutations).
 */
export class ArcaBlockLocalState {
  private readonly detailsOpen = new Map<string, boolean>();
  private readonly listeners = new Map<string, Set<() => void>>();

  constructor(
    initialDetailsOpen?:
      | Readonly<Record<string, boolean>>
      | ReadonlyMap<string, boolean>,
  ) {
    if (initialDetailsOpen instanceof Map) {
      for (const [k, v] of initialDetailsOpen) {
        this.detailsOpen.set(normalizeArcaHexId(k), v);
      }
    } else if (initialDetailsOpen) {
      for (const [k, v] of Object.entries(initialDetailsOpen)) {
        this.detailsOpen.set(normalizeArcaHexId(k), v);
      }
    }
  }

  isDetailsOpen(blockId: string, defaultOpen = false): boolean {
    const id = normalizeArcaHexId(blockId);
    const stored = this.detailsOpen.get(id);
    return stored !== undefined ? stored : defaultOpen;
  }

  setDetailsOpen(blockId: string, open: boolean): void {
    const id = normalizeArcaHexId(blockId);
    if (this.detailsOpen.get(id) === open) {
      return;
    }
    this.detailsOpen.set(id, open);
    this.notify(id);
  }

  toggleDetailsOpen(blockId: string, defaultOpen = false): boolean {
    const next = !this.isDetailsOpen(blockId, defaultOpen);
    this.setDetailsOpen(blockId, next);
    return next;
  }

  subscribeDetailsOpen(blockId: string, listener: () => void): ArcaUnsubscribe {
    const id = normalizeArcaHexId(blockId);
    let set = this.listeners.get(id);
    if (!set) {
      set = new Set();
      this.listeners.set(id, set);
    }
    set.add(listener);
    return () => {
      const current = this.listeners.get(id);
      if (current) {
        current.delete(listener);
        if (current.size === 0) {
          this.listeners.delete(id);
        }
      }
    };
  }

  reset(): void {
    const affected = Array.from(this.detailsOpen.keys());
    this.detailsOpen.clear();
    for (const id of affected) {
      this.notify(id);
    }
  }

  private notify(id: string): void {
    const set = this.listeners.get(id);
    if (!set) {
      return;
    }
    for (const listener of set) {
      listener();
    }
  }
}
