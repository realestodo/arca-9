import type { InlineKind } from "@arca9/collab/client";

import {
  clipboardBlockSpec,
  clipboardJsonToCbor,
  type ArcaClipboardBlock,
  type ArcaDocumentRangeReplacement,
} from "./clipboard_serializer";
import type { ArcaBlockDataSource } from "./data_source";
import type { ArcaDocumentRangeResult } from "./document_range_script";
import {
  acceptsPastedSiblings,
  documentRangeBlockIds,
  listDocumentRangeIntents,
  planDocumentRangeEdit,
  type ArcaDocumentRange,
  type ArcaDocumentRangeDecisions,
  type ArcaDocumentRangeMarkRequest,
} from "./document_selection";
import {
  blockTypeIdForSpec,
  normalizeArcaInlineKind,
  normalizeArcaMarkKey,
  textPolicyForBlockType,
} from "./editor_commands";
import type { ArcaBlockCommandIntent } from "./command_refusal";
import {
  normalizeArcaHexId,
  resolveBlockOwnedTextFieldName,
  type ArcaBlockNodeSnapshot,
} from "./types";

/** What the G2 guard wrapper hands over so range commands can consult the same policy. */
export interface ArcaGuardedRangeAccess {
  readonly canExecute: (intent: ArcaBlockCommandIntent) => boolean | Promise<boolean>;
  readonly isBlockReadOnly: (blockId: string) => boolean;
  readonly createRefusal: (intent: ArcaBlockCommandIntent) => Error;
}

async function consult(
  access: ArcaGuardedRangeAccess,
  intent: ArcaBlockCommandIntent,
  blockId: string | null,
): Promise<boolean> {
  if (blockId !== null && access.isBlockReadOnly(blockId)) {
    return false;
  }
  return (await access.canExecute(intent)) === true;
}

function buildRangeTextIdByBlock(range: ArcaDocumentRange): Map<string, string> {
  const byBlock = new Map<string, string>();
  byBlock.set(normalizeArcaHexId(range.start.blockId), normalizeArcaHexId(range.start.textId));
  for (const item of range.between) {
    const bid = normalizeArcaHexId(item.blockId);
    if (!byBlock.has(bid)) {
      byBlock.set(bid, normalizeArcaHexId(item.textId));
    }
  }
  const endBid = normalizeArcaHexId(range.end.blockId);
  if (!byBlock.has(endBid)) {
    byBlock.set(endBid, normalizeArcaHexId(range.end.textId));
  }
  return byBlock;
}

function collectPastedRichFormatting(
  replacement: ArcaDocumentRangeReplacement | null,
  startBlock: ArcaBlockNodeSnapshot | null,
): {
  readonly markKeys: readonly string[];
  readonly inlineKinds: readonly InlineKind[];
} {
  if (replacement === null || replacement.kind !== "blocks" || replacement.blocks.length === 0) {
    return { markKeys: [], inlineKinds: [] };
  }
  const startPolicy =
    startBlock !== null ? textPolicyForBlockType(startBlock.typeId) : "rich";
  const lifecycle = startBlock?.lifecycle;
  const flat =
    startPolicy === "plain" ||
    lifecycle === undefined ||
    lifecycle.state !== "attached" ||
    !acceptsPastedSiblings(lifecycle.target);
  if (startPolicy === "plain" || (flat && replacement.blocks.length > 1)) {
    return { markKeys: [], inlineKinds: [] };
  }

  const markKeySet = new Set<string>();
  const inlineKindSet = new Set<InlineKind>();
  const scanFragment = (fragment: ArcaClipboardBlock): void => {
    for (const mark of fragment.marks) {
      if (mark.end <= mark.start) {
        continue;
      }
      const value = clipboardJsonToCbor(mark.value);
      if (value === null || (value.kind === "bool" && !value.value)) {
        continue;
      }
      markKeySet.add(normalizeArcaMarkKey(mark.key));
    }
    for (const inline of fragment.inlines) {
      if (clipboardJsonToCbor(inline.value) === null) {
        continue;
      }
      const canonical = normalizeArcaInlineKind(inline.kind);
      if (canonical !== null) {
        inlineKindSet.add(canonical);
      }
    }
  };

  scanFragment(replacement.blocks[0]!);
  for (const extra of replacement.blocks.slice(1)) {
    const spec = clipboardBlockSpec(extra);
    if (textPolicyForBlockType(blockTypeIdForSpec(spec)) === "rich") {
      scanFragment(extra);
    }
  }

  return {
    markKeys: Array.from(markKeySet).sort(),
    inlineKinds: Array.from(inlineKindSet).sort() as InlineKind[],
  };
}

/**
 * Guarded versions of `replaceDocumentRange` and `applyDocumentRangeMark`: every intent the range edit would
 * raise (`delete` of a block that goes away, `editText` of a block whose text changes, `create` of a pasted
 * block) is put to the policy BEFORE the inner command runs. Refusals become decisions the inner command
 * honours (a refused whole block stays with its text, a refused edge keeps its text). A replacement that
 * cannot be inserted (refused start edge, refused `create`) rejects with the typed refusal and changes nothing.
 */
