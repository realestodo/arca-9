import type { ArcaBlockCommandIntent, ArcaBlockCommandKind } from "./command_refusal";
import { ArcaBlockCommandRefusedError } from "./command_refusal";
import type { ArcaBlockDataSource } from "./data_source";
import {
  blockTypeIdForSpec,
  isArcaTextMergeTarget,
  normalizeArcaInlineKind,
  normalizeArcaMarkKey,
  resolveArcaPlacement,
  resolveContainerExitContext,
  type ArcaBlockCreateSpec,
  type ArcaBlockPlacement,
} from "./editor_commands";
import {
  normalizeArcaHexId,
  readBlockIntField,
  readBlockPrimaryOwnedTextId,
  readBlockStringField,
  resolveBlockOwnedTextFieldName,
} from "./types";
import { createGuardedDocumentRangeMethods } from "./guarded_document_range";

/**
 * The host policy consulted by `createArcaGuardedBlockDataSource`.
 *
 * - `canExecute(intent)`: `false` refuses the command; nothing reaches the wrapped data source.
 * - `isBlockReadOnly(blockId)`: `true` refuses `editText`, `setField`, `split`, `merge`, `convert`, `indent` and `delete` of that
 *   block WITHOUT consulting `canExecute`, and makes `ArcaDocumentView` render the block non-editable. No inheritance: children
 *   of a read-only block are decided by their own id.
 * - `subscribe(listener)`: call `listener(blockIds)` when the read-only state of those blocks (`undefined` = any block) changed.
 *   Returns the unsubscribe function.
 */
export interface ArcaBlockCommandPolicy {
  canExecute(intent: ArcaBlockCommandIntent): boolean;
  isBlockReadOnly?(blockId: string): boolean;
  subscribe?(listener: (blockIds?: readonly string[]) => void): () => void;
}

const READ_ONLY_REFUSED_KINDS: ReadonlySet<ArcaBlockCommandKind> = new Set<ArcaBlockCommandKind>([
  "editText",
  "setField",
  "split",
  "merge",
  "convert",
  "indent",
  "delete",
]);

/** What `mergeWithPreviousBlock` will do for a block, decided the same way the operation decides it. */
export type ArcaMergeClassification =
  | { readonly action: "noop" }
  | { readonly action: "outdent" }
  | { readonly action: "clear-list" }
  | { readonly action: "convert-heading" }
  | { readonly action: "merge"; readonly previousBlockId: string };

/**
 * Mirrors the branch order of `mergeWithPreviousBlock` (`data_source_ops.ts` and the in-memory source): indent above zero,
 * `list_type` set, `core.heading`, then a previous sibling that owns a field named `text`. Kept in step by a unit test that runs the real operation.
 */
export function classifyMergeWithPrevious(
  dataSource: Pick<ArcaBlockDataSource, "getBlock" | "getRootChildren" | "getSlotChildren">,
  blockId: string,
): ArcaMergeClassification {
  const id = normalizeArcaHexId(blockId);
  const block = dataSource.getBlock(id);
  if (block === null || block.lifecycle.state !== "attached") {
    return { action: "noop" };
  }
  if ((readBlockIntField(block, "indent") ?? 0) > 0) {
    return { action: "outdent" };
  }
  if (readBlockStringField(block, "list_type") !== null) {
    return { action: "clear-list" };
  }
  if (block.typeId === "core.heading") {
    return { action: "convert-heading" };
  }
  const ownText = readBlockPrimaryOwnedTextId(block);
  const target = block.lifecycle.target;
  const siblings = (
    target.kind === "scopeRoot"
      ? dataSource.getRootChildren()
      : dataSource.getSlotChildren(target.parentIdHex, target.slot)
  ).map(normalizeArcaHexId);
  const index = siblings.indexOf(id);
  if (index > 0 && ownText !== null) {
    const previousId = siblings[index - 1];
    const previous = previousId === undefined ? null : dataSource.getBlock(previousId);
    if (previousId !== undefined && previous !== null && isArcaTextMergeTarget(previous)) {
      return { action: "merge", previousBlockId: previousId };
    }
  }
  return { action: "noop" };
}

