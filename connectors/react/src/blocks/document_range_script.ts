import {
  blockTypeIdForSpec,
  countUnicodeScalars,
  markKeysCapturingInsertion,
  scalarIndexToUtf16Offset,
  textPolicyForBlockType,
  type ArcaBlockCreateSpec,
} from "./editor_commands";
import {
  clipboardBlockPlainText,
  clipboardBlockSpec,
  clipboardBlockToTextSnapshot,
  type ArcaClipboardBlock,
  type ArcaDocumentRangeReplacement,
} from "./clipboard_serializer";
import {
  acceptsPastedSiblings,
  planDocumentRangeEdit,
  resolveDocumentRangeEffects,
  utf16ToScalarIndex,
  type ArcaDocumentRange,
  type ArcaDocumentRangeDecisions,
  type ArcaDocumentTreeReader,
} from "./document_selection";
import type { ArcaTextNodeSnapshot } from "./types";

/** Result of `replaceDocumentRange`: where the caret goes. `applied: false` means nothing changed. */
export interface ArcaDocumentRangeResult {
  readonly applied: boolean;
  readonly focusBlockId: string | null;
  readonly focusTextId: string | null;
  readonly focusUtf16Offset: number;
}

export const ARCA_DOCUMENT_RANGE_NOOP: ArcaDocumentRangeResult = Object.freeze({
  applied: false,
  focusBlockId: null,
  focusTextId: null,
  focusUtf16Offset: 0,
});

/** A block the edit creates after the start block (fragments 2..n of a multi-block paste). */
export interface ArcaDocumentRangeCreation {
  readonly fragment: ArcaClipboardBlock;
  readonly spec: ArcaBlockCreateSpec;
  readonly snapshot: ArcaTextNodeSnapshot;
  readonly policy: "rich" | "plain";
}

export interface ArcaDocumentRangeTextCopy {
  readonly source: ArcaTextNodeSnapshot;
  readonly fromScalar: number;
  readonly toScalar: number;
}

/** Remainder (text after the range end) that moves into the start text or into the last created block. */
export interface ArcaDocumentRangeTail {
  readonly copy: ArcaDocumentRangeTextCopy;
  readonly into: "start" | "lastCreation";
  readonly intoScalar: number;
  readonly policy: "rich" | "plain";
  /** Mark keys the destination would extend over the inserted tail; cleared over it by the copy. */
  readonly clearKeys: readonly string[];
}

export interface ArcaDocumentRangeCaret {
  readonly where: "start" | "lastCreation";
  readonly utf16: number;
}

export interface ArcaDocumentRangeStartEdit {
  readonly blockId: string;
  readonly textId: string;
  readonly policy: "rich" | "plain";
  readonly deleteFromScalar: number;
  readonly deleteToScalar: number;
  readonly insertAtScalar: number;
  readonly insertText: string;
  readonly insertSnapshot: ArcaTextNodeSnapshot | null;
  readonly insertedScalars: number;
}

/**
 * Engine-neutral description of a range edit, executed in this order by every interpreter:
 * start text (delete, then insert), created blocks, tail copy, end text delete, middle clears, tombstones.
 */
export interface ArcaDocumentRangeScript {
  readonly start: ArcaDocumentRangeStartEdit;
  readonly creations: readonly ArcaDocumentRangeCreation[];
  readonly tail: ArcaDocumentRangeTail | null;
  readonly endDelete: { readonly textId: string; readonly toScalar: number } | null;
  readonly clears: ReadonlyArray<{ readonly textId: string; readonly lengthScalar: number }>;
  readonly tombstones: readonly string[];
  readonly caret: ArcaDocumentRangeCaret;
}

interface NormalizedReplacement {
  readonly inlineText: string;
  readonly inlineSnapshot: ArcaTextNodeSnapshot | null;
  readonly extras: readonly ArcaClipboardBlock[];
  readonly hasInsertion: boolean;
}

