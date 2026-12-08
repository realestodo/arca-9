import {
  Cbor,
  createArcaError,
  type BlockRef,
  type CborValue,
  type CreatedIdentity,
  type HostStepCommand,
  type InlineKind,
  type MarkBoundaryMode,
  type PlacementTarget,
  type RegistryKey,
} from "@arca9/collab/client";

import {
  blockTypeIdForSpec,
  buildRichTextCopySteps,
  clampArcaColumnGroupCount,
  computeMoveByDeltaNeighbors,
  countUnicodeScalars,
  defaultArcaMarkBoundaryMode,
  inheritedSplitFields,
  initialFieldsForBlockSpec,
  insertIdAtBlockRef,
  isArcaMarkActiveAcrossRange,
  isTableRowHeader,
  markKeysCapturingInsertion,
  normalizeArcaMarkCborValue,
  normalizeArcaMarkKey,
  planColumnCollapseAfterRemoval,
  resolveArcaPlacement,
  resolveBlockSpecDefinition,
  samePlacementTarget,
  textPolicyForBlockType,
  withCellAttributeHeader,
  type ArcaApplyBlockShortcutOptions,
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
  type ArcaTextTriggerRange,
  type ArcaTextTriggerReplaceMode,
  type ResolvedArcaPlacement,
} from "./editor_commands";
import { spliceInMemoryText } from "./in_memory_ops";
import {
  buildArcaDuplicatePostSteps,
  planBlockDuplicate,
  type ArcaDuplicateCreated,
} from "./duplicate_plan";
import {
  getBlockSlotChildren,
  normalizeArcaHexId,
  readBlockIntField,
  readBlockMapField,
  readBlockPrimaryOwnedTextId,
  readBlockStringField,
  type ArcaBlockNodeSnapshot,
  type ArcaTextNodeSnapshot,
} from "./types";
import type { ArcaDocumentRangeReplacement } from "./clipboard_serializer";
import {
  ARCA_DOCUMENT_RANGE_NOOP,
  buildDocumentRangeScript,
  type ArcaDocumentRangeResult,
} from "./document_range_script";
import {
  markableTextSlices,
  type ArcaDocumentRange,
  type ArcaDocumentRangeDecisions,
  type ArcaDocumentRangeMarkRequest,
  type ArcaDocumentTreeReader,
} from "./document_selection";
import {
  createArcaListId,
  isArcaTextMergeTarget,
  resolveNumberedListIdForNewItem,
} from "./editor_commands";
import { resolveContainerExitContext } from "./editor_commands";

/** FIFO async/sync serialization queue shared by all mutations on a data source. */
export type ArcaSerialQueue = <T>(fn: () => Promise<T> | T) => Promise<T>;

/**
 * Creates a FIFO mutation queue with a zero-microtask synchronous fast path when idle,
 * while strictly serializing any mutation that arrives while an async transaction or
 * thin-client undo group is in flight.
 */
export function createArcaSerialQueue(): ArcaSerialQueue {
  let tail: Promise<void> = Promise.resolve();
  let activeCount = 0;

  return function enqueueOp<T>(fn: () => Promise<T> | T): Promise<T> {
    if (activeCount === 0) {
      activeCount = 1;
      let result: Promise<T> | T;
      try {
        result = fn();
      } catch (err) {
        activeCount -= 1;
        return Promise.reject(err);
      }
      if (
        result !== null &&
        (typeof result === "object" || typeof result === "function") &&
        typeof (result as PromiseLike<T>).then === "function"
      ) {
        const p = Promise.resolve(result);
        const done = p.then(
          () => {
            activeCount -= 1;
          },
          () => {
            activeCount -= 1;
          },
        );
        tail = done;
        return p;
      }
      activeCount -= 1;
      return Promise.resolve(result);
    }

    activeCount += 1;
    const p = tail.then(
      () => fn(),
      () => fn(),
    );
    const done = p.then(
      () => {
        activeCount -= 1;
      },
      () => {
        activeCount -= 1;
      },
    );
    tail = done;
    return p;
  };
}

export interface ArcaAtomicTxSession {
  step(cmd: HostStepCommand): Promise<readonly CreatedIdentity[]>;
  steps(cmds: readonly HostStepCommand[]): Promise<readonly CreatedIdentity[]>;
}

export interface ArcaHostOpsBackend {
  getRootChildren(): readonly string[];
  getBlock(blockId: string): ArcaBlockNodeSnapshot | null;
  getSlotChildren(parentId: string, slot: string): readonly string[];
  getText(textId: string): ArcaTextNodeSnapshot | null;
  getRegistryKeys(): Promise<readonly RegistryKey[]>;
  runAtomic<T>(fn: (tx: ArcaAtomicTxSession) => Promise<T>): Promise<T>;
  enqueueOp?: ArcaSerialQueue;
  afterMutate?(): Promise<void>;
}