function placementAnchorBlockId(placement: ArcaBlockPlacement | undefined): string | null {
  if (placement === undefined) {
    return null;
  }
  if ("afterBlockId" in placement) {
    return normalizeArcaHexId(placement.afterBlockId);
  }
  if ("beforeBlockId" in placement) {
    return normalizeArcaHexId(placement.beforeBlockId);
  }
  return null;
}

function sortedUniqueMarkKeys(keys: Iterable<string>): readonly string[] {
  const unique = new Set<string>();
  for (const key of keys) {
    unique.add(normalizeArcaMarkKey(key));
  }
  return Array.from(unique).sort();
}

/**
 * Wraps `inner` so that every mutating method asks `policy` first (see `ArcaBlockCommandIntent`). Reads and subscriptions are
 * delegated untouched (same results, no extra notifications). A refusal rejects with `ArcaBlockCommandRefusedError`; nothing is
 * written. `undo`, `redo`, `closeUndoGroup` and the undo checkpoint methods restore the host's own history and are not guarded.
 * `duplicateBlock`, `createUndoCheckpoint` and `undoToCheckpoint` exist on the result only when `inner` has them.
 * `dispose()` unsubscribes from the policy and disposes `inner`.
 */
export function createArcaGuardedBlockDataSource(
  inner: ArcaBlockDataSource,
  policy: ArcaBlockCommandPolicy,
): ArcaBlockDataSource {
  const readOnlyListeners = new Map<string, Set<() => void>>();
  const textOwners = new Map<string, string>();

  const isReadOnly = (blockId: string): boolean =>
    policy.isBlockReadOnly?.(normalizeArcaHexId(blockId)) === true;

  const refusalFor = (
    intent: ArcaBlockCommandIntent,
  ): ArcaBlockCommandRefusedError | null => {
    if (
      intent.blockId !== null &&
      READ_ONLY_REFUSED_KINDS.has(intent.kind) &&
      isReadOnly(intent.blockId)
    ) {
      return new ArcaBlockCommandRefusedError(intent);
    }
    return policy.canExecute(intent) === true ? null : new ArcaBlockCommandRefusedError(intent);
  };

  const gate = <T>(
    intents: readonly ArcaBlockCommandIntent[],
    run: () => Promise<T>,
  ): Promise<T> => {
    try {
      for (const intent of intents) {
        const refusal = refusalFor(intent);
        if (refusal !== null) {
          return Promise.reject(refusal);
        }
      }
      return run();
    } catch (error) {
      return Promise.reject(error);
    }
  };

  // Ownership of an owned text never changes, so the cache is never stale; a miss rescans the document once.
  const scanTextOwners = (): void => {
    const queue: string[] = Array.from(inner.getRootChildren());
    const seen = new Set<string>();
    while (queue.length > 0) {
      const rawId = queue.pop();
      if (rawId === undefined) {
        break;
      }
      const id = normalizeArcaHexId(rawId);
      if (seen.has(id)) {
        continue;
      }
      seen.add(id);
      const block = inner.getBlock(id);
      if (block === null) {
        continue;
      }
      for (const field of block.fields.values()) {
        if (field.kind === "ownedText") {
          textOwners.set(normalizeArcaHexId(field.textIdHex), id);
        }
      }
      for (const children of block.slots.values()) {
        for (const childId of children) {
          queue.push(childId);
        }
      }
    }
  };

  const textIntent = (textId: string): ArcaBlockCommandIntent => {
    const tid = normalizeArcaHexId(textId);
    let owner = textOwners.get(tid);
    if (owner === undefined) {
      scanTextOwners();
      owner = textOwners.get(tid);
    }
    if (owner === undefined) {
      return { kind: "editText", blockId: null };
    }
    const block = inner.getBlock(owner);
    const fieldName = resolveBlockOwnedTextFieldName(block, tid);
    return fieldName === undefined
      ? { kind: "editText", blockId: owner }
      : { kind: "editText", blockId: owner, field: fieldName };
  };

  const createIntent = (
    spec: ArcaBlockCreateSpec,
    placement: ArcaBlockPlacement | undefined,
  ): ArcaBlockCommandIntent => {
    const base = {
      kind: "create" as const,
      blockId: null,
      spec,
      typeId: blockTypeIdForSpec(spec),
    };
    try {
      const resolved = resolveArcaPlacement(
        placement,
        (id) => inner.getBlock(id),
        (target) =>
          target.kind === "scopeRoot"
            ? inner.getRootChildren()
            : inner.getSlotChildren(target.parentIdHex, target.slot),
      );
      const anchor = placementAnchorBlockId(placement);
      return anchor === null
        ? { ...base, target: resolved.target }
        : { ...base, target: resolved.target, targetBlockId: anchor };
    } catch {
      // An unresolvable placement is reported by `inner` itself; the policy is asked without a destination.
      return base;
    }
  };

  const mergeIntents = (blockId: string): readonly ArcaBlockCommandIntent[] => {
    const id = normalizeArcaHexId(blockId);
    const classification = classifyMergeWithPrevious(inner, id);
    switch (classification.action) {
      case "noop":
        return [];
      case "outdent":
        return [{ kind: "indent", blockId: id }];
      case "clear-list":
        return [{ kind: "setField", blockId: id, field: "list_type" }];
      case "convert-heading":
        return [
          {
            kind: "convert",
            blockId: id,
            spec: { kind: "paragraph" },
            typeId: "core.paragraph",
          },
        ];
      case "merge":
        return [
          { kind: "merge", blockId: id, targetBlockId: classification.previousBlockId },
          { kind: "editText", blockId: classification.previousBlockId },
        ];
    }
  };

  const tableIntent = (
    blockId: string,
    field: string,
    otherBlockId?: string,
  ): ArcaBlockCommandIntent =>
    otherBlockId === undefined
      ? { kind: "setField", blockId: normalizeArcaHexId(blockId), field }
      : {
          kind: "setField",
          blockId: normalizeArcaHexId(blockId),
          field,
          targetBlockId: normalizeArcaHexId(otherBlockId),
        };

  const guarded: ArcaBlockDataSource = {
    ...createGuardedDocumentRangeMethods(inner, {
      canExecute: (intent) => policy.canExecute(intent),
      isBlockReadOnly: (blockId) => policy.isBlockReadOnly?.(blockId) ?? false,
      createRefusal: (intent) => new ArcaBlockCommandRefusedError(intent),
    }),
    get canEditInline(): boolean {
      return inner.canEditInline;
    },
    canUndo: () => inner.canUndo(),
    canRedo: () => inner.canRedo(),

    getRootChildren: () => inner.getRootChildren(),
    subscribeRootChildren: (listener) => inner.subscribeRootChildren(listener),
    getBlock: (blockId) => inner.getBlock(blockId),
    subscribeBlock: (blockId, listener) => inner.subscribeBlock(blockId, listener),
    getSlotChildren: (parentId, slot) => inner.getSlotChildren(parentId, slot),
    getText: (textId) => inner.getText(textId),
    subscribeText: (textId, listener) => inner.subscribeText(textId, listener),
    getListOrdinal: (blockId) => inner.getListOrdinal(blockId),
    subscribeListOrdinal: (blockId, listener) => inner.subscribeListOrdinal(blockId, listener),
    getTocEntries: () => inner.getTocEntries(),
    subscribeToc: (listener) => inner.subscribeToc(listener),
    getFootnoteIndex: () => inner.getFootnoteIndex(),
    subscribeFootnotes: (listener) => inner.subscribeFootnotes(listener),
    getTableProjection: (viewId) => inner.getTableProjection(viewId),
    subscribeTableProjection: (viewId, listener) => inner.subscribeTableProjection(viewId, listener),
    getChartProjection: (viewId) => inner.getChartProjection(viewId),
    subscribeChartProjection: (viewId, listener) => inner.subscribeChartProjection(viewId, listener),
    getComments: (textId) => inner.getComments(textId),
    subscribeComments: (textId, listener) => inner.subscribeComments(textId, listener),

    setBlockField: (componentId, field, key, value) =>
      gate(
        [{ kind: "setField", blockId: normalizeArcaHexId(componentId), field }],
        () => inner.setBlockField(componentId, field, key, value),
      ),
    replaceTextUtf16Range: (textId, startUtf16, deleteLenUtf16, insertedText) =>
      gate([textIntent(textId)], () =>
        inner.replaceTextUtf16Range(textId, startUtf16, deleteLenUtf16, insertedText),
      ),
    replaceTextUtf16RangeWithMarks: (textId, startUtf16, deleteLenUtf16, insertedText, markOps) => {
      const base = textIntent(textId);
      const markKeys = sortedUniqueMarkKeys(markOps.map((op) => op.key));
      let intent: ArcaBlockCommandIntent = base;
      if (markKeys.length > 0) {
        const hasSet = markOps.some((op) => op.value !== null);
        const hasClear = markOps.some((op) => op.value === null);
        const markAction =
          hasSet && !hasClear
            ? ("set" as const)
            : !hasSet && hasClear
              ? ("clear" as const)
              : undefined;
        const singleMarkKey = markKeys.length === 1 ? markKeys[0] : undefined;
        intent = {
          ...base,
          ...(singleMarkKey !== undefined ? { markKey: singleMarkKey } : {}),
          markKeys,
          ...(markAction !== undefined ? { markAction } : {}),
        };
      }
      return gate([intent], () =>
        inner.replaceTextUtf16RangeWithMarks(
          textId,
          startUtf16,
          deleteLenUtf16,
          insertedText,
          markOps,
        ),
      );
    },
    setTextMark: (textId, startScalar, endScalar, key, value, boundaryMode) => {
      const markKey = normalizeArcaMarkKey(key);
      return gate(
        [{ ...textIntent(textId), markKey, markKeys: [markKey], markAction: "set" }],
        () => inner.setTextMark(textId, startScalar, endScalar, key, value, boundaryMode),
      );
    },
    clearTextMark: (textId, startScalar, endScalar, key, boundaryMode) => {
      const markKey = normalizeArcaMarkKey(key);
      return gate(
        [{ ...textIntent(textId), markKey, markKeys: [markKey], markAction: "clear" }],
        () => inner.clearTextMark(textId, startScalar, endScalar, key, boundaryMode),
      );
    },
    toggleTextMark: (textId, startScalar, endScalar, key, value, boundaryMode) => {
      const markKey = normalizeArcaMarkKey(key);
      return gate(
        [{ ...textIntent(textId), markKey, markKeys: [markKey], markAction: "toggle" }],
        () => inner.toggleTextMark(textId, startScalar, endScalar, key, value, boundaryMode),
      );
    },
    insertTextInline: (textId, scalarIndex, inlineKind, value, replaceEndScalar, trailingText) => {
      const canonicalInline = normalizeArcaInlineKind(inlineKind) ?? inlineKind;
      return gate(
        [
          {
            ...textIntent(textId),
            inlineKind: canonicalInline,
            inlineKinds: [canonicalInline],
          },
        ],
        () =>
          inner.insertTextInline(
            textId,
            scalarIndex,
            inlineKind,
            value,
            replaceEndScalar,
            trailingText,
          ),
      );
    },

    createBlock: (spec, placement) =>
      gate([createIntent(spec, placement)], () => inner.createBlock(spec, placement)),
    splitBlock: (blockId, splitUtf16Offset, options) => {
      const id = normalizeArcaHexId(blockId);
      const intents: ArcaBlockCommandIntent[] = [{ kind: "split", blockId: id }];
      const block = inner.getBlock(id);
      if (block !== null && block.lifecycle.state === "attached") {
        const textId = readBlockPrimaryOwnedTextId(block);
        const visible = textId === null ? "" : (inner.getText(textId)?.visibleText ?? "");
        // Same branch order as ops.splitBlock: code block and equation come first and never reach the list branch.
        const codeBranch = block.typeId === "core.code-block" || block.typeId === "core.equation";
        const newlineOnly = codeBranch && !options?.exitCodeBlock && textId !== null;
        const listExit =
          !codeBranch && visible.length === 0 && readBlockStringField(block, "list_type") !== null;
        const exitContext =
          !codeBranch && visible.length === 0
            ? resolveContainerExitContext(
                block,
                (candidateId) => inner.getBlock(candidateId),
                (parentId, slot) => inner.getSlotChildren(parentId, slot),
              )
            : null;
        if (exitContext !== null) {
          intents.push(
            createIntent({ kind: "paragraph" }, { afterBlockId: exitContext.containerId }),
          );
          if (!exitContext.isSoleChild) {
            intents.push({ kind: "delete", blockId: id });
          }
        } else if (!newlineOnly && !listExit) {
          intents.push({
            kind: "create",
            blockId: null,
            spec: { kind: "paragraph" },
            typeId: "core.paragraph",
            target: block.lifecycle.target,
            targetBlockId: id,
          });
        }
      }
      return gate(intents, () => inner.splitBlock(blockId, splitUtf16Offset, options));
    },
    mergeWithPreviousBlock: (blockId) =>
      gate(mergeIntents(blockId), () => inner.mergeWithPreviousBlock(blockId)),
    convertBlock: (blockId, targetSpec) =>
      gate(
        [
          {
            kind: "convert",
            blockId: normalizeArcaHexId(blockId),
            spec: targetSpec,
            typeId: blockTypeIdForSpec(targetSpec),
          },
        ],
        () => inner.convertBlock(blockId, targetSpec),
      ),
    moveBlock: (blockId, target, before, after) =>
      gate([{ kind: "move", blockId: normalizeArcaHexId(blockId), target }], () =>
        inner.moveBlock(blockId, target, before, after),
      ),
    moveBlockByDelta: (blockId, delta) => {
      const block = inner.getBlock(normalizeArcaHexId(blockId));
      if (block === null || block.lifecycle.state !== "attached") {
        return inner.moveBlockByDelta(blockId, delta);
      }
      return gate([{ kind: "move", blockId: block.id, target: block.lifecycle.target }], () =>
        inner.moveBlockByDelta(blockId, delta),
      );
    },
    deleteBlock: (blockId) =>
      gate([{ kind: "delete", blockId: normalizeArcaHexId(blockId) }], () =>
        inner.deleteBlock(blockId),
      ),
    indentBlock: (blockId, delta) =>
      gate([{ kind: "indent", blockId: normalizeArcaHexId(blockId) }], () =>
        inner.indentBlock(blockId, delta),
      ),

    addTableRow: (tableId, afterRowId) =>
      gate([tableIntent(tableId, "rows")], () => inner.addTableRow(tableId, afterRowId)),
    deleteTableRow: (tableId, rowId) =>
      gate([tableIntent(tableId, "rows", rowId)], () => inner.deleteTableRow(tableId, rowId)),
    addTableColumn: (tableId, afterColumnId) =>
      gate([tableIntent(tableId, "columns")], () => inner.addTableColumn(tableId, afterColumnId)),
    deleteTableColumn: (tableId, columnId) =>
      gate([tableIntent(tableId, "columns", columnId)], () =>
        inner.deleteTableColumn(tableId, columnId),
      ),
    toggleTableHeaderRow: (tableId, rowId) =>
      gate([tableIntent(tableId, "cell_attributes", rowId)], () =>
        inner.toggleTableHeaderRow(tableId, rowId),
      ),
    addColumn: (groupId, afterColumnId) =>
      gate([tableIntent(groupId, "columns")], () => inner.addColumn(groupId, afterColumnId)),
    deleteColumn: (groupId, columnId) =>
      gate([tableIntent(groupId, "columns", columnId)], () =>
        inner.deleteColumn(groupId, columnId),
      ),

    undo: () => inner.undo(),
    redo: () => inner.redo(),
    closeUndoGroup: () => inner.closeUndoGroup(),

    canExecuteCommand: (intent) =>
      refusalFor(intent) === null && (inner.canExecuteCommand?.(intent) ?? true),
    isBlockReadOnly: (blockId) => isReadOnly(blockId) || inner.isBlockReadOnly?.(blockId) === true,
    subscribeBlockReadOnly: (blockId, listener) => {
      const id = normalizeArcaHexId(blockId);
      let listeners = readOnlyListeners.get(id);
      if (listeners === undefined) {
        listeners = new Set<() => void>();
        readOnlyListeners.set(id, listeners);
      }
      listeners.add(listener);
      const offInner = inner.subscribeBlockReadOnly?.(blockId, listener);
      return () => {
        const current = readOnlyListeners.get(id);
        if (current !== undefined) {
          current.delete(listener);
          if (current.size === 0) {
            readOnlyListeners.delete(id);
          }
        }
        offInner?.();
      };
    },

    dispose: () => {
      unsubscribePolicy?.();
      readOnlyListeners.clear();
      inner.dispose();
    },
  };

  const innerApplyBlockShortcut = inner.applyBlockShortcut;
  if (innerApplyBlockShortcut !== undefined) {
    guarded.applyBlockShortcut = (blockId, options) => {
      const bid = normalizeArcaHexId(blockId);
      const block = inner.getBlock(bid);
      const textId = block !== null ? readBlockPrimaryOwnedTextId(block) : null;
      const intents: ArcaBlockCommandIntent[] = [];
      if (options.prefixLengthUtf16 > 0) {
        intents.push(textId !== null ? textIntent(textId) : { kind: "editText", blockId: bid });
      }
      intents.push({
        kind: "convert",
        blockId: bid,
        spec: options.spec,
        typeId: blockTypeIdForSpec(options.spec),
      });
      if (options.createTrailingParagraph) {
        intents.push(createIntent({ kind: "paragraph" }, { afterBlockId: bid }));
      }
      return gate(intents, () => innerApplyBlockShortcut.call(inner, blockId, options));
    };
  }
  const innerReplaceTextTriggerWithBlock = inner.replaceTextTriggerWithBlock;
  if (innerReplaceTextTriggerWithBlock !== undefined) {
    guarded.replaceTextTriggerWithBlock = (blockId, textId, rangeUtf16, spec, mode) => {
      const bid = normalizeArcaHexId(blockId);
      const intents: ArcaBlockCommandIntent[] = [];
      if (rangeUtf16.end > rangeUtf16.start) {
        intents.push(textIntent(textId));
      }
      if (mode === "convert") {
        intents.push({
          kind: "convert",
          blockId: bid,
          spec,
          typeId: blockTypeIdForSpec(spec),
        });
      } else {
        intents.push(createIntent(spec, { afterBlockId: bid }));
      }
      return gate(intents, () =>
        innerReplaceTextTriggerWithBlock.call(inner, blockId, textId, rangeUtf16, spec, mode),
      );
    };
  }
  const innerDuplicate = inner.duplicateBlock;
  if (innerDuplicate !== undefined) {
    guarded.duplicateBlock = (blockId) => {
      const block = inner.getBlock(normalizeArcaHexId(blockId));
      if (block === null || block.lifecycle.state !== "attached") {
        return innerDuplicate.call(inner, blockId);
      }
      return gate(
        [
          {
            kind: "duplicate",
            blockId: block.id,
            typeId: block.typeId,
            target: block.lifecycle.target,
          },
        ],
        () => innerDuplicate.call(inner, blockId),
      );
    };
  }
  const innerCreateCheckpoint = inner.createUndoCheckpoint;
  if (innerCreateCheckpoint !== undefined) {
    guarded.createUndoCheckpoint = () => innerCreateCheckpoint.call(inner);
  }
  const innerUndoToCheckpoint = inner.undoToCheckpoint;
  if (innerUndoToCheckpoint !== undefined) {
    guarded.undoToCheckpoint = (checkpoint) => innerUndoToCheckpoint.call(inner, checkpoint);
  }

  const unsubscribePolicy: (() => void) | undefined = policy.subscribe?.((blockIds) => {
    if (blockIds === undefined) {
      for (const listeners of Array.from(readOnlyListeners.values())) {
        for (const listener of Array.from(listeners)) {
          listener();
        }
      }
      return;
    }
    for (const rawId of blockIds) {
      const listeners = readOnlyListeners.get(normalizeArcaHexId(rawId));
      if (listeners !== undefined) {
        for (const listener of Array.from(listeners)) {
          listener();
        }
      }
    }
  });

  return guarded;
}