const NO_REPLACEMENT: NormalizedReplacement = Object.freeze({
  inlineText: "",
  inlineSnapshot: null,
  extras: Object.freeze([]),
  hasInsertion: false,
});

function normalizeReplacement(
  replacement: ArcaDocumentRangeReplacement | null,
  startPolicy: "rich" | "plain",
  flat: boolean,
): NormalizedReplacement {
  if (replacement === null) {
    return NO_REPLACEMENT;
  }
  if (replacement.kind === "text") {
    return Object.freeze({
      inlineText: replacement.text,
      inlineSnapshot: null,
      extras: Object.freeze([]),
      hasInsertion: replacement.text.length > 0,
    });
  }
  const blocks = replacement.blocks;
  if (blocks.length === 0) {
    return NO_REPLACEMENT;
  }
  if (startPolicy === "plain" || (flat && blocks.length > 1)) {
    const joined = blocks.map(clipboardBlockPlainText).join("\n");
    return Object.freeze({
      inlineText: joined,
      inlineSnapshot: null,
      extras: Object.freeze([]),
      hasInsertion: joined.length > 0,
    });
  }
  const snapshot = clipboardBlockToTextSnapshot(blocks[0]!, "");
  const extras = blocks.slice(1);
  return Object.freeze({
    inlineText: "",
    inlineSnapshot: snapshot.visibleText.length > 0 ? snapshot : null,
    extras: Object.freeze(extras),
    hasInsertion: snapshot.visibleText.length > 0 || extras.length > 0,
  });
}

/**
 * Builds the script of a range edit. Returns `null` when the edit is invalid or would change nothing
 * (including: a replacement that cannot be inserted because the guard refused the start edge).
 *
 * Rules (G1 design, Algorithm):
 * - start text loses `[start, end)` (same text) or `[start, length)`; end text loses `[0, end)` unless it merges;
 * - the first fragment of a replacement is inserted INLINE into the start text; fragments 2..n become blocks
 *   created after the start block; the text after the range end moves to the end of the last created block;
 * - when the end block is a mergeable sibling of the start block (and nothing refused it) its remainder is
 *   appended to the start side and the end block is tombstoned;
 * - whole subtrees between the two chains are tombstoned; other covered texts are cleared.
 */
