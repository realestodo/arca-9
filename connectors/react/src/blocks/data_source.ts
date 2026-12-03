import {
  encodeHostStep,
  type CborValue,
  type CommentView,
  type ComponentLifecycleView,
  type ComponentView,
  type FieldView,
  type HostStepCommand,
  type InlineView,
  type MarkRangeView,
  type Patch,
  type PlacementTarget,
  type TextView,
} from "@arca9/collab/client";

import {
  computeFlatListOrdinals,
  computeFootnoteIndex,
  computeTableOfContents,
  deriveDatasetChartProjection,
  deriveDatasetTableProjection,
  orderedTraversalSlotNames,
} from "./derivations";
import {
  blockSnapshotFromComponentView,
  normalizeArcaHexId,
  readBlockOwnedTextId,
  readBlockReferenceField,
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
  transactHostCommand(undoable: boolean, command: Uint8Array): unknown;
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
}

/** Structural thin patch-event interface satisfied by `ArcaThinPatchEvent`. */
export interface ArcaThinPatchEventLike {
  readonly patches: readonly Patch[];
  readonly resynchronize?: boolean;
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
  executeStep(step: HostStepCommand): Promise<unknown>;
  executeTransaction?(steps: readonly HostStepCommand[]): Promise<unknown>;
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
    this.fullSync(false);
    if (options?.autoAttach ?? true) {
      this.attach();
    }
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

  async setBlockField(
    componentId: string,
    field: string,
    key: string | null,
    value: CborValue | null,
  ): Promise<void> {
    const stepBytes = encodeHostStep({
      kind: "setField",
      componentIdHex: normalizeArcaHexId(componentId),
      field,
      key,
      value: value !== null ? { kind: "set", value } : { kind: "clear" },
    });
    this.store.transactHostCommand(true, stepBytes);
  }

  async replaceTextUtf16Range(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
  ): Promise<void> {
    this.store.replaceUtf16Range(
      normalizeArcaHexId(textId),
      startUtf16,
      deleteLenUtf16,
      insertedText,
    );
  }

  async undo(): Promise<void> {
    this.store.undoSession();
  }

  async redo(): Promise<void> {
    this.store.redoSession();
  }

  async closeUndoGroup(): Promise<void> {
    this.store.closeUndoGroup();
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
  private unsubPatches: (() => void) | null = null;
  private unsubState: (() => void) | null = null;
  private lastStatus: string;
  private hydrateGeneration = 0;
  private workQueue: Promise<void> = Promise.resolve();
  private attached = false;
  private disposed = false;

  constructor(
    store: ArcaThinStoreLike,
    options?: ArcaThinBlockDataSourceOptions,
  ) {
    this.store = store;
    this.canEditInline = options?.canEditInline ?? true;
    this.autoHydrateOnConnect = options?.autoHydrateOnConnect ?? true;
    this.lastStatus = store.getSnapshot().status;
    if (options?.autoAttach ?? true) {
      this.attach({ hydrateIfConnected: false });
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
    this.lastStatus = this.store.getSnapshot().status;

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
      const nextStatus = this.store.getSnapshot().status;
      const becameConnected =
        this.lastStatus !== "connected" && nextStatus === "connected";
      this.lastStatus = nextStatus;
      if (this.autoHydrateOnConnect && becameConnected) {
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

  async setBlockField(
    componentId: string,
    field: string,
    key: string | null,
    value: CborValue | null,
  ): Promise<void> {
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
  }

  async replaceTextUtf16Range(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
  ): Promise<void> {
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
  }

  async undo(): Promise<void> {
    await this.store.undo();
  }

  async redo(): Promise<void> {
    await this.store.redo();
  }

  async closeUndoGroup(): Promise<void> {
    await this.store.closeUndoGroup();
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

export class ArcaInMemoryBlockDataSource implements ArcaBlockDataSource {
  public readonly canEditInline: boolean;
  private readonly cache = new GranularBlockCache();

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

  canUndo(): boolean {
    return false;
  }

  canRedo(): boolean {
    return false;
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
    const start = Math.max(0, Math.min(startUtf16, existing.visibleText.length));
    const end = Math.max(
      start,
      Math.min(start + deleteLenUtf16, existing.visibleText.length),
    );
    const nextVisible =
      existing.visibleText.slice(0, start) +
      insertedText +
      existing.visibleText.slice(end);
    this.upsertText(
      Object.freeze({
        ...existing,
        visibleText: nextVisible,
      }),
    );
  }

  async undo(): Promise<void> {}
  async redo(): Promise<void> {}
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