function utf16ToScalar(text: string, utf16Offset: number): number {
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

function formatColumnWidthPercent(count: number, explicit?: string): string {
  if (explicit && explicit.trim().length > 0) {
    const trimmed = explicit.trim();
    return trimmed.endsWith("%") ? trimmed : `${trimmed}%`;
  }
  const raw = (100 / Math.max(1, count)).toFixed(2).replace(/\.?0+$/, "");
  return `${raw}%`;
}

function getChildrenForTarget(
  backend: ArcaHostOpsBackend,
  target: PlacementTarget,
): readonly string[] {
  return target.kind === "scopeRoot"
    ? backend.getRootChildren()
    : backend.getSlotChildren(target.parentIdHex, target.slot);
}

function readPreviousSibling(
  backend: ArcaHostOpsBackend,
  block: ArcaBlockNodeSnapshot,
): ArcaBlockNodeSnapshot | null {
  if (block.lifecycle.state !== "attached") {
    return null;
  }
  const siblingIds = getChildrenForTarget(backend, block.lifecycle.target).map(
    normalizeArcaHexId,
  );
  const position = siblingIds.indexOf(normalizeArcaHexId(block.id));
  const previousId = position > 0 ? siblingIds[position - 1] : undefined;
  return previousId !== undefined ? backend.getBlock(previousId) : null;
}

function requireCreatedComponent(
  created: readonly CreatedIdentity[],
  label: string,
): { readonly componentId: string; readonly textId: string | null } {
  const comp = created.find((c) => c.kind === "component");
  if (!comp) {
    throw createArcaError("Structural", `Failed to create ${label} component`);
  }
  const text = created.find((c) => c.kind === "text");
  return {
    componentId: normalizeArcaHexId(comp.idHex),
    textId: text ? normalizeArcaHexId(text.idHex) : null,
  };
}

function findFirstOwnedTextInSubtree(
  backend: ArcaHostOpsBackend,
  blockId: string,
): { readonly blockId: string; readonly textId: string } | null {
  const visited = new Set<string>();
  const queue: string[] = [normalizeArcaHexId(blockId)];
  while (queue.length > 0) {
    const cid = queue.shift()!;
    if (visited.has(cid)) continue;
    visited.add(cid);
    const block = backend.getBlock(cid);
    if (!block) continue;
    const directText = readBlockPrimaryOwnedTextId(block);
    if (directText) {
      return { blockId: cid, textId: directText };
    }
    for (const children of block.slots.values()) {
      for (const childId of children) {
        if (!visited.has(childId)) {
          queue.push(childId);
        }
      }
    }
  }
  return null;
}

async function createBlockInTx(
  tx: ArcaAtomicTxSession,
  keys: readonly RegistryKey[],
  spec: ArcaBlockCreateSpec,
  placement: ResolvedArcaPlacement,
  copyFromText?: ArcaTextNodeSnapshot | null,
): Promise<ArcaCreatedBlockResult> {
  const typeId = blockTypeIdForSpec(spec);
  const schemaVersion = spec.kind === "custom" ? (spec.schemaVersion ?? 1) : 1;
  const explicitHash = spec.kind === "custom" ? spec.definitionHashHex : undefined;

  if (
    spec.kind === "blockquote" ||
    spec.kind === "callout" ||
    spec.kind === "footnote-definition"
  ) {
    const containerDef = resolveBlockSpecDefinition(keys, typeId, schemaVersion);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);
    const containerCreated = await tx.step({
      kind: "createComponent",
      definition: containerDef,
      initialFields: initialFieldsForBlockSpec(spec),
      references: [],
    });
    const { componentId: containerId } = requireCreatedComponent(
      containerCreated,
      typeId,
    );
    const paraCreated = await tx.step({
      kind: "createComponent",
      definition: paraDef,
      initialFields: [],
      references: [],
    });
    const { componentId: childId, textId: childTextId } = requireCreatedComponent(
      paraCreated,
      "core.paragraph",
    );

    const postSteps: HostStepCommand[] = [
      {
        kind: "attachComponent",
        componentIdHex: containerId,
        target: placement.target,
        before: placement.before,
        after: placement.after,
      },
      {
        kind: "attachComponent",
        componentIdHex: childId,
        target: { kind: "slot", parentIdHex: containerId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      },
    ];
    if (childTextId) {
      if (copyFromText && copyFromText.visibleText.length > 0) {
        postSteps.push(
          ...buildRichTextCopySteps(
            copyFromText,
            0,
            countUnicodeScalars(copyFromText.visibleText),
            childTextId,
            0,
            "rich",
          ),
        );
      } else if (spec.text && spec.text.length > 0) {
        postSteps.push({
          kind: "insertText",
          textIdHex: childTextId,
          scalarIndex: 0,
          text: spec.text,
        });
      }
    }
    await tx.steps(postSteps);
    return Object.freeze({
      blockId: containerId,
      textId: childTextId,
      childBlockIds: Object.freeze([childId]),
    });
  }

  if (spec.kind === "details") {
    const detailsDef = resolveBlockSpecDefinition(keys, "core.details", 1);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);
    const { componentId: detailsId } = requireCreatedComponent(
      await tx.step({
        kind: "createComponent",
        definition: detailsDef,
        initialFields: [],
        references: [],
      }),
      "core.details",
    );
    const { componentId: summaryId, textId: summaryTextId } =
      requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: paraDef,
          initialFields: [],
          references: [],
        }),
        "core.paragraph",
      );
    const { componentId: contentId, textId: contentTextId } =
      requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: paraDef,
          initialFields: [],
          references: [],
        }),
        "core.paragraph",
      );

    const postSteps: HostStepCommand[] = [
      {
        kind: "attachComponent",
        componentIdHex: detailsId,
        target: placement.target,
        before: placement.before,
        after: placement.after,
      },
      {
        kind: "attachComponent",
        componentIdHex: summaryId,
        target: { kind: "slot", parentIdHex: detailsId, slot: "summary" },
        before: { kind: "start" },
        after: { kind: "end" },
      },
      {
        kind: "attachComponent",
        componentIdHex: contentId,
        target: { kind: "slot", parentIdHex: detailsId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      },
    ];
    if (summaryTextId) {
      if (copyFromText && copyFromText.visibleText.length > 0) {
        postSteps.push(
          ...buildRichTextCopySteps(
            copyFromText,
            0,
            countUnicodeScalars(copyFromText.visibleText),
            summaryTextId,
            0,
            "rich",
          ),
        );
      } else if (spec.summaryText && spec.summaryText.length > 0) {
        postSteps.push({
          kind: "insertText",
          textIdHex: summaryTextId,
          scalarIndex: 0,
          text: spec.summaryText,
        });
      }
    }
    if (contentTextId && spec.contentText && spec.contentText.length > 0) {
      postSteps.push({
        kind: "insertText",
        textIdHex: contentTextId,
        scalarIndex: 0,
        text: spec.contentText,
      });
    }
    await tx.steps(postSteps);
    return Object.freeze({
      blockId: detailsId,
      textId: summaryTextId,
      secondaryTextId: contentTextId,
      childBlockIds: Object.freeze([summaryId, contentId]),
    });
  }

  if (spec.kind === "column-group") {
    const count = clampArcaColumnGroupCount(spec.columnCount);
    const groupDef = resolveBlockSpecDefinition(keys, "core.column-group", 1);
    const colDef = resolveBlockSpecDefinition(keys, "core.column", 1);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);

    const { componentId: groupId } = requireCreatedComponent(
      await tx.step({
        kind: "createComponent",
        definition: groupDef,
        initialFields: [],
        references: [],
      }),
      "core.column-group",
    );

    const colIds: string[] = [];
    const paraPairs: Array<{ colId: string; paraId: string; textId: string | null }> = [];
    for (let i = 0; i < count; i += 1) {
      const widthStr = formatColumnWidthPercent(count, spec.widths?.[i]);
      const { componentId: colId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: colDef,
          initialFields: [["width", Cbor.text(widthStr)]],
          references: [],
        }),
        "core.column",
      );
      const { componentId: paraId, textId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: paraDef,
          initialFields: [],
          references: [],
        }),
        "core.paragraph",
      );
      colIds.push(colId);
      paraPairs.push({ colId, paraId, textId });
    }

    const postSteps: HostStepCommand[] = [
      {
        kind: "attachComponent",
        componentIdHex: groupId,
        target: placement.target,
        before: placement.before,
        after: placement.after,
      },
    ];
    let prevCol: BlockRef = { kind: "start" };
    for (const pair of paraPairs) {
      postSteps.push({
        kind: "attachComponent",
        componentIdHex: pair.colId,
        target: { kind: "slot", parentIdHex: groupId, slot: "columns" },
        before: prevCol,
        after: { kind: "end" },
      });
      postSteps.push({
        kind: "attachComponent",
        componentIdHex: pair.paraId,
        target: { kind: "slot", parentIdHex: pair.colId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      });
      prevCol = { kind: "component", componentIdHex: pair.colId };
    }
    const firstTextId = paraPairs[0]?.textId ?? null;
    if (firstTextId && copyFromText && copyFromText.visibleText.length > 0) {
      postSteps.push(
        ...buildRichTextCopySteps(
          copyFromText,
          0,
          countUnicodeScalars(copyFromText.visibleText),
          firstTextId,
          0,
          "rich",
        ),
      );
    }
    await tx.steps(postSteps);
    return Object.freeze({
      blockId: groupId,
      textId: firstTextId,
      childBlockIds: Object.freeze(colIds),
    });
  }

  if (spec.kind === "table") {
    const rowCount = Math.max(1, Math.min(50, Math.trunc(spec.rows ?? 2)));
    const colCount = Math.max(1, Math.min(12, Math.trunc(spec.columns ?? 3)));
    const headerRow = spec.headerRow ?? true;

    const tableDef = resolveBlockSpecDefinition(keys, "core.table", 1);
    const colDef = resolveBlockSpecDefinition(keys, "core.table-column", 1);
    const rowDef = resolveBlockSpecDefinition(keys, "core.table-row", 1);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);

    const { componentId: tableId } = requireCreatedComponent(
      await tx.step({
        kind: "createComponent",
        definition: tableDef,
        initialFields: [],
        references: [],
      }),
      "core.table",
    );

    const colIds: string[] = [];
    for (let c = 0; c < colCount; c += 1) {
      const { componentId: colId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: colDef,
          initialFields: [],
          references: [],
        }),
        "core.table-column",
      );
      colIds.push(colId);
    }

    const rowEntries: Array<{
      rowId: string;
      cells: Array<{ colId: string; paraId: string; textId: string | null }>;
    }> = [];
    for (let r = 0; r < rowCount; r += 1) {
      const { componentId: rowId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: rowDef,
          initialFields: [],
          references: [],
        }),
        "core.table-row",
      );
      const cells: Array<{ colId: string; paraId: string; textId: string | null }> = [];
      for (const colId of colIds) {
        const { componentId: paraId, textId } = requireCreatedComponent(
          await tx.step({
            kind: "createComponent",
            definition: paraDef,
            initialFields: [],
            references: [],
          }),
          "core.paragraph",
        );
        cells.push({ colId, paraId, textId });
      }
      rowEntries.push({ rowId, cells });
    }

    const postSteps: HostStepCommand[] = [
      {
        kind: "attachComponent",
        componentIdHex: tableId,
        target: placement.target,
        before: placement.before,
        after: placement.after,
      },
    ];
    let prevCol: BlockRef = { kind: "start" };
    for (const colId of colIds) {
      postSteps.push({
        kind: "attachComponent",
        componentIdHex: colId,
        target: { kind: "slot", parentIdHex: tableId, slot: "columns" },
        before: prevCol,
        after: { kind: "end" },
      });
      prevCol = { kind: "component", componentIdHex: colId };
    }
    let prevRow: BlockRef = { kind: "start" };
    for (let r = 0; r < rowEntries.length; r += 1) {
      const entry = rowEntries[r]!;
      postSteps.push({
        kind: "attachComponent",
        componentIdHex: entry.rowId,
        target: { kind: "slot", parentIdHex: tableId, slot: "rows" },
        before: prevRow,
        after: { kind: "end" },
      });
      for (const cell of entry.cells) {
        postSteps.push({
          kind: "attachComponent",
          componentIdHex: cell.paraId,
          target: {
            kind: "slot",
            parentIdHex: entry.rowId,
            slot: `cell:${cell.colId}`,
          },
          before: { kind: "start" },
          after: { kind: "end" },
        });
        if (r === 0 && headerRow) {
          postSteps.push({
            kind: "setField",
            componentIdHex: entry.rowId,
            field: "cell_attributes",
            key: cell.colId,
            value: {
              kind: "set",
              value: Cbor.map([[Cbor.text("header"), Cbor.bool(true)]]),
            },
          });
        }
      }
      prevRow = { kind: "component", componentIdHex: entry.rowId };
    }

    const firstCellTextId = rowEntries[0]?.cells[0]?.textId ?? null;
    if (firstCellTextId && copyFromText && copyFromText.visibleText.length > 0) {
      postSteps.push(
        ...buildRichTextCopySteps(
          copyFromText,
          0,
          countUnicodeScalars(copyFromText.visibleText),
          firstCellTextId,
          0,
          "rich",
        ),
      );
    }
    await tx.steps(postSteps);
    return Object.freeze({
      blockId: tableId,
      textId: firstCellTextId,
      childBlockIds: Object.freeze(rowEntries.map((r) => r.rowId)),
    });
  }

  // Leaf or generic/custom component
  const def = resolveBlockSpecDefinition(keys, typeId, schemaVersion, explicitHash);
  const references = spec.kind === "custom" ? (spec.references ?? []) : [];
  const created = await tx.step({
    kind: "createComponent",
    definition: def,
    initialFields: initialFieldsForBlockSpec(spec),
    references,
  });
  const { componentId, textId } = requireCreatedComponent(created, typeId);

  const postSteps: HostStepCommand[] = [
    {
      kind: "attachComponent",
      componentIdHex: componentId,
      target: placement.target,
      before: placement.before,
      after: placement.after,
    },
  ];
  if (textId) {
    if (copyFromText && copyFromText.visibleText.length > 0) {
      postSteps.push(
        ...buildRichTextCopySteps(
          copyFromText,
          0,
          countUnicodeScalars(copyFromText.visibleText),
          textId,
          0,
          textPolicyForBlockType(typeId),
        ),
      );
    } else {
      let initialText = "";
      if (
        spec.kind === "paragraph" ||
        spec.kind === "heading" ||
        spec.kind === "bulleted-list" ||
        spec.kind === "numbered-list" ||
        spec.kind === "task-list"
      ) {
        initialText = spec.text ?? "";
      } else if (spec.kind === "code-block") {
        initialText = spec.code ?? "";
      } else if (spec.kind === "equation") {
        initialText = spec.tex ?? "";
      } else if (
        spec.kind === "image" ||
        spec.kind === "video" ||
        spec.kind === "audio" ||
        spec.kind === "file" ||
        spec.kind === "media-embed"
      ) {
        initialText = spec.caption ?? "";
      } else if (spec.kind === "custom") {
        initialText = spec.initialText ?? "";
      }
      if (initialText.length > 0) {
        postSteps.push({
          kind: "insertText",
          textIdHex: textId,
          scalarIndex: 0,
          text: initialText,
        });
      }
    }
  }
  await tx.steps(postSteps);
  return Object.freeze({
    blockId: componentId,
    textId,
  });
}

