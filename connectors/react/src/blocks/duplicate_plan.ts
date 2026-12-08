import {
  createArcaError,
  type BlockRef,
  type CborValue,
  type ComponentReferenceSpec,
  type HostStepCommand,
  type PlacementTarget,
} from "@arca9/collab/client";

import {
  buildRichTextCopySteps,
  countUnicodeScalars,
  textPolicyForBlockType,
  type ResolvedArcaPlacement,
} from "./editor_commands";
import {
  getBlockSortedSlotNames,
  normalizeArcaHexId,
  type ArcaBlockNodeSnapshot,
  type ArcaTextNodeSnapshot,
} from "./types";

const HEX_ID_PATTERN = /^[0-9a-f]{32}$/;

function compareStrings(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** The one owned text of a block to copy. `snapshot` is `null` when the source text is not loaded (the copy keeps an empty text). */
export interface ArcaDuplicateTextPlan {
  readonly fieldName: string;
  readonly snapshot: ArcaTextNodeSnapshot | null;
}

export interface ArcaDuplicateMapEntry {
  readonly field: string;
  readonly key: string;
  readonly value: CborValue;
}

/** One block of the subtree to copy, described with source ids only. */
export interface ArcaDuplicateNode {
  readonly sourceId: string;
  readonly parentSourceId: string | null;
  readonly slot: string | null;
  readonly typeId: string;
  readonly schemaVersion: number;
  readonly initialFields: ReadonlyArray<readonly [string, CborValue]>;
  readonly references: ReadonlyArray<readonly [string, ComponentReferenceSpec]>;
  readonly mapEntries: readonly ArcaDuplicateMapEntry[];
  readonly text: ArcaDuplicateTextPlan | null;
}

/** Pre-order list of the subtree: a parent always precedes its children, siblings keep their slot order. */
export interface ArcaDuplicatePlan {
  readonly rootSourceId: string;
  readonly nodes: readonly ArcaDuplicateNode[];
}

/** The identity the runtime gave to the copy of one source block. */
export interface ArcaDuplicateCreated {
  readonly componentId: string;
  readonly textId: string | null;
}

export interface ArcaDuplicateAttachment {
  readonly sourceId: string;
  readonly target: PlacementTarget;
  readonly before: BlockRef;
  readonly after: BlockRef;
}

/**
 * Reads the attached subtree of `rootBlockId` into a plan. Value fields become initial fields (immutable fields included, they
 * can only be set at creation), reference fields are copied as they are, map fields become `setField` entries, the owned text
 * is copied with its marks and inline atoms. Tombstoned or detached children are skipped.
 * Throws `{code: "InvalidRange"}` when the root is not an attached block and `{code: "Structural"}` for a block that owns
 * more than one text (the runtime reports created texts without their field name) or a subtree that repeats a block.
 */
export function planBlockDuplicate(
  rootBlockId: string,
  getBlock: (blockId: string) => ArcaBlockNodeSnapshot | null,
  getText: (textId: string) => ArcaTextNodeSnapshot | null,
): ArcaDuplicatePlan {
  const rootId = normalizeArcaHexId(rootBlockId);
  const root = getBlock(rootId);
  if (root === null || root.lifecycle.state !== "attached") {
    throw createArcaError("InvalidRange", `Block ${rootId} is not an attached block`);
  }
  const nodes: ArcaDuplicateNode[] = [];
  const visited = new Set<string>();

  const visit = (
    block: ArcaBlockNodeSnapshot,
    parentSourceId: string | null,
    slot: string | null,
  ): void => {
    if (visited.has(block.id)) {
      throw createArcaError(
        "Structural",
        `Block ${block.id} appears twice in the subtree of ${rootId}`,
      );
    }
    visited.add(block.id);

    const initialFields: Array<readonly [string, CborValue]> = [];
    const references: Array<readonly [string, ComponentReferenceSpec]> = [];
    const mapEntries: ArcaDuplicateMapEntry[] = [];
    const ownedTexts: Array<{ readonly fieldName: string; readonly textId: string }> = [];
    for (const name of Array.from(block.fields.keys()).sort(compareStrings)) {
      const field = block.fields.get(name);
      if (field === undefined) {
        continue;
      }
      switch (field.kind) {
        case "value":
          if (field.isSet) {
            initialFields.push([name, field.value]);
          }
          break;
        case "map":
          for (const key of Array.from(field.entries.keys()).sort(compareStrings)) {
            const value = field.entries.get(key);
            if (value !== undefined) {
              mapEntries.push({ field: name, key, value });
            }
          }
          break;
        case "reference":
          references.push([
            name,
            Object.freeze({
              targetScopeIdHex: field.reference.targetScopeIdHex,
              targetComponentIdHex: field.reference.targetComponentIdHex,
            }),
          ]);
          break;
        case "ownedText":
          ownedTexts.push({
            fieldName: name,
            textId: normalizeArcaHexId(field.textIdHex),
          });
          break;
      }
    }
    if (ownedTexts.length > 1) {
      throw createArcaError(
        "Structural",
        `duplicateBlock does not support ${block.typeId} ${block.id}: it owns ${ownedTexts.length} text fields`,
      );
    }
    const owned = ownedTexts[0];
    nodes.push(
      Object.freeze({
        sourceId: block.id,
        parentSourceId,
        slot,
        typeId: block.typeId,
        schemaVersion: block.schemaVersion,
        initialFields: Object.freeze(initialFields),
        references: Object.freeze(references),
        mapEntries: Object.freeze(mapEntries),
        text:
          owned === undefined
            ? null
            : Object.freeze({ fieldName: owned.fieldName, snapshot: getText(owned.textId) }),
      }),
    );

    for (const slotName of getBlockSortedSlotNames(block)) {
      for (const rawChildId of block.slots.get(slotName) ?? []) {
        const child = getBlock(normalizeArcaHexId(rawChildId));
        if (child !== null && child.lifecycle.state === "attached") {
          visit(child, block.id, slotName);
        }
      }
    }
  };

  visit(root, null, null);
  return Object.freeze({ rootSourceId: rootId, nodes: Object.freeze(nodes) });
}

/** Renames a slot of the form `family:<componentId>` when `<componentId>` belongs to the copied subtree. Other names are unchanged. */
export function remapDuplicateSlotName(
  slot: string,
  idMap: ReadonlyMap<string, string>,
): string {
  const colon = slot.indexOf(":");
  if (colon < 0) {
    return slot;
  }
  const suffix = slot.slice(colon + 1);
  const mapped = HEX_ID_PATTERN.test(suffix) ? idMap.get(suffix) : undefined;
  return mapped === undefined ? slot : `${slot.slice(0, colon + 1)}${mapped}`;
}

/** Renames a map key that is the id of a block of the copied subtree. Other keys are unchanged. */
export function remapDuplicateMapKey(
  key: string,
  idMap: ReadonlyMap<string, string>,
): string {
  const mapped = HEX_ID_PATTERN.test(key) ? idMap.get(key) : undefined;
  return mapped === undefined ? key : mapped;
}

/** Source block id -> id of its copy, for every node of the plan. Throws `{code: "Structural"}` for a node without a created identity. */
export function buildArcaDuplicateIdMap(
  plan: ArcaDuplicatePlan,
  created: ReadonlyMap<string, ArcaDuplicateCreated>,
): Map<string, string> {
  const idMap = new Map<string, string>();
  for (const node of plan.nodes) {
    const made = created.get(node.sourceId);
    if (made === undefined) {
      throw createArcaError(
        "Structural",
        `duplicateBlock: no created identity for block ${node.sourceId}`,
      );
    }
    idMap.set(node.sourceId, normalizeArcaHexId(made.componentId));
  }
  return idMap;
}

/**
 * The placement of every copy, parents first. The root goes to `rootPlacement`; every other block goes to the slot of its
 * copied parent (slot families renamed through the id map), after the copy of its previous sibling.
 */
export function buildArcaDuplicateAttachments(
  plan: ArcaDuplicatePlan,
  created: ReadonlyMap<string, ArcaDuplicateCreated>,
  rootPlacement: ResolvedArcaPlacement,
): ArcaDuplicateAttachment[] {
  const idMap = buildArcaDuplicateIdMap(plan, created);
  const lastInSlot = new Map<string, string>();
  const attachments: ArcaDuplicateAttachment[] = [];
  for (const node of plan.nodes) {
    if (node.parentSourceId === null) {
      attachments.push({
        sourceId: node.sourceId,
        target: rootPlacement.target,
        before: rootPlacement.before,
        after: rootPlacement.after,
      });
      continue;
    }
    const parentCopyId = idMap.get(node.parentSourceId);
    const ownCopyId = idMap.get(node.sourceId);
    if (parentCopyId === undefined || ownCopyId === undefined) {
      throw createArcaError(
        "Structural",
        `duplicateBlock: block ${node.sourceId} has no copied parent`,
      );
    }
    const slotName = remapDuplicateSlotName(node.slot ?? "", idMap);
    const slotKey = `${parentCopyId}\u0000${slotName}`;
    const previous = lastInSlot.get(slotKey);
    attachments.push({
      sourceId: node.sourceId,
      target: { kind: "slot", parentIdHex: parentCopyId, slot: slotName },
      before:
        previous === undefined
          ? { kind: "start" }
          : { kind: "component", componentIdHex: previous },
      after: { kind: "end" },
    });
    lastInSlot.set(slotKey, ownCopyId);
  }
  return attachments;
}

/**
 * Every step that follows the `createComponent` steps, in the order the runtime needs: attach every copy (parents first), write
 * the map entries (keys renamed through the id map), then copy the texts with their marks and inline atoms.
 */
export function buildArcaDuplicatePostSteps(
  plan: ArcaDuplicatePlan,
  created: ReadonlyMap<string, ArcaDuplicateCreated>,
  rootPlacement: ResolvedArcaPlacement,
): HostStepCommand[] {
  const idMap = buildArcaDuplicateIdMap(plan, created);
  const steps: HostStepCommand[] = [];
  for (const attachment of buildArcaDuplicateAttachments(plan, created, rootPlacement)) {
    const copyId = idMap.get(attachment.sourceId);
    if (copyId === undefined) {
      continue;
    }
    steps.push({
      kind: "attachComponent",
      componentIdHex: copyId,
      target: attachment.target,
      before: attachment.before,
      after: attachment.after,
    });
  }
  for (const node of plan.nodes) {
    const copyId = idMap.get(node.sourceId);
    if (copyId === undefined) {
      continue;
    }
    for (const entry of node.mapEntries) {
      steps.push({
        kind: "setField",
        componentIdHex: copyId,
        field: entry.field,
        key: remapDuplicateMapKey(entry.key, idMap),
        value: { kind: "set", value: entry.value },
      });
    }
  }
  for (const node of plan.nodes) {
    if (node.text === null || node.text.snapshot === null) {
      continue;
    }
    const snapshot = node.text.snapshot;
    if (snapshot.visibleText.length === 0) {
      continue;
    }
    const made = created.get(node.sourceId);
    if (made === undefined || made.textId === null) {
      throw createArcaError(
        "Structural",
        `duplicateBlock: ${node.typeId} ${node.sourceId} created no owned text`,
      );
    }
    steps.push(
      ...buildRichTextCopySteps(
        snapshot,
        0,
        countUnicodeScalars(snapshot.visibleText),
        made.textId,
        0,
        textPolicyForBlockType(node.typeId),
      ),
    );
  }
  return steps;
}