export function createGuardedDocumentRangeMethods(
  inner: ArcaBlockDataSource,
  access: ArcaGuardedRangeAccess,
): Pick<ArcaBlockDataSource, "replaceDocumentRange" | "applyDocumentRangeMark"> {
  const innerReplace = inner.replaceDocumentRange;
  const innerMark = inner.applyDocumentRangeMark;

  const replaceDocumentRange =
    typeof innerReplace === "function"
      ? async (
          range: ArcaDocumentRange,
          replacement: ArcaDocumentRangeReplacement | null,
          callerDecisions?: ArcaDocumentRangeDecisions,
        ): Promise<ArcaDocumentRangeResult> => {
          const plan = planDocumentRangeEdit(range, inner);
          if (plan === null) {
            return innerReplace.call(inner, range, replacement, callerDecisions);
          }
          const textIdByBlock = buildRangeTextIdByBlock(range);
          const startBlock = inner.getBlock(plan.start.blockId);
          const pasted = collectPastedRichFormatting(replacement, startBlock);
          const startField = resolveBlockOwnedTextFieldName(startBlock, plan.start.textId);
          const singleMarkKey =
            pasted.markKeys.length === 1 ? pasted.markKeys[0] : undefined;
          const singleInlineKind =
            pasted.inlineKinds.length === 1 ? pasted.inlineKinds[0] : undefined;
          const startEditIntent: ArcaBlockCommandIntent = {
            kind: "editText",
            blockId: plan.start.blockId,
            ...(startField !== undefined ? { field: startField } : {}),
            ...(singleMarkKey !== undefined ? { markKey: singleMarkKey } : {}),
            ...(pasted.markKeys.length > 0
              ? { markKeys: pasted.markKeys, markAction: "set" as const }
              : {}),
            ...(singleInlineKind !== undefined ? { inlineKind: singleInlineKind } : {}),
            ...(pasted.inlineKinds.length > 0 ? { inlineKinds: pasted.inlineKinds } : {}),
          };

          const refusedDeletes = new Set<string>(callerDecisions?.refusedDeletes ?? []);
          const refusedEdits = new Set<string>(callerDecisions?.refusedEdits ?? []);
          for (const spec of listDocumentRangeIntents(plan)) {
            let intent: ArcaBlockCommandIntent;
            if (spec.kind === "editText" && spec.blockId === plan.start.blockId) {
              intent = startEditIntent;
            } else if (spec.kind === "editText") {
              const field = resolveBlockOwnedTextFieldName(
                inner.getBlock(spec.blockId),
                textIdByBlock.get(normalizeArcaHexId(spec.blockId)),
              );
              intent =
                field !== undefined
                  ? { kind: "editText", blockId: spec.blockId, field }
                  : { kind: "editText", blockId: spec.blockId };
            } else {
              intent = { kind: spec.kind, blockId: spec.blockId };
            }
            if (!(await consult(access, intent, spec.blockId))) {
              (spec.kind === "delete" ? refusedDeletes : refusedEdits).add(spec.blockId);
            }
          }
          if (replacement !== null && refusedEdits.has(plan.start.blockId)) {
            throw access.createRefusal(startEditIntent);
          }
          if (replacement !== null && replacement.kind === "blocks" && replacement.blocks.length > 1) {
            const lifecycle = startBlock?.lifecycle;
            if (
              lifecycle !== undefined &&
              lifecycle.state === "attached" &&
              acceptsPastedSiblings(lifecycle.target) &&
              startBlock !== null &&
              textPolicyForBlockType(startBlock.typeId) !== "plain"
            ) {
              for (const fragment of replacement.blocks.slice(1)) {
                const blockSpec = clipboardBlockSpec(fragment);
                const intent: ArcaBlockCommandIntent = {
                  kind: "create",
                  blockId: null,
                  target: lifecycle.target,
                  spec: blockSpec,
                  typeId: blockTypeIdForSpec(blockSpec),
                };
                if (!(await consult(access, intent, null))) {
                  throw access.createRefusal(intent);
                }
              }
            }
          }
          return innerReplace.call(inner, range, replacement, { refusedDeletes, refusedEdits });
        }
      : undefined;

  const applyDocumentRangeMark =
    typeof innerMark === "function"
      ? async (
          range: ArcaDocumentRange,
          request: ArcaDocumentRangeMarkRequest,
        ): Promise<boolean> => {
          const blockIds = documentRangeBlockIds(range);
          const textIdByBlock = buildRangeTextIdByBlock(range);
          const markKey = normalizeArcaMarkKey(request.key);
          const intentForBlock = (blockId: string): ArcaBlockCommandIntent => {
            const field = resolveBlockOwnedTextFieldName(
              inner.getBlock(blockId),
              textIdByBlock.get(normalizeArcaHexId(blockId)),
            );
            return {
              kind: "editText",
              blockId,
              ...(field !== undefined ? { field } : {}),
              markKey,
              markKeys: [markKey],
              markAction: request.mode,
            };
          };
          const refusedEdits = new Set<string>();
          for (const blockId of blockIds) {
            if (!(await consult(access, intentForBlock(blockId), blockId))) {
              refusedEdits.add(blockId);
            }
          }
          if (blockIds.length > 0 && refusedEdits.size === blockIds.length) {
            throw access.createRefusal(intentForBlock(blockIds[0]!));
          }
          return innerMark.call(inner, range, request, { refusedEdits });
        }
      : undefined;

  return { replaceDocumentRange, applyDocumentRangeMark };
}