/** Shared host-command implementation of all E2 atomic rich-text & block primitives. */
export function createHostBackedBlockOps(backend: ArcaHostOpsBackend) {
  const after = async () => {
    await backend.afterMutate?.();
  };

  async function setTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    if (endScalar <= startScalar) {
      return;
    }
    const tid = normalizeArcaHexId(textId);
    const canonicalKey = normalizeArcaMarkKey(key);
    const cborVal = normalizeArcaMarkCborValue(canonicalKey, value);
    const mode = boundaryMode ?? defaultArcaMarkBoundaryMode(canonicalKey);
    await backend.runAtomic(async (tx) => {
      await tx.step({
        kind: "setMark",
        textIdHex: tid,
        startScalar,
        endScalar,
        key: canonicalKey,
        value: cborVal,
        boundaryMode: mode,
      });
    });
    await after();
  }

  async function clearTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    if (endScalar <= startScalar) {
      return;
    }
    const tid = normalizeArcaHexId(textId);
    const canonicalKey = normalizeArcaMarkKey(key);
    const mode = boundaryMode ?? defaultArcaMarkBoundaryMode(canonicalKey);
    await backend.runAtomic(async (tx) => {
      await tx.step({
        kind: "clearMark",
        textIdHex: tid,
        startScalar,
        endScalar,
        key: canonicalKey,
        boundaryMode: mode,
      });
    });
    await after();
  }

  async function toggleTextMark(
    textId: string,
    startScalar: number,
    endScalar: number,
    key: string,
    value?: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean> {
    if (endScalar <= startScalar) {
      return false;
    }
    const tid = normalizeArcaHexId(textId);
    const snap = backend.getText(tid);
    const active = snap
      ? isArcaMarkActiveAcrossRange(snap.marks, startScalar, endScalar, key)
      : false;
    if (active) {
      await clearTextMark(tid, startScalar, endScalar, key, boundaryMode);
      return false;
    }
    await setTextMark(
      tid,
      startScalar,
      endScalar,
      key,
      value ?? Cbor.bool(true),
      boundaryMode,
    );
    return true;
  }

  async function insertTextInline(
    textId: string,
    scalarIndex: number,
    inlineKind: InlineKind,
    value: CborValue,
    replaceEndScalar?: number,
    trailingText?: string,
  ): Promise<void> {
    const tid = normalizeArcaHexId(textId);
    const steps: HostStepCommand[] = [];
    if (replaceEndScalar !== undefined && replaceEndScalar > scalarIndex) {
      steps.push({
        kind: "deleteText",
        textIdHex: tid,
        startScalar: scalarIndex,
        endScalar: replaceEndScalar,
      });
    }
    steps.push({
      kind: "insertInline",
      textIdHex: tid,
      scalarIndex,
      inlineKind,
      value,
    });
    if (trailingText !== undefined && trailingText.length > 0) {
      steps.push({
        kind: "insertText",
        textIdHex: tid,
        scalarIndex: scalarIndex + 1,
        text: trailingText,
      });
    }
    await backend.runAtomic(async (tx) => {
      await tx.steps(steps);
    });
    await after();
  }

  async function replaceTextUtf16RangeWithMarks(
    textId: string,
    startUtf16: number,
    deleteLenUtf16: number,
    insertedText: string,
    markOps: readonly ArcaPendingMarkOp[],
  ): Promise<void> {
    const tid = normalizeArcaHexId(textId);
    const current = backend.getText(tid)?.visibleText ?? "";
    const startScalar = utf16ToScalar(current, startUtf16);
    const endScalar = utf16ToScalar(current, startUtf16 + deleteLenUtf16);
    const insertedScalars = countUnicodeScalars(insertedText);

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
      for (const op of markOps) {
        const relStart = Math.max(0, Math.min(insertedScalars, op.startOffsetScalar ?? 0));
        const relEnd = Math.max(
          relStart,
          Math.min(insertedScalars, op.endOffsetScalar ?? insertedScalars),
        );
        if (relEnd <= relStart) {
          continue;
        }
        const canonicalKey = normalizeArcaMarkKey(op.key);
        const mode = op.boundaryMode ?? defaultArcaMarkBoundaryMode(canonicalKey);
        if (op.value === null) {
          steps.push({
            kind: "clearMark",
            textIdHex: tid,
            startScalar: startScalar + relStart,
            endScalar: startScalar + relEnd,
            key: canonicalKey,
            boundaryMode: mode,
          });
        } else {
          steps.push({
            kind: "setMark",
            textIdHex: tid,
            startScalar: startScalar + relStart,
            endScalar: startScalar + relEnd,
            key: canonicalKey,
            value: normalizeArcaMarkCborValue(canonicalKey, op.value),
            boundaryMode: mode,
          });
        }
      }
    }
    if (steps.length === 0) {
      return;
    }
    await backend.runAtomic(async (tx) => {
      await tx.steps(steps);
    });
    await after();
  }

  async function createBlock(
    spec: ArcaBlockCreateSpec,
    placement?: ArcaBlockPlacement,
  ): Promise<ArcaCreatedBlockResult> {
    const keys = await backend.getRegistryKeys();
    const resolved = resolveArcaPlacement(
      placement,
      (id) => backend.getBlock(id),
      (target) => getChildrenForTarget(backend, target),
    );
    const result = await backend.runAtomic((tx) =>
      createBlockInTx(tx, keys, spec, resolved, null),
    );
    await after();
    return result;
  }

  async function splitBlock(
    blockId: string,
    splitUtf16Offset: number,
    options?: ArcaSplitBlockOptions,
  ): Promise<ArcaSplitBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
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
    const textSnap = textId ? backend.getText(textId) : null;
    const visible = textSnap?.visibleText ?? "";
    const clampedUtf16 = Math.max(0, Math.min(visible.length, Math.trunc(splitUtf16Offset)));

    // (a) Code block / equation: Enter inserts newline unless exitCodeBlock is requested
    if (block.typeId === "core.code-block" || block.typeId === "core.equation") {
      if (!options?.exitCodeBlock && textId) {
        const scalarIdx = utf16ToScalar(visible, clampedUtf16);
        await backend.runAtomic(async (tx) => {
          await tx.step({
            kind: "insertText",
            textIdHex: textId,
            scalarIndex: scalarIdx,
            text: "\n",
          });
        });
        await after();
        return Object.freeze({
          newBlockId: null,
          newTextId: null,
          focusBlockId: bid,
          focusTextId: textId,
          focusUtf16Offset: clampedUtf16 + 1,
          action: "newline",
        });
      }
      const created = await createBlock({ kind: "paragraph" }, { afterBlockId: bid });
      return Object.freeze({
        newBlockId: created.blockId,
        newTextId: created.textId,
        focusBlockId: created.blockId,
        focusTextId: created.textId,
        focusUtf16Offset: 0,
        action: "split",
      });
    }

    // (b) Empty list item -> outdent if indent > 0, else exit list
    const listType = readBlockStringField(block, "list_type");
    const indent = readBlockIntField(block, "indent") ?? 0;
    if (visible.length === 0 && listType !== null) {
      if (indent > 0) {
        const nextIndent = indent - 1;
        await backend.runAtomic(async (tx) => {
          await tx.step({
            kind: "setField",
            componentIdHex: bid,
            field: "indent",
            key: null,
            value:
              nextIndent > 0
                ? { kind: "set", value: Cbor.int(nextIndent) }
                : { kind: "clear" },
          });
        });
        await after();
        return Object.freeze({
          newBlockId: null,
          newTextId: null,
          focusBlockId: bid,
          focusTextId: textId,
          focusUtf16Offset: 0,
          action: "outdent",
        });
      }
      const clearSteps: HostStepCommand[] = [
        { kind: "setField", componentIdHex: bid, field: "list_type", key: null, value: { kind: "clear" } },
      ];
      for (const f of ["checked", "list_id", "list_style"] as const) {
        const fv = block.fields.get(f);
        if (fv && fv.kind === "value" && fv.isSet) {
          clearSteps.push({
            kind: "setField",
            componentIdHex: bid,
            field: f,
            key: null,
            value: { kind: "clear" },
          });
        }
      }
      await backend.runAtomic(async (tx) => {
        await tx.steps(clearSteps);
      });
      await after();
      return Object.freeze({
        newBlockId: null,
        newTextId: null,
        focusBlockId: bid,
        focusTextId: textId,
        focusUtf16Offset: 0,
        action: "exit-list",
      });
    }

    // (c0) Offset 0 of a non-empty heading -> empty paragraph BEFORE it; the heading keeps its id, level and text
    if (block.typeId === "core.heading" && clampedUtf16 === 0 && visible.length > 0) {
      const above = await createBlock({ kind: "paragraph" }, { beforeBlockId: bid });
      return Object.freeze({
        newBlockId: above.blockId,
        newTextId: above.textId,
        focusBlockId: bid,
        focusTextId: textId,
        focusUtf16Offset: 0,
        action: "paragraph-before-heading",
      });
    }

    // (b2) Empty last paragraph of a blockquote / callout / details content slot -> exit the container
    const exitContext =
      visible.length === 0
        ? resolveContainerExitContext(
            block,
            (id) => backend.getBlock(id),
            (parentId, slot) => backend.getSlotChildren(parentId, slot),
          )
        : null;
    if (exitContext !== null) {
      const exitKeys = await backend.getRegistryKeys();
      const exitPlacement = resolveArcaPlacement(
        { afterBlockId: exitContext.containerId },
        (id) => backend.getBlock(id),
        (target) => getChildrenForTarget(backend, target),
      );
      const exitParaDef = resolveBlockSpecDefinition(exitKeys, "core.paragraph", 1);
      const exited = await backend.runAtomic(async (tx) => {
        const exitCreated = await tx.step({
          kind: "createComponent",
          definition: exitParaDef,
          initialFields: [],
          references: [],
        });
        const { componentId: exitBlockId, textId: exitTextId } = requireCreatedComponent(
          exitCreated,
          "core.paragraph",
        );
        const exitSteps: HostStepCommand[] = [
          {
            kind: "attachComponent",
            componentIdHex: exitBlockId,
            target: exitPlacement.target,
            before: exitPlacement.before,
            after: exitPlacement.after,
          },
        ];
        if (!exitContext.isSoleChild) {
          exitSteps.push({ kind: "tombstoneComponent", componentIdHex: bid });
        }
        await tx.steps(exitSteps);
        return { exitBlockId, exitTextId };
      });
      await after();
      return Object.freeze({
        newBlockId: exited.exitBlockId,
        newTextId: exited.exitTextId,
        focusBlockId: exited.exitBlockId,
        focusTextId: exited.exitTextId,
        focusUtf16Offset: 0,
        action: "exit-container",
      });
    }

    // (c) End of core.heading -> create fresh paragraph below
    if (block.typeId === "core.heading" && clampedUtf16 >= visible.length) {
      const created = await createBlock({ kind: "paragraph" }, { afterBlockId: bid });
      return Object.freeze({
        newBlockId: created.blockId,
        newTextId: created.textId,
        focusBlockId: created.blockId,
        focusTextId: created.textId,
        focusUtf16Offset: 0,
        action: "paragraph-after-heading",
      });
    }

    // (d) General split -> create sibling block, copy tail text + marks + inlines, delete tail
    const keys = await backend.getRegistryKeys();
    const resolved = resolveArcaPlacement(
      { afterBlockId: bid },
      (id) => backend.getBlock(id),
      (target) => getChildrenForTarget(backend, target),
    );
    const splitScalar = utf16ToScalar(visible, clampedUtf16);
    const totalScalars = countUnicodeScalars(visible);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);
    const inherited = inheritedSplitFields(block);

    const created = await backend.runAtomic(async (tx) => {
      const compRes = await tx.step({
        kind: "createComponent",
        definition: paraDef,
        initialFields: inherited,
        references: [],
      });
      const { componentId: newBlockId, textId: newTextId } = requireCreatedComponent(
        compRes,
        "core.paragraph",
      );
      const postSteps: HostStepCommand[] = [
        {
          kind: "attachComponent",
          componentIdHex: newBlockId,
          target: resolved.target,
          before: resolved.before,
          after: resolved.after,
        },
      ];
      if (textId && textSnap && newTextId && splitScalar < totalScalars) {
        postSteps.push(
          ...buildRichTextCopySteps(
            textSnap,
            splitScalar,
            totalScalars,
            newTextId,
            0,
            "rich",
          ),
        );
        postSteps.push({
          kind: "deleteText",
          textIdHex: textId,
          startScalar: splitScalar,
          endScalar: totalScalars,
        });
      }
      await tx.steps(postSteps);
      return { newBlockId, newTextId };
    });
    await after();
    return Object.freeze({
      newBlockId: created.newBlockId,
      newTextId: created.newTextId,
      focusBlockId: created.newBlockId,
      focusTextId: created.newTextId,
      focusUtf16Offset: 0,
      action: "split",
    });
  }

  function buildInPlaceConvertSteps(
    bid: string,
    block: ArcaBlockNodeSnapshot,
    targetSpec: ArcaBlockCreateSpec,
  ): HostStepCommand[] {
    const targetTypeId = blockTypeIdForSpec(targetSpec);
    const steps: HostStepCommand[] = [];
    if (targetTypeId === "core.paragraph") {
      let nextListType: string | null = null;
      let nextChecked: boolean | null = null;
      if (targetSpec.kind === "bulleted-list") {
        nextListType = "bulleted";
      } else if (targetSpec.kind === "numbered-list") {
        nextListType = "numbered";
      } else if (targetSpec.kind === "task-list") {
        nextListType = "task";
        nextChecked = targetSpec.checked ?? false;
      } else if (targetSpec.kind === "paragraph") {
        nextListType = targetSpec.listType ?? null;
        nextChecked = nextListType === "task" ? (targetSpec.checked ?? false) : null;
      }
      steps.push({
        kind: "setField",
        componentIdHex: bid,
        field: "list_type",
        key: null,
        value: nextListType ? { kind: "set", value: Cbor.text(nextListType) } : { kind: "clear" },
      });
      if (nextChecked !== null) {
        steps.push({
          kind: "setField",
          componentIdHex: bid,
          field: "checked",
          key: null,
          value: { kind: "set", value: Cbor.bool(nextChecked) },
        });
      } else {
        const curChecked = block.fields.get("checked");
        if (curChecked && curChecked.kind === "value" && curChecked.isSet) {
          steps.push({
            kind: "setField",
            componentIdHex: bid,
            field: "checked",
            key: null,
            value: { kind: "clear" },
          });
        }
      }
      if (
        (targetSpec.kind === "paragraph" ||
          targetSpec.kind === "bulleted-list" ||
          targetSpec.kind === "numbered-list" ||
          targetSpec.kind === "task-list") &&
        targetSpec.indent !== undefined
      ) {
        const clamped = Math.max(0, Math.min(8, Math.trunc(targetSpec.indent)));
        steps.push({
          kind: "setField",
          componentIdHex: bid,
          field: "indent",
          key: null,
          value: clamped > 0 ? { kind: "set", value: Cbor.int(clamped) } : { kind: "clear" },
        });
      }
      if (
        nextListType === "numbered" &&
        readBlockStringField(block, "list_type") !== "numbered"
      ) {
        const numberedListId = resolveNumberedListIdForNewItem({
          currentKind: readBlockStringField(block, "list_type"),
          indent:
            (targetSpec.kind === "paragraph" ||
              targetSpec.kind === "bulleted-list" ||
              targetSpec.kind === "numbered-list" ||
              targetSpec.kind === "task-list") &&
            targetSpec.indent !== undefined
              ? Math.max(0, Math.min(8, Math.trunc(targetSpec.indent)))
              : (readBlockIntField(block, "indent") ?? 0),
          explicitListId:
            targetSpec.kind === "paragraph" || targetSpec.kind === "numbered-list"
              ? targetSpec.listId
              : undefined,
          previousSibling: readPreviousSibling(backend, block),
          createListId: createArcaListId,
        });
        if (numberedListId !== undefined) {
          steps.push({
            kind: "setField",
            componentIdHex: bid,
            field: "list_id",
            key: null,
            value: { kind: "set", value: Cbor.text(numberedListId) },
          });
        }
      }
    } else if (targetTypeId === "core.heading" && targetSpec.kind === "heading") {
      steps.push({
        kind: "setField",
        componentIdHex: bid,
        field: "level",
        key: null,
        value: { kind: "set", value: Cbor.int(Math.min(6, Math.max(1, targetSpec.level))) },
      });
    } else if (targetTypeId === "core.callout" && targetSpec.kind === "callout") {
      if (targetSpec.icon !== undefined) {
        steps.push({
          kind: "setField",
          componentIdHex: bid,
          field: "icon",
          key: null,
          value: targetSpec.icon ? { kind: "set", value: Cbor.text(targetSpec.icon) } : { kind: "clear" },
        });
      }
      if (targetSpec.variant !== undefined) {
        steps.push({
          kind: "setField",
          componentIdHex: bid,
          field: "variant",
          key: null,
          value: targetSpec.variant ? { kind: "set", value: Cbor.text(targetSpec.variant) } : { kind: "clear" },
        });
      }
      if (targetSpec.backgroundColor !== undefined) {
        steps.push({
          kind: "setField",
          componentIdHex: bid,
          field: "background_color",
          key: null,
          value: targetSpec.backgroundColor
            ? { kind: "set", value: Cbor.text(targetSpec.backgroundColor) }
            : { kind: "clear" },
        });
      }
    } else if (targetTypeId === "core.code-block" && targetSpec.kind === "code-block") {
      if (targetSpec.language !== undefined) {
        steps.push({
          kind: "setField",
          componentIdHex: bid,
          field: "language",
          key: null,
          value: targetSpec.language ? { kind: "set", value: Cbor.text(targetSpec.language) } : { kind: "clear" },
        });
      }
    }
    return steps;
  }

  function resolveCrossTypeConvertSpec(
    block: ArcaBlockNodeSnapshot,
    targetSpec: ArcaBlockCreateSpec,
  ): ArcaBlockCreateSpec {
    if (
      targetSpec.kind === "numbered-list" ||
      (targetSpec.kind === "paragraph" && targetSpec.listType === "numbered")
    ) {
      const numberedListId = resolveNumberedListIdForNewItem({
        currentKind: readBlockStringField(block, "list_type"),
        indent:
          targetSpec.indent !== undefined
            ? Math.max(0, Math.min(8, Math.trunc(targetSpec.indent)))
            : 0,
        explicitListId: targetSpec.listId,
        previousSibling: readPreviousSibling(backend, block),
        createListId: createArcaListId,
      });
      if (numberedListId !== undefined) {
        return { ...targetSpec, listId: numberedListId };
      }
    }
    return targetSpec;
  }

  async function convertBlock(
    blockId: string,
    targetSpec: ArcaBlockCreateSpec,
  ): Promise<ArcaConvertBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      throw createArcaError("InvalidRange", `Block ${bid} is not attached`);
    }
    const targetTypeId = blockTypeIdForSpec(targetSpec);

    // In-place field update when staying on the same component type
    if (block.typeId === targetTypeId) {
      const steps = buildInPlaceConvertSteps(bid, block, targetSpec);
      if (steps.length > 0) {
        await backend.runAtomic(async (tx) => {
          await tx.steps(steps);
        });
        await after();
      }
      const existingText = findFirstOwnedTextInSubtree(backend, bid)?.textId ?? null;
      return Object.freeze({
        blockId: bid,
        textId: existingText,
        replaced: false,
      });
    }

    // Cross-type atomic replacement preserving text, marks, and inline atoms
    const sourceTextId =
      readBlockPrimaryOwnedTextId(block) ??
      findFirstOwnedTextInSubtree(backend, bid)?.textId ??
      null;
    const sourceTextSnap = sourceTextId ? backend.getText(sourceTextId) : null;
    const effectiveSpec = resolveCrossTypeConvertSpec(block, targetSpec);
    const keys = await backend.getRegistryKeys();
    const resolved = resolveArcaPlacement(
      { afterBlockId: bid },
      (id) => backend.getBlock(id),
      (target) => getChildrenForTarget(backend, target),
    );

    const created = await backend.runAtomic(async (tx) => {
      const res = await createBlockInTx(tx, keys, effectiveSpec, resolved, sourceTextSnap);
      await tx.step({ kind: "tombstoneComponent", componentIdHex: bid });
      return res;
    });
    await after();
    return Object.freeze({
      blockId: created.blockId,
      textId: created.textId,
      replaced: true,
    });
  }

  async function applyBlockShortcut(
    blockId: string,
    options: ArcaApplyBlockShortcutOptions,
  ): Promise<ArcaConvertBlockResult | ArcaCreatedBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      throw createArcaError("InvalidRange", `Block ${bid} is not attached`);
    }
    const sourceTextId =
      readBlockPrimaryOwnedTextId(block) ??
      findFirstOwnedTextInSubtree(backend, bid)?.textId ??
      null;
    const sourceTextSnap = sourceTextId ? backend.getText(sourceTextId) : null;
    const visible = sourceTextSnap?.visibleText ?? "";
    const prefixUtf16 = Math.max(0, Math.min(visible.length, Math.trunc(options.prefixLengthUtf16)));
    const prefixScalar = utf16ToScalar(visible, prefixUtf16);
    const targetTypeId = blockTypeIdForSpec(options.spec);

    // Same-type in-place prefix delete + field update in ONE atomic transaction
    if (!options.createTrailingParagraph && block.typeId === targetTypeId) {
      const steps: HostStepCommand[] = [];
      if (sourceTextId && prefixScalar > 0) {
        steps.push({
          kind: "deleteText",
          textIdHex: sourceTextId,
          startScalar: 0,
          endScalar: prefixScalar,
        });
      }
      steps.push(...buildInPlaceConvertSteps(bid, block, options.spec));
      if (steps.length > 0) {
        await backend.runAtomic(async (tx) => {
          await tx.steps(steps);
        });
        await after();
      }
      return Object.freeze({
        blockId: bid,
        textId: sourceTextId,
        replaced: false,
      });
    }

    const keys = await backend.getRegistryKeys();
    const resolved = resolveArcaPlacement(
      { afterBlockId: bid },
      (id) => backend.getBlock(id),
      (target) => getChildrenForTarget(backend, target),
    );
    const strippedText =
      sourceTextSnap !== null
        ? prefixScalar > 0
          ? spliceInMemoryText(sourceTextSnap, 0, prefixScalar, "")
          : sourceTextSnap
        : null;
    const effectiveSpec = resolveCrossTypeConvertSpec(block, options.spec);

    if (options.createTrailingParagraph) {
      if (block.typeId === targetTypeId) {
        const trailing = await backend.runAtomic(async (tx) => {
          const trailingRes = await createBlockInTx(
            tx,
            keys,
            { kind: "paragraph" },
            resolved,
            null,
          );
          const steps: HostStepCommand[] = [];
          if (sourceTextId && prefixScalar > 0) {
            steps.push({
              kind: "deleteText",
              textIdHex: sourceTextId,
              startScalar: 0,
              endScalar: prefixScalar,
            });
          }
          steps.push(...buildInPlaceConvertSteps(bid, block, options.spec));
          if (steps.length > 0) {
            await tx.steps(steps);
          }
          return trailingRes;
        });
        await after();
        return trailing;
      }

      const trailing = await backend.runAtomic(async (tx) => {
        const primary = await createBlockInTx(tx, keys, effectiveSpec, resolved, null);
        const trailingRes = await createBlockInTx(
          tx,
          keys,
          { kind: "paragraph" },
          {
            target: resolved.target,
            before: { kind: "component", componentIdHex: primary.blockId },
            after: resolved.after,
          },
          strippedText && strippedText.visibleText.length > 0 ? strippedText : null,
        );
        await tx.step({ kind: "tombstoneComponent", componentIdHex: bid });
        return trailingRes;
      });
      await after();
      return trailing;
    }

    const created = await backend.runAtomic(async (tx) => {
      const res = await createBlockInTx(
        tx,
        keys,
        effectiveSpec,
        resolved,
        strippedText && strippedText.visibleText.length > 0 ? strippedText : null,
      );
      await tx.step({ kind: "tombstoneComponent", componentIdHex: bid });
      return res;
    });
    await after();
    return Object.freeze({
      blockId: created.blockId,
      textId: created.textId,
      replaced: true,
    });
  }

  async function replaceTextTriggerWithBlock(
    blockId: string,
    textId: string,
    rangeUtf16: ArcaTextTriggerRange,
    spec: ArcaBlockCreateSpec,
    mode: ArcaTextTriggerReplaceMode,
  ): Promise<ArcaConvertBlockResult | ArcaCreatedBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const tid = normalizeArcaHexId(textId);
    const block = backend.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      throw createArcaError("InvalidRange", `Block ${bid} is not attached`);
    }
    const triggerTextSnap = backend.getText(tid);
    const visible = triggerTextSnap?.visibleText ?? "";
    const rStart = Math.max(0, Math.min(visible.length, Math.trunc(rangeUtf16.start)));
    const rEnd = Math.max(rStart, Math.min(visible.length, Math.trunc(rangeUtf16.end)));
    const startScalar = utf16ToScalar(visible, rStart);
    const endScalar = utf16ToScalar(visible, rEnd);

    if (mode === "createAfter") {
      const keys = await backend.getRegistryKeys();
      const resolved = resolveArcaPlacement(
        { afterBlockId: bid },
        (id) => backend.getBlock(id),
        (target) => getChildrenForTarget(backend, target),
      );
      const created = await backend.runAtomic(async (tx) => {
        const res = await createBlockInTx(tx, keys, spec, resolved, null);
        if (endScalar > startScalar) {
          await tx.step({
            kind: "deleteText",
            textIdHex: tid,
            startScalar,
            endScalar,
          });
        }
        return res;
      });
      await after();
      return created;
    }

    const targetTypeId = blockTypeIdForSpec(spec);
    if (block.typeId === targetTypeId) {
      const steps: HostStepCommand[] = [];
      if (endScalar > startScalar) {
        steps.push({
          kind: "deleteText",
          textIdHex: tid,
          startScalar,
          endScalar,
        });
      }
      steps.push(...buildInPlaceConvertSteps(bid, block, spec));
      if (steps.length > 0) {
        await backend.runAtomic(async (tx) => {
          await tx.steps(steps);
        });
        await after();
      }
      const existingText = findFirstOwnedTextInSubtree(backend, bid)?.textId ?? null;
      return Object.freeze({
        blockId: bid,
        textId: existingText,
        replaced: false,
      });
    }

    const sourceTextId =
      readBlockPrimaryOwnedTextId(block) ??
      findFirstOwnedTextInSubtree(backend, bid)?.textId ??
      null;
    const sourceTextSnap = sourceTextId ? backend.getText(sourceTextId) : null;
    const sameText = sourceTextId !== null && normalizeArcaHexId(sourceTextId) === tid;
    const strippedText =
      sourceTextSnap !== null
        ? sameText && endScalar > startScalar
          ? spliceInMemoryText(sourceTextSnap, startScalar, endScalar, "")
          : sourceTextSnap
        : null;
    const effectiveSpec = resolveCrossTypeConvertSpec(block, spec);
    const keys = await backend.getRegistryKeys();
    const resolved = resolveArcaPlacement(
      { afterBlockId: bid },
      (id) => backend.getBlock(id),
      (target) => getChildrenForTarget(backend, target),
    );
    const created = await backend.runAtomic(async (tx) => {
      const res = await createBlockInTx(
        tx,
        keys,
        effectiveSpec,
        resolved,
        strippedText && strippedText.visibleText.length > 0 ? strippedText : null,
      );
      if (!sameText && endScalar > startScalar) {
        await tx.step({
          kind: "deleteText",
          textIdHex: tid,
          startScalar,
          endScalar,
        });
      }
      await tx.step({ kind: "tombstoneComponent", componentIdHex: bid });
      return res;
    });
    await after();
    return Object.freeze({
      blockId: created.blockId,
      textId: created.textId,
      replaced: true,
    });
  }

  async function mergeWithPreviousBlock(blockId: string): Promise<ArcaMergeBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      return Object.freeze({
        targetBlockId: bid,
        targetTextId: null,
        joinUtf16Offset: 0,
        action: "noop",
      });
    }
    const curTextId = readBlockPrimaryOwnedTextId(block);

    // (a) indent > 0 -> outdent
    const indent = readBlockIntField(block, "indent") ?? 0;
    if (indent > 0) {
      const nextIndent = indent - 1;
      await backend.runAtomic(async (tx) => {
        await tx.step({
          kind: "setField",
          componentIdHex: bid,
          field: "indent",
          key: null,
          value:
            nextIndent > 0
              ? { kind: "set", value: Cbor.int(nextIndent) }
              : { kind: "clear" },
        });
      });
      await after();
      return Object.freeze({
        targetBlockId: bid,
        targetTextId: curTextId,
        joinUtf16Offset: 0,
        action: "outdent",
      });
    }

    // (b) list_type set -> clear list_type
    const listType = readBlockStringField(block, "list_type");
    if (listType !== null) {
      const clearSteps: HostStepCommand[] = [
        { kind: "setField", componentIdHex: bid, field: "list_type", key: null, value: { kind: "clear" } },
      ];
      for (const f of ["checked", "list_id", "list_style"] as const) {
        const fv = block.fields.get(f);
        if (fv && fv.kind === "value" && fv.isSet) {
          clearSteps.push({
            kind: "setField",
            componentIdHex: bid,
            field: f,
            key: null,
            value: { kind: "clear" },
          });
        }
      }
      await backend.runAtomic(async (tx) => {
        await tx.steps(clearSteps);
      });
      await after();
      return Object.freeze({
        targetBlockId: bid,
        targetTextId: curTextId,
        joinUtf16Offset: 0,
        action: "clear-list",
      });
    }

    // (c) core.heading -> convert to core.paragraph preserving text/marks/inlines
    if (block.typeId === "core.heading") {
      const converted = await convertBlock(bid, { kind: "paragraph" });
      return Object.freeze({
        targetBlockId: converted.blockId,
        targetTextId: converted.textId,
        joinUtf16Offset: 0,
        action: "convert-heading",
      });
    }

    // (d) Merge into previous sibling text block in the same container slot
    const siblings = getChildrenForTarget(backend, block.lifecycle.target).map(
      normalizeArcaHexId,
    );
    const idx = siblings.indexOf(bid);
    if (idx > 0 && curTextId) {
      const prevBlockId = siblings[idx - 1]!;
      const prevBlock = backend.getBlock(prevBlockId);
      const prevTextId = prevBlock ? readBlockPrimaryOwnedTextId(prevBlock) : null;
      if (prevBlock && !isArcaTextMergeTarget(prevBlock)) {
        return Object.freeze({
          targetBlockId: prevBlockId,
          targetTextId: null,
          joinUtf16Offset: 0,
          action: "previous-not-text",
        });
      }
      if (prevBlock && prevTextId) {
        const prevText = backend.getText(prevTextId);
        const curText = backend.getText(curTextId);
        const prevVisible = prevText?.visibleText ?? "";
        const prevScalarLen = countUnicodeScalars(prevVisible);
        const joinUtf16Offset = prevVisible.length;
        const prevPolicy = textPolicyForBlockType(prevBlock.typeId);

        const steps: HostStepCommand[] = [];
        if (curText && curText.visibleText.length > 0) {
          steps.push(
            ...buildRichTextCopySteps(
              curText,
              0,
              countUnicodeScalars(curText.visibleText),
              prevTextId,
              prevScalarLen,
              prevPolicy,
              markKeysCapturingInsertion(prevText?.marks ?? [], prevScalarLen),
            ),
          );
        }
        steps.push({ kind: "tombstoneComponent", componentIdHex: bid });
        await backend.runAtomic(async (tx) => {
          await tx.steps(steps);
        });
        await after();
        return Object.freeze({
          targetBlockId: prevBlockId,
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

  async function moveBlock(
    blockId: string,
    target: PlacementTarget,
    before: BlockRef,
    afterRef: BlockRef,
  ): Promise<void> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
    const oldTarget = block?.lifecycle.state === "attached" ? block.lifecycle.target : null;
    const collapsePlan =
      oldTarget !== null &&
      oldTarget.kind === "slot" &&
      oldTarget.slot === "content" &&
      !samePlacementTarget(oldTarget, target)
        ? planColumnCollapseAfterRemoval({
            columnId: oldTarget.parentIdHex,
            removedChildId: bid,
            getBlock: (id) => backend.getBlock(id),
            getSlotChildren: (parentId, slot) => backend.getSlotChildren(parentId, slot),
          })
        : null;

    await backend.runAtomic(async (tx) => {
      if (collapsePlan && collapsePlan.kind === "unwrap-group") {
        const movedIntoSurviving =
          target.kind === "slot" &&
          normalizeArcaHexId(target.parentIdHex) === collapsePlan.survivingColumnId &&
          target.slot === "content";
        const baseSurviving = backend
          .getSlotChildren(collapsePlan.survivingColumnId, "content")
          .map(normalizeArcaHexId);
        const survivingChildren = movedIntoSurviving
          ? insertIdAtBlockRef(baseSurviving, bid, before, afterRef)
          : baseSurviving;

        const baseGroupSiblings = getChildrenForTarget(backend, collapsePlan.groupTarget).map(
          normalizeArcaHexId,
        );
        const postGroupSiblings =
          !movedIntoSurviving && samePlacementTarget(target, collapsePlan.groupTarget)
            ? insertIdAtBlockRef(baseGroupSiblings, bid, before, afterRef)
            : baseGroupSiblings;
        const groupIdx = postGroupSiblings.indexOf(collapsePlan.groupId);
        let prevRef: BlockRef =
          groupIdx > 0
            ? { kind: "component", componentIdHex: postGroupSiblings[groupIdx - 1]! }
            : { kind: "start" };
        const groupAnchorAfter: BlockRef = {
          kind: "component",
          componentIdHex: collapsePlan.groupId,
        };

        if (!movedIntoSurviving) {
          await tx.step({
            kind: "moveComponent",
            componentIdHex: bid,
            target,
            before,
            after: afterRef,
          });
        }
        for (const childId of survivingChildren) {
          await tx.step({
            kind: "moveComponent",
            componentIdHex: childId,
            target: collapsePlan.groupTarget,
            before: prevRef,
            after: groupAnchorAfter,
          });
          prevRef = { kind: "component", componentIdHex: childId };
        }
        await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.removedColumnId });
        await tx.step({
          kind: "tombstoneComponent",
          componentIdHex: collapsePlan.survivingColumnId,
        });
        await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.groupId });
        return;
      }

      await tx.step({
        kind: "moveComponent",
        componentIdHex: bid,
        target,
        before,
        after: afterRef,
      });
      if (collapsePlan?.kind === "remove-column") {
        await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.columnId });
      } else if (collapsePlan?.kind === "remove-group") {
        await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.columnId });
        await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.groupId });
      }
    });
    await after();
  }

  async function moveBlockByDelta(
    blockId: string,
    delta: -1 | 1,
  ): Promise<boolean> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
    if (!block || block.lifecycle.state !== "attached") {
      return false;
    }
    const target = block.lifecycle.target;
    const siblings = getChildrenForTarget(backend, target);
    const neighbors = computeMoveByDeltaNeighbors(siblings, bid, delta);
    if (!neighbors) {
      return false;
    }
    await moveBlock(bid, target, neighbors.before, neighbors.after);
    return true;
  }

  async function deleteBlock(blockId: string): Promise<ArcaDeleteBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
    if (!block) {
      return Object.freeze({
        deleted: false,
        focusBlockId: null,
        focusTextId: null,
      });
    }

    const collapsePlan =
      block.typeId === "core.column"
        ? planColumnCollapseAfterRemoval({
            columnId: bid,
            removedChildId: null,
            getBlock: (id) => backend.getBlock(id),
            getSlotChildren: (parentId, slot) => backend.getSlotChildren(parentId, slot),
          })
        : block.lifecycle.state === "attached" &&
            block.lifecycle.target.kind === "slot" &&
            block.lifecycle.target.slot === "content"
          ? planColumnCollapseAfterRemoval({
              columnId: block.lifecycle.target.parentIdHex,
              removedChildId: bid,
              getBlock: (id) => backend.getBlock(id),
              getSlotChildren: (parentId, slot) => backend.getSlotChildren(parentId, slot),
            })
          : null;

    let focusBlockId: string | null = null;
    let focusTextId: string | null = null;

    if (collapsePlan?.kind === "unwrap-group") {
      const survivingChildren = backend
        .getSlotChildren(collapsePlan.survivingColumnId, "content")
        .map(normalizeArcaHexId);
      const firstCandidate = survivingChildren[0] ?? null;
      if (firstCandidate) {
        const found = findFirstOwnedTextInSubtree(backend, firstCandidate);
        focusBlockId = found?.blockId ?? firstCandidate;
        focusTextId = found?.textId ?? null;
      } else {
        const groupSiblings = getChildrenForTarget(backend, collapsePlan.groupTarget).map(
          normalizeArcaHexId,
        );
        const gIdx = groupSiblings.indexOf(collapsePlan.groupId);
        const fallback =
          gIdx > 0
            ? groupSiblings[gIdx - 1]
            : gIdx >= 0 && gIdx + 1 < groupSiblings.length
              ? groupSiblings[gIdx + 1]
              : null;
        if (fallback) {
          const found = findFirstOwnedTextInSubtree(backend, fallback);
          focusBlockId = found?.blockId ?? fallback;
          focusTextId = found?.textId ?? null;
        }
      }
    } else if (block.lifecycle.state === "attached") {
      const siblings = getChildrenForTarget(backend, block.lifecycle.target).map(
        normalizeArcaHexId,
      );
      const idx = siblings.indexOf(bid);
      const candidateId =
        idx > 0
          ? siblings[idx - 1]
          : idx >= 0 && idx + 1 < siblings.length
            ? siblings[idx + 1]
            : block.lifecycle.target.kind === "slot"
              ? block.lifecycle.target.parentIdHex
              : null;
      if (candidateId) {
        const found = findFirstOwnedTextInSubtree(backend, candidateId);
        focusBlockId = found?.blockId ?? candidateId;
        focusTextId = found?.textId ?? null;
      }
    }

    await backend.runAtomic(async (tx) => {
      await tx.step({ kind: "tombstoneComponent", componentIdHex: bid });
      if (collapsePlan?.kind === "remove-column") {
        if (collapsePlan.columnId !== bid) {
          await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.columnId });
        }
      } else if (collapsePlan?.kind === "remove-group") {
        if (collapsePlan.columnId !== bid) {
          await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.columnId });
        }
        await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.groupId });
      } else if (collapsePlan?.kind === "unwrap-group") {
        const survivingChildren = backend
          .getSlotChildren(collapsePlan.survivingColumnId, "content")
          .map(normalizeArcaHexId);
        const groupSiblings = getChildrenForTarget(backend, collapsePlan.groupTarget).map(
          normalizeArcaHexId,
        );
        const gIdx = groupSiblings.indexOf(collapsePlan.groupId);
        let prevRef: BlockRef =
          gIdx > 0
            ? { kind: "component", componentIdHex: groupSiblings[gIdx - 1]! }
            : { kind: "start" };
        const groupAnchorAfter: BlockRef = {
          kind: "component",
          componentIdHex: collapsePlan.groupId,
        };
        for (const childId of survivingChildren) {
          await tx.step({
            kind: "moveComponent",
            componentIdHex: childId,
            target: collapsePlan.groupTarget,
            before: prevRef,
            after: groupAnchorAfter,
          });
          prevRef = { kind: "component", componentIdHex: childId };
        }
        if (collapsePlan.removedColumnId !== bid) {
          await tx.step({
            kind: "tombstoneComponent",
            componentIdHex: collapsePlan.removedColumnId,
          });
        }
        await tx.step({
          kind: "tombstoneComponent",
          componentIdHex: collapsePlan.survivingColumnId,
        });
        await tx.step({ kind: "tombstoneComponent", componentIdHex: collapsePlan.groupId });
      }
    });
    await after();
    return Object.freeze({
      deleted: true,
      focusBlockId,
      focusTextId,
    });
  }

  async function indentBlock(blockId: string, delta: -1 | 1): Promise<number> {
    const bid = normalizeArcaHexId(blockId);
    const block = backend.getBlock(bid);
    if (!block) {
      return 0;
    }
    const current = readBlockIntField(block, "indent") ?? 0;
    const next = Math.max(0, Math.min(8, current + delta));
    if (next === current) {
      return current;
    }
    await backend.runAtomic(async (tx) => {
      await tx.step({
        kind: "setField",
        componentIdHex: bid,
        field: "indent",
        key: null,
        value: next > 0 ? { kind: "set", value: Cbor.int(next) } : { kind: "clear" },
      });
    });
    await after();
    return next;
  }

  async function addTableRow(
    tableId: string,
    afterRowId?: string,
  ): Promise<ArcaTableRowResult> {
    const tid = normalizeArcaHexId(tableId);
    const columns = backend.getSlotChildren(tid, "columns").map(normalizeArcaHexId);
    const rows = backend.getSlotChildren(tid, "rows").map(normalizeArcaHexId);
    const keys = await backend.getRegistryKeys();
    const rowDef = resolveBlockSpecDefinition(keys, "core.table-row", 1);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);

    let before: BlockRef;
    let afterRef: BlockRef;
    if (afterRowId) {
      const normAfter = normalizeArcaHexId(afterRowId);
      const idx = rows.indexOf(normAfter);
      const next = idx >= 0 ? rows[idx + 1] : undefined;
      before = idx >= 0 ? { kind: "component", componentIdHex: normAfter } : rows.length > 0 ? { kind: "component", componentIdHex: rows[rows.length - 1]! } : { kind: "start" };
      afterRef = next ? { kind: "component", componentIdHex: next } : { kind: "end" };
    } else {
      before = rows.length > 0 ? { kind: "component", componentIdHex: rows[rows.length - 1]! } : { kind: "start" };
      afterRef = { kind: "end" };
    }

    const result = await backend.runAtomic(async (tx) => {
      const { componentId: rowId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: rowDef,
          initialFields: [],
          references: [],
        }),
        "core.table-row",
      );
      const cells: Array<{ colId: string; paraId: string; textId: string | null }> = [];
      for (const colId of columns) {
        const { componentId: paraId, textId } = requireCreatedComponent(
          await tx.step({
            kind: "createComponent",
            definition: paraDef,
            initialFields: [],
            references: [],
          }),
          "core.paragraph",
        );
        cells.push({ colId, paraId, textId });
      }
      const postSteps: HostStepCommand[] = [
        {
          kind: "attachComponent",
          componentIdHex: rowId,
          target: { kind: "slot", parentIdHex: tid, slot: "rows" },
          before,
          after: afterRef,
        },
        ...cells.map(
          (cell): HostStepCommand => ({
            kind: "attachComponent",
            componentIdHex: cell.paraId,
            target: { kind: "slot", parentIdHex: rowId, slot: `cell:${cell.colId}` },
            before: { kind: "start" },
            after: { kind: "end" },
          }),
        ),
      ];
      await tx.steps(postSteps);
      return Object.freeze({
        rowId,
        cellBlockIds: Object.freeze(cells.map((c) => c.paraId)),
        firstTextId: cells[0]?.textId ?? null,
      });
    });
    await after();
    return result;
  }

  async function deleteTableRow(tableId: string, rowId: string): Promise<void> {
    const tid = normalizeArcaHexId(tableId);
    const rid = normalizeArcaHexId(rowId);
    const rows = backend.getSlotChildren(tid, "rows").map(normalizeArcaHexId);
    if (!rows.includes(rid)) {
      return;
    }
    await backend.runAtomic(async (tx) => {
      await tx.step({ kind: "tombstoneComponent", componentIdHex: rid });
    });
    await after();
  }

  async function addTableColumn(
    tableId: string,
    afterColumnId?: string,
  ): Promise<ArcaTableColumnResult> {
    const tid = normalizeArcaHexId(tableId);
    const columns = backend.getSlotChildren(tid, "columns").map(normalizeArcaHexId);
    const rows = backend.getSlotChildren(tid, "rows").map(normalizeArcaHexId);
    const keys = await backend.getRegistryKeys();
    const colDef = resolveBlockSpecDefinition(keys, "core.table-column", 1);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);

    let before: BlockRef;
    let afterRef: BlockRef;
    if (afterColumnId) {
      const normAfter = normalizeArcaHexId(afterColumnId);
      const idx = columns.indexOf(normAfter);
      const next = idx >= 0 ? columns[idx + 1] : undefined;
      before = idx >= 0 ? { kind: "component", componentIdHex: normAfter } : columns.length > 0 ? { kind: "component", componentIdHex: columns[columns.length - 1]! } : { kind: "start" };
      afterRef = next ? { kind: "component", componentIdHex: next } : { kind: "end" };
    } else {
      before = columns.length > 0 ? { kind: "component", componentIdHex: columns[columns.length - 1]! } : { kind: "start" };
      afterRef = { kind: "end" };
    }

    const result = await backend.runAtomic(async (tx) => {
      const { componentId: columnId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: colDef,
          initialFields: [],
          references: [],
        }),
        "core.table-column",
      );
      const cells: Array<{ rowId: string; paraId: string; textId: string | null; markHeader: boolean }> = [];
      for (const rowId of rows) {
        const rowBlock = backend.getBlock(rowId);
        const markHeader = rowBlock ? isTableRowHeader(rowBlock, columns) : false;
        const { componentId: paraId, textId } = requireCreatedComponent(
          await tx.step({
            kind: "createComponent",
            definition: paraDef,
            initialFields: [],
            references: [],
          }),
          "core.paragraph",
        );
        cells.push({ rowId, paraId, textId, markHeader });
      }
      const postSteps: HostStepCommand[] = [
        {
          kind: "attachComponent",
          componentIdHex: columnId,
          target: { kind: "slot", parentIdHex: tid, slot: "columns" },
          before,
          after: afterRef,
        },
      ];
      for (const cell of cells) {
        postSteps.push({
          kind: "attachComponent",
          componentIdHex: cell.paraId,
          target: { kind: "slot", parentIdHex: cell.rowId, slot: `cell:${columnId}` },
          before: { kind: "start" },
          after: { kind: "end" },
        });
        if (cell.markHeader) {
          postSteps.push({
            kind: "setField",
            componentIdHex: cell.rowId,
            field: "cell_attributes",
            key: columnId,
            value: {
              kind: "set",
              value: Cbor.map([[Cbor.text("header"), Cbor.bool(true)]]),
            },
          });
        }
      }
      await tx.steps(postSteps);
      return Object.freeze({
        columnId,
        cellBlockIds: Object.freeze(cells.map((c) => c.paraId)),
        firstTextId: cells[0]?.textId ?? null,
      });
    });
    await after();
    return result;
  }

  async function deleteTableColumn(tableId: string, columnId: string): Promise<void> {
    const tid = normalizeArcaHexId(tableId);
    const cid = normalizeArcaHexId(columnId);
    const columns = backend.getSlotChildren(tid, "columns").map(normalizeArcaHexId);
    if (!columns.includes(cid)) {
      return;
    }
    const rows = backend.getSlotChildren(tid, "rows").map(normalizeArcaHexId);
    const steps: HostStepCommand[] = [];
    for (const rowId of rows) {
      const rowBlock = backend.getBlock(rowId);
      if (rowBlock) {
        const cellChildren = getBlockSlotChildren(rowBlock, `cell:${cid}`);
        for (const childId of cellChildren) {
          steps.push({
            kind: "tombstoneComponent",
            componentIdHex: normalizeArcaHexId(childId),
          });
        }
        if (readBlockMapField(rowBlock, "cell_attributes").has(cid)) {
          steps.push({
            kind: "setField",
            componentIdHex: rowId,
            field: "cell_attributes",
            key: cid,
            value: { kind: "clear" },
          });
        }
      }
    }
    steps.push({ kind: "tombstoneComponent", componentIdHex: cid });
    await backend.runAtomic(async (tx) => {
      await tx.steps(steps);
    });
    await after();
  }

  async function toggleTableHeaderRow(
    tableId: string,
    rowId: string,
  ): Promise<boolean> {
    const tid = normalizeArcaHexId(tableId);
    const rid = normalizeArcaHexId(rowId);
    const columns = backend.getSlotChildren(tid, "columns").map(normalizeArcaHexId);
    const rowBlock = backend.getBlock(rid);
    if (!rowBlock || columns.length === 0) {
      return false;
    }
    const currentlyHeader = isTableRowHeader(rowBlock, columns);
    const nextHeader = !currentlyHeader;
    const attrs = readBlockMapField(rowBlock, "cell_attributes");
    const steps: HostStepCommand[] = columns.map((colId) => ({
      kind: "setField",
      componentIdHex: rid,
      field: "cell_attributes",
      key: colId,
      value: {
        kind: "set",
        value: withCellAttributeHeader(attrs.get(colId), nextHeader),
      },
    }));
    await backend.runAtomic(async (tx) => {
      await tx.steps(steps);
    });
    await after();
    return nextHeader;
  }

  async function addColumn(
    groupId: string,
    afterColumnId?: string,
  ): Promise<ArcaColumnResult> {
    const gid = normalizeArcaHexId(groupId);
    const columns = backend.getSlotChildren(gid, "columns").map(normalizeArcaHexId);
    const keys = await backend.getRegistryKeys();
    const colDef = resolveBlockSpecDefinition(keys, "core.column", 1);
    const paraDef = resolveBlockSpecDefinition(keys, "core.paragraph", 1);

    let before: BlockRef;
    let afterRef: BlockRef;
    if (afterColumnId) {
      const normAfter = normalizeArcaHexId(afterColumnId);
      const idx = columns.indexOf(normAfter);
      const next = idx >= 0 ? columns[idx + 1] : undefined;
      before = idx >= 0 ? { kind: "component", componentIdHex: normAfter } : columns.length > 0 ? { kind: "component", componentIdHex: columns[columns.length - 1]! } : { kind: "start" };
      afterRef = next ? { kind: "component", componentIdHex: next } : { kind: "end" };
    } else {
      before = columns.length > 0 ? { kind: "component", componentIdHex: columns[columns.length - 1]! } : { kind: "start" };
      afterRef = { kind: "end" };
    }

    const widthStr = formatColumnWidthPercent(columns.length + 1);
    const result = await backend.runAtomic(async (tx) => {
      const { componentId: columnId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: colDef,
          initialFields: [["width", Cbor.text(widthStr)]],
          references: [],
        }),
        "core.column",
      );
      const { componentId: contentBlockId, textId } = requireCreatedComponent(
        await tx.step({
          kind: "createComponent",
          definition: paraDef,
          initialFields: [],
          references: [],
        }),
        "core.paragraph",
      );
      await tx.steps([
        {
          kind: "attachComponent",
          componentIdHex: columnId,
          target: { kind: "slot", parentIdHex: gid, slot: "columns" },
          before,
          after: afterRef,
        },
        {
          kind: "attachComponent",
          componentIdHex: contentBlockId,
          target: { kind: "slot", parentIdHex: columnId, slot: "content" },
          before: { kind: "start" },
          after: { kind: "end" },
        },
      ]);
      return Object.freeze({ columnId, contentBlockId, textId });
    });
    await after();
    return result;
  }

  async function deleteColumn(groupId: string, columnId: string): Promise<void> {
    const gid = normalizeArcaHexId(groupId);
    const cid = normalizeArcaHexId(columnId);
    const columns = backend.getSlotChildren(gid, "columns").map(normalizeArcaHexId);
    if (!columns.includes(cid)) {
      return;
    }
    await deleteBlock(cid);
  }

  async function duplicateBlock(blockId: string): Promise<ArcaCreatedBlockResult> {
    const bid = normalizeArcaHexId(blockId);
    const plan = planBlockDuplicate(
      bid,
      (id) => backend.getBlock(id),
      (id) => backend.getText(id),
    );
    const keys = await backend.getRegistryKeys();
    const resolved = resolveArcaPlacement(
      { afterBlockId: bid },
      (id) => backend.getBlock(id),
      (target) => getChildrenForTarget(backend, target),
    );
    const definitions = plan.nodes.map((node) =>
      resolveBlockSpecDefinition(keys, node.typeId, node.schemaVersion),
    );
    const result = await backend.runAtomic(async (tx) => {
      const created = new Map<string, ArcaDuplicateCreated>();
      for (let index = 0; index < plan.nodes.length; index += 1) {
        const node = plan.nodes[index]!;
        const outcome = await tx.step({
          kind: "createComponent",
          definition: definitions[index]!,
          initialFields: node.initialFields,
          references: node.references,
        });
        const made = requireCreatedComponent(outcome, node.typeId);
        if (node.text !== null && made.textId === null) {
          throw createArcaError(
            "Structural",
            `duplicateBlock: ${node.typeId} ${node.sourceId} created no owned text`,
          );
        }
        created.set(node.sourceId, made);
      }
      await tx.steps(buildArcaDuplicatePostSteps(plan, created, resolved));
      const root = created.get(plan.rootSourceId);
      if (root === undefined) {
        throw createArcaError(
          "Structural",
          `duplicateBlock: the copy of ${plan.rootSourceId} was not created`,
        );
      }
      return Object.freeze({
        blockId: root.componentId,
        textId: root.textId,
        childBlockIds: Object.freeze(
          plan.nodes
            .filter((node) => node.parentSourceId === plan.rootSourceId)
            .map((node) => created.get(node.sourceId)?.componentId ?? node.sourceId),
        ),
      });
    });
    await after();
    return result;
  }

  const documentTree: ArcaDocumentTreeReader = {
    getRootChildren: () => backend.getRootChildren(),
    getBlock: (id) => backend.getBlock(id),
    getSlotChildren: (parentId, slot) => backend.getSlotChildren(parentId, slot),
    getText: (id) => backend.getText(id),
  };

  /**
   * ONE atomic transaction (one undo step) that deletes/clears/tombstones/merges a range across blocks and
   * optionally inserts text or blocks. `decisions` carries what the command guard refused.
   */
  async function replaceDocumentRange(
    range: ArcaDocumentRange,
    replacement: ArcaDocumentRangeReplacement | null,
    decisions?: ArcaDocumentRangeDecisions,
  ): Promise<ArcaDocumentRangeResult> {
    const script = buildDocumentRangeScript(range, replacement, decisions ?? null, documentTree);
    if (script === null) {
      return ARCA_DOCUMENT_RANGE_NOOP;
    }
    let placementTarget: PlacementTarget | null = null;
    let placementAfter: BlockRef = { kind: "end" };
    if (script.creations.length > 0) {
      const lifecycle = backend.getBlock(script.start.blockId)?.lifecycle;
      if (lifecycle === undefined || lifecycle.state !== "attached") {
        return ARCA_DOCUMENT_RANGE_NOOP;
      }
      placementTarget = lifecycle.target;
      const siblings = getChildrenForTarget(backend, lifecycle.target).map(
        normalizeArcaHexId,
      );
      const index = siblings.indexOf(normalizeArcaHexId(script.start.blockId));
      const next = index >= 0 ? siblings[index + 1] : undefined;
      placementAfter =
        next !== undefined ? { kind: "component", componentIdHex: next } : { kind: "end" };
    }
    const keys = script.creations.length > 0 ? await backend.getRegistryKeys() : [];
    const createdList: ArcaCreatedBlockResult[] = [];

    await backend.runAtomic(async (tx) => {
      if (script.creations.length > 0) {
        if (placementTarget === null) {
          throw createArcaError("Structural", "Range edit has no placement target");
        }
        let previous: BlockRef = {
          kind: "component",
          componentIdHex: normalizeArcaHexId(script.start.blockId),
        };
        for (const creation of script.creations) {
          const created = await createBlockInTx(
            tx,
            keys,
            creation.spec,
            { target: placementTarget, before: previous, after: placementAfter },
            creation.snapshot.visibleText.length > 0 ? creation.snapshot : null,
          );
          previous = { kind: "component", componentIdHex: created.blockId };
          createdList.push(created);
        }
      }

      const startTextId = script.start.textId;
      const startSteps: HostStepCommand[] = [];
      if (script.start.deleteToScalar > script.start.deleteFromScalar) {
        startSteps.push({
          kind: "deleteText",
          textIdHex: startTextId,
          startScalar: script.start.deleteFromScalar,
          endScalar: script.start.deleteToScalar,
        });
      }
      if (script.start.insertSnapshot !== null) {
        const startText = documentTree.getText(startTextId);
        if (startText === null) {
          throw createArcaError("Structural", "Range edit start block has no text");
        }
        startSteps.push(
          ...buildRichTextCopySteps(
            script.start.insertSnapshot,
            0,
            countUnicodeScalars(script.start.insertSnapshot.visibleText),
            startTextId,
            script.start.insertAtScalar,
            script.start.policy,
            markKeysCapturingInsertion(startText.marks, script.start.insertAtScalar),
          ),
        );
      } else if (script.start.insertText.length > 0) {
        startSteps.push({
          kind: "insertText",
          textIdHex: startTextId,
          scalarIndex: script.start.insertAtScalar,
          text: script.start.insertText,
        });
      }
      if (startSteps.length > 0) {
        await tx.steps(startSteps);
      }

      if (script.tail !== null) {
        const lastCreated =
          createdList.length > 0 ? createdList[createdList.length - 1]! : null;
        const destTextId =
          script.tail.into === "start" ? startTextId : (lastCreated?.textId ?? null);
        if (destTextId === null) {
          throw createArcaError("Structural", "Range edit target block has no text");
        }
        const tailSteps = buildRichTextCopySteps(
          script.tail.copy.source,
          script.tail.copy.fromScalar,
          script.tail.copy.toScalar,
          destTextId,
          script.tail.intoScalar,
          script.tail.policy,
          script.tail.clearKeys,
        );
        if (tailSteps.length > 0) {
          await tx.steps(tailSteps);
        }
      }

      const rest: HostStepCommand[] = [];
      if (script.endDelete !== null) {
        rest.push({
          kind: "deleteText",
          textIdHex: script.endDelete.textId,
          startScalar: 0,
          endScalar: script.endDelete.toScalar,
        });
      }
      for (const clear of script.clears) {
        rest.push({
          kind: "deleteText",
          textIdHex: clear.textId,
          startScalar: 0,
          endScalar: clear.lengthScalar,
        });
      }
      for (const blockId of script.tombstones) {
        rest.push({ kind: "tombstoneComponent", componentIdHex: blockId });
      }
      if (rest.length > 0) {
        await tx.steps(rest);
      }
    });
    await after();

    const last = createdList.length > 0 ? createdList[createdList.length - 1]! : null;
    const atLast = script.caret.where === "lastCreation";
    return Object.freeze({
      applied: true,
      focusBlockId: atLast ? (last?.blockId ?? null) : script.start.blockId,
      focusTextId: atLast ? (last?.textId ?? null) : script.start.textId,
      focusUtf16Offset: script.caret.utf16,
    });
  }

  /** One atomic transaction that sets, clears or toggles one mark over every covered rich text. */
  async function applyDocumentRangeMark(
    range: ArcaDocumentRange,
    request: ArcaDocumentRangeMarkRequest,
    decisions?: ArcaDocumentRangeDecisions,
  ): Promise<boolean> {
    const slices = markableTextSlices(range, documentTree, decisions ?? null);
    if (slices.length === 0) {
      return false;
    }
    const key = normalizeArcaMarkKey(request.key);
    const set =
      request.mode === "toggle"
        ? !slices.every((slice) =>
            isArcaMarkActiveAcrossRange(
              slice.text.marks,
              slice.startScalar,
              slice.endScalar,
              key,
            ),
          )
        : request.mode === "set";
    const boundaryMode = request.boundaryMode ?? defaultArcaMarkBoundaryMode(key);
    const value = normalizeArcaMarkCborValue(key, request.value ?? true);
    const steps: HostStepCommand[] = slices.map((slice): HostStepCommand =>
      set
        ? {
            kind: "setMark",
            textIdHex: slice.textId,
            startScalar: slice.startScalar,
            endScalar: slice.endScalar,
            key,
            value,
            boundaryMode,
          }
        : {
            kind: "clearMark",
            textIdHex: slice.textId,
            startScalar: slice.startScalar,
            endScalar: slice.endScalar,
            key,
            boundaryMode,
          },
    );
    await backend.runAtomic(async (tx) => {
      await tx.steps(steps);
    });
    await after();
    return set;
  }

  const enqueueOp = backend.enqueueOp ?? createArcaSerialQueue();

  return {
    setTextMark: (...args: Parameters<typeof setTextMark>) =>
      enqueueOp(() => setTextMark(...args)),
    clearTextMark: (...args: Parameters<typeof clearTextMark>) =>
      enqueueOp(() => clearTextMark(...args)),
    toggleTextMark: (...args: Parameters<typeof toggleTextMark>) =>
      enqueueOp(() => toggleTextMark(...args)),
    insertTextInline: (...args: Parameters<typeof insertTextInline>) =>
      enqueueOp(() => insertTextInline(...args)),
    replaceTextUtf16RangeWithMarks: (
      ...args: Parameters<typeof replaceTextUtf16RangeWithMarks>
    ) => enqueueOp(() => replaceTextUtf16RangeWithMarks(...args)),
    createBlock: (...args: Parameters<typeof createBlock>) =>
      enqueueOp(() => createBlock(...args)),
    splitBlock: (...args: Parameters<typeof splitBlock>) =>
      enqueueOp(() => splitBlock(...args)),
    mergeWithPreviousBlock: (
      ...args: Parameters<typeof mergeWithPreviousBlock>
    ) => enqueueOp(() => mergeWithPreviousBlock(...args)),
    convertBlock: (...args: Parameters<typeof convertBlock>) =>
      enqueueOp(() => convertBlock(...args)),
    applyBlockShortcut: (...args: Parameters<typeof applyBlockShortcut>) =>
      enqueueOp(() => applyBlockShortcut(...args)),
    replaceTextTriggerWithBlock: (
      ...args: Parameters<typeof replaceTextTriggerWithBlock>
    ) => enqueueOp(() => replaceTextTriggerWithBlock(...args)),
    moveBlock: (...args: Parameters<typeof moveBlock>) =>
      enqueueOp(() => moveBlock(...args)),
    moveBlockByDelta: (...args: Parameters<typeof moveBlockByDelta>) =>
      enqueueOp(() => moveBlockByDelta(...args)),
    deleteBlock: (...args: Parameters<typeof deleteBlock>) =>
      enqueueOp(() => deleteBlock(...args)),
    indentBlock: (...args: Parameters<typeof indentBlock>) =>
      enqueueOp(() => indentBlock(...args)),
    addTableRow: (...args: Parameters<typeof addTableRow>) =>
      enqueueOp(() => addTableRow(...args)),
    deleteTableRow: (...args: Parameters<typeof deleteTableRow>) =>
      enqueueOp(() => deleteTableRow(...args)),
    addTableColumn: (...args: Parameters<typeof addTableColumn>) =>
      enqueueOp(() => addTableColumn(...args)),
    deleteTableColumn: (...args: Parameters<typeof deleteTableColumn>) =>
      enqueueOp(() => deleteTableColumn(...args)),
    toggleTableHeaderRow: (...args: Parameters<typeof toggleTableHeaderRow>) =>
      enqueueOp(() => toggleTableHeaderRow(...args)),
    addColumn: (...args: Parameters<typeof addColumn>) =>
      enqueueOp(() => addColumn(...args)),
    deleteColumn: (...args: Parameters<typeof deleteColumn>) =>
      enqueueOp(() => deleteColumn(...args)),
    duplicateBlock: (...args: Parameters<typeof duplicateBlock>) =>
      enqueueOp(() => duplicateBlock(...args)),
    replaceDocumentRange: (...args: Parameters<typeof replaceDocumentRange>) =>
      enqueueOp(() => replaceDocumentRange(...args)),
    applyDocumentRangeMark: (...args: Parameters<typeof applyDocumentRangeMark>) =>
      enqueueOp(() => applyDocumentRangeMark(...args)),
  };
}