export function buildDocumentRangeScript(
  range: ArcaDocumentRange,
  replacement: ArcaDocumentRangeReplacement | null,
  decisions: ArcaDocumentRangeDecisions | null,
  tree: ArcaDocumentTreeReader,
): ArcaDocumentRangeScript | null {
  const plan = planDocumentRangeEdit(range, tree);
  if (plan === null) {
    return null;
  }
  const effects = resolveDocumentRangeEffects(plan, decisions);
  const startBlock = tree.getBlock(plan.start.blockId);
  const startText = tree.getText(plan.start.textId);
  const endText = tree.getText(plan.end.textId);
  if (startBlock === null || startText === null || endText === null) {
    return null;
  }
  const policy = textPolicyForBlockType(startBlock.typeId);
  const lifecycle = startBlock.lifecycle;
  const flat =
    policy === "plain" ||
    lifecycle.state !== "attached" ||
    !acceptsPastedSiblings(lifecycle.target);
  const normalized = normalizeReplacement(replacement, policy, flat);
  if (normalized.hasInsertion && !effects.editStart) {
    return null;
  }

  const startVisible = startText.visibleText;
  const endVisible = endText.visibleText;
  const startLength = countUnicodeScalars(startVisible);
  const endLength = countUnicodeScalars(endVisible);
  const startScalar = utf16ToScalarIndex(startVisible, plan.start.utf16);
  const endScalar = utf16ToScalarIndex(endVisible, plan.end.utf16);
  const hasExtras = normalized.extras.length > 0;

  let deleteToScalar = startScalar;
  if (effects.editStart) {
    deleteToScalar = plan.sameText
      ? hasExtras
        ? startLength
        : Math.max(startScalar, endScalar)
      : startLength;
  }

  const insertSnapshot = normalized.inlineSnapshot;
  const insertText = normalized.inlineText;
  const insertedScalars =
    insertSnapshot !== null
      ? countUnicodeScalars(insertSnapshot.visibleText)
      : countUnicodeScalars(insertText);
  const insertedUtf16 =
    insertSnapshot !== null ? insertSnapshot.visibleText.length : insertText.length;

  const creations: ArcaDocumentRangeCreation[] = [];
  if (effects.editStart) {
    for (const fragment of normalized.extras) {
      const spec = clipboardBlockSpec(fragment);
      creations.push(
        Object.freeze({
          fragment,
          spec,
          snapshot: clipboardBlockToTextSnapshot(fragment, ""),
          policy: textPolicyForBlockType(blockTypeIdForSpec(spec)),
        }),
      );
    }
  }

  const tailSource = plan.sameText ? startText : endText;
  const tailTo = plan.sameText ? startLength : endLength;
  let tail: ArcaDocumentRangeTail | null = null;
  if (effects.editStart && tailTo > endScalar) {
    const copy: ArcaDocumentRangeTextCopy = {
      source: tailSource,
      fromScalar: endScalar,
      toScalar: tailTo,
    };
    if (creations.length > 0) {
      if (plan.sameText || effects.merge) {
        const last = creations[creations.length - 1]!;
        tail = {
          copy,
          into: "lastCreation",
          intoScalar: countUnicodeScalars(last.snapshot.visibleText),
          policy: last.policy,
          clearKeys: markKeysCapturingInsertion(
            last.snapshot.marks,
            countUnicodeScalars(last.snapshot.visibleText),
          ),
        };
      }
    } else if (!plan.sameText && effects.merge) {
      tail = {
        copy,
        into: "start",
        intoScalar: startScalar + insertedScalars,
        policy,
        clearKeys: Array.from(
          new Set([
            ...markKeysCapturingInsertion(startText.marks, startScalar),
            ...(insertSnapshot !== null
              ? markKeysCapturingInsertion(insertSnapshot.marks, insertedScalars)
              : []),
          ]),
        ),
      };
    }
  }

  const endDelete =
    !plan.sameText && !effects.merge && effects.editEnd && endScalar > 0
      ? { textId: plan.end.textId, toScalar: endScalar }
      : null;

  const clears: Array<{ readonly textId: string; readonly lengthScalar: number }> = [];
  for (const item of effects.clearTexts) {
    const text = tree.getText(item.textId);
    if (text === null) {
      continue;
    }
    const length = countUnicodeScalars(text.visibleText);
    if (length > 0) {
      clears.push({ textId: item.textId, lengthScalar: length });
    }
  }

  const tombstones: string[] = [...effects.tombstones];
  if (effects.merge) {
    tombstones.push(plan.end.blockId);
  }

  const nothing =
    !normalized.hasInsertion &&
    deleteToScalar <= startScalar &&
    creations.length === 0 &&
    tail === null &&
    endDelete === null &&
    clears.length === 0 &&
    tombstones.length === 0;
  if (nothing) {
    return null;
  }

  const lastCreation = creations.length > 0 ? creations[creations.length - 1]! : null;
  const caret: ArcaDocumentRangeCaret =
    lastCreation !== null
      ? { where: "lastCreation", utf16: lastCreation.snapshot.visibleText.length }
      : {
          where: "start",
          utf16: scalarIndexToUtf16Offset(startVisible, startScalar) + insertedUtf16,
        };

  return Object.freeze({
    start: Object.freeze({
      blockId: plan.start.blockId,
      textId: plan.start.textId,
      policy,
      deleteFromScalar: startScalar,
      deleteToScalar,
      insertAtScalar: startScalar,
      insertText,
      insertSnapshot,
      insertedScalars,
    }),
    creations: Object.freeze(creations),
    tail,
    endDelete,
    clears: Object.freeze(clears),
    tombstones: Object.freeze(tombstones),
    caret,
  });
}
