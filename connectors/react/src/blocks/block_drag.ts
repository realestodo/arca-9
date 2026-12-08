import type { BlockRef, PlacementTarget } from "@arca9/collab/client";

import type { ArcaBlockDataSource } from "./data_source";
import type {
  ArcaBlockDragSession,
  ArcaBlockDropIndicator,
  ArcaBlockDropPlacement,
  ArcaBlockDropPosition,
  ArcaControllerViewBindings,
  ArcaDropRefusalReason,
} from "./editor_controller";
import { reportArcaCommandError } from "./command_refusal";
import type { ArcaEditorRect } from "./rich_text_dom";
import { normalizeArcaHexId, type ArcaBlockActions } from "./types";

/** Read surface of a block data source needed to resolve and plan drops. */
export type ArcaBlockDropReader = Pick<
  ArcaBlockDataSource,
  "getBlock" | "getRootChildren" | "getSlotChildren"
>;

/** One block frame that can anchor a drop, measured in client coordinates. */
export interface ArcaBlockDropCandidate {
  readonly blockId: string;
  readonly top: number;
  readonly bottom: number;
}

/** Engine-ready move computed from a drop placement. */
export interface ArcaBlockMovePlan {
  readonly target: PlacementTarget;
  readonly before: BlockRef;
  readonly after: BlockRef;
  /** Insertion index among the target's children once the dragged block is removed from them. */
  readonly index: number;
  /** `true` when the dragged block already sits exactly there. */
  readonly isNoop: boolean;
}

// MARK: - Pure helpers

/** The upper half of a block is `"before"`, the lower half `"after"`. */
export function computeBlockDropPosition(
  top: number,
  height: number,
  clientY: number,
): ArcaBlockDropPosition {
  return clientY < top + height / 2 ? "before" : "after";
}

/**
 * Picks the candidate nearest to `clientY` (distance 0 when inside it; the first one wins a tie) and the
 * half of it the pointer is on. `null` when there is no candidate.
 */
export function pickNearestBlockByY(
  candidates: readonly ArcaBlockDropCandidate[],
  clientY: number,
): { readonly blockId: string; readonly position: ArcaBlockDropPosition } | null {
  let best: ArcaBlockDropCandidate | null = null;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const candidate of candidates) {
    const distance =
      clientY < candidate.top
        ? candidate.top - clientY
        : clientY > candidate.bottom
          ? clientY - candidate.bottom
          : 0;
    if (distance < bestDistance) {
      best = candidate;
      bestDistance = distance;
    }
  }
  if (best === null) {
    return null;
  }
  return {
    blockId: best.blockId,
    position: computeBlockDropPosition(best.top, best.bottom - best.top, clientY),
  };
}

/** `true` when a drag payload type list contains `"Files"` (works for arrays and for array-likes such as `DOMStringList`). */
export function hasFilesInDragTypes(types: ArrayLike<string> | null | undefined): boolean {
  if (types === null || types === undefined) {
    return false;
  }
  for (let i = 0; i < types.length; i += 1) {
    if (types[i] === "Files") {
      return true;
    }
  }
  return false;
}

/** `true` when an HTML drag payload contains an `<img` element. */
export function htmlContainsImage(html: string): boolean {
  return /<img[\s/>]/i.test(html);
}

function freshTarget(target: PlacementTarget): PlacementTarget {
  return target.kind === "scopeRoot"
    ? { kind: "scopeRoot" }
    : { kind: "slot", parentIdHex: normalizeArcaHexId(target.parentIdHex), slot: target.slot };
}

function sameTarget(a: PlacementTarget, b: PlacementTarget): boolean {
  if (a.kind === "scopeRoot") {
    return b.kind === "scopeRoot";
  }
  return b.kind === "slot" && a.parentIdHex === b.parentIdHex && a.slot === b.slot;
}

function readTargetChildren(
  reader: ArcaBlockDropReader,
  target: PlacementTarget,
): readonly string[] {
  return target.kind === "scopeRoot"
    ? reader.getRootChildren()
    : reader.getSlotChildren(target.parentIdHex, target.slot);
}

/** `true` when `candidateId` is `ancestorId` itself or lives anywhere below it. */
export function isBlockInSubtree(
  reader: ArcaBlockDropReader,
  candidateId: string,
  ancestorId: string,
): boolean {
  const ancestor = normalizeArcaHexId(ancestorId);
  let current = normalizeArcaHexId(candidateId);
  for (let depth = 0; depth < 512; depth += 1) {
    if (current === ancestor) {
      return true;
    }
    const block = reader.getBlock(current);
    if (block === null || block.lifecycle.state !== "attached") {
      return false;
    }
    const target = block.lifecycle.target;
    if (target.kind !== "slot") {
      return false;
    }
    current = normalizeArcaHexId(target.parentIdHex);
  }
  return false;
}

/**
 * Computes the insertion index and the `before`/`after` neighbours for moving `draggedId` next to
 * `referenceId` inside `siblingIds` (the target's child list, which may or may not contain the dragged
 * block). Neighbours are taken from the list WITHOUT the dragged block, exactly like
 * `computeMoveByDeltaNeighbors`. `referenceId === null` appends. Returns `null` when the reference is
 * the dragged block or is not in the list.
 */
export function planBlockMoveNeighbors(
  siblingIds: readonly string[],
  draggedId: string,
  referenceId: string | null,
  position: ArcaBlockDropPosition,
): {
  readonly index: number;
  readonly before: BlockRef;
  readonly after: BlockRef;
  readonly isNoop: boolean;
} | null {
  const dragged = normalizeArcaHexId(draggedId);
  const all = siblingIds.map(normalizeArcaHexId);
  const others = all.filter((id) => id !== dragged);
  let index: number;
  if (referenceId === null) {
    index = others.length;
  } else {
    const reference = normalizeArcaHexId(referenceId);
    if (reference === dragged) {
      return null;
    }
    const referenceIndex = others.indexOf(reference);
    if (referenceIndex < 0) {
      return null;
    }
    index = position === "before" ? referenceIndex : referenceIndex + 1;
  }
  const previous = index > 0 ? others[index - 1] : undefined;
  const next = index < others.length ? others[index] : undefined;
  return {
    index,
    before:
      previous !== undefined
        ? { kind: "component", componentIdHex: previous }
        : { kind: "start" },
    after:
      next !== undefined ? { kind: "component", componentIdHex: next } : { kind: "end" },
    isNoop: all.indexOf(dragged) === index,
  };
}

/**
 * Turns a drop placement into an engine move for `draggedBlockId`, re-reading the live document: the
 * target comes from the anchor block's current parent, the neighbours from the current child list.
 * `null` when the dragged or the anchor block is not attached, or when the anchor lies inside the
 * dragged block (a block can never move into itself).
 */
export function planArcaBlockMove(
  reader: ArcaBlockDropReader,
  draggedBlockId: string,
  placement: ArcaBlockDropPlacement,
): ArcaBlockMovePlan | null {
  const dragged = normalizeArcaHexId(draggedBlockId);
  const draggedBlock = reader.getBlock(dragged);
  if (draggedBlock === null || draggedBlock.lifecycle.state !== "attached") {
    return null;
  }
  let target: PlacementTarget;
  if (placement.blockId === null) {
    target = freshTarget(placement.target);
    if (target.kind === "slot" && isBlockInSubtree(reader, target.parentIdHex, dragged)) {
      return null;
    }
  } else {
    const reference = reader.getBlock(normalizeArcaHexId(placement.blockId));
    if (reference === null || reference.lifecycle.state !== "attached") {
      return null;
    }
    if (isBlockInSubtree(reader, reference.id, dragged)) {
      return null;
    }
    target = freshTarget(reference.lifecycle.target);
  }
  const neighbors = planBlockMoveNeighbors(
    readTargetChildren(reader, target),
    dragged,
    placement.blockId,
    placement.position,
  );
  if (neighbors === null) {
    return null;
  }
  return {
    target,
    before: neighbors.before,
    after: neighbors.after,
    index: neighbors.index,
    isNoop: neighbors.isNoop,
  };
}

// MARK: - DOM resolution

function rectOfElement(element: Element): ArcaEditorRect {
  const rect = element.getBoundingClientRect();
  return {
    top: rect.top,
    left: rect.left,
    right: rect.right,
    bottom: rect.bottom,
    width: rect.width,
    height: rect.height,
  };
}

/** A block frame is a block root element: a direct child of a slot element or of the document container. */
function isSlotOrRootChild(element: Element, container: Element): boolean {
  const parent = element.parentElement;
  if (parent === null) {
    return false;
  }
  return parent === container || parent.hasAttribute("data-arca-slot");
}

function findChildFrame(parent: Element, blockId: string): Element | null {
  for (let i = 0; i < parent.children.length; i += 1) {
    const child = parent.children[i];
    if (child !== undefined && child.getAttribute("data-arca-block-id") === blockId) {
      return child;
    }
  }
  return null;
}

function elementOfEventTarget(target: EventTarget | null): Element | null {
  if (target === null) {
    return null;
  }
  const node = target as Node;
  if (typeof node.nodeType !== "number") {
    return null;
  }
  if (node.nodeType === 1) {
    return node as Element;
  }
  return node.parentElement;
}

export interface ArcaBlockDropResolveInput {
  readonly container: Element;
  readonly reader: ArcaBlockDropReader;
  /** The element under the pointer. */
  readonly hit: Element | null;
  readonly clientY: number;
  /** The dragged block: a hit inside it resolves to `null`, and it is never an anchor. */
  readonly excludeBlockId: string | null;
}

/**
 * Resolves the drop placement under a pointer. The anchor is the nearest ancestor of `hit` that is a
 * block frame (a `data-arca-block-id` element that is a direct child of a `data-arca-slot` element or of
 * `container`); the position is `"before"` in its upper half and `"after"` in its lower half. When no
 * frame is on the path (a gap, padding) the nearest block of the nearest slot (or of the scope root) by
 * vertical distance is used; with no block at all `blockId` is `null`. `null` when `hit` is outside
 * `container` or inside the excluded block.
 */
export function resolveArcaBlockDropAt(
  input: ArcaBlockDropResolveInput,
): ArcaBlockDropIndicator | null {
  const { container, reader, hit, clientY } = input;
  if (hit === null || !container.contains(hit)) {
    return null;
  }
  const excluded =
    input.excludeBlockId === null ? null : normalizeArcaHexId(input.excludeBlockId);

  let frame: Element | null = null;
  for (
    let node: Element | null = hit;
    node !== null && node !== container;
    node = node.parentElement
  ) {
    const rawId = node.getAttribute("data-arca-block-id");
    if (rawId === null) {
      continue;
    }
    if (excluded !== null && normalizeArcaHexId(rawId) === excluded) {
      return null;
    }
    if (frame === null && isSlotOrRootChild(node, container)) {
      frame = node;
    }
  }

  if (frame !== null) {
    const blockId = normalizeArcaHexId(frame.getAttribute("data-arca-block-id") ?? "");
    const block = reader.getBlock(blockId);
    if (block === null || block.lifecycle.state !== "attached") {
      return null;
    }
    const target = freshTarget(block.lifecycle.target);
    const siblings = readTargetChildren(reader, target).map(normalizeArcaHexId);
    const siblingIndex = siblings.indexOf(blockId);
    if (siblingIndex < 0) {
      return null;
    }
    const rect = rectOfElement(frame);
    const position = computeBlockDropPosition(rect.top, rect.height, clientY);
    return {
      blockId,
      position,
      target,
      index: position === "before" ? siblingIndex : siblingIndex + 1,
      rect,
    };
  }

  let slotElement: Element | null = null;
  for (
    let node: Element | null = hit;
    node !== null && node !== container;
    node = node.parentElement
  ) {
    if (node.hasAttribute("data-arca-slot")) {
      slotElement = node;
      break;
    }
  }
  let parentElement: Element = container;
  let target: PlacementTarget = { kind: "scopeRoot" };
  if (slotElement !== null) {
    const parentId = slotElement.getAttribute("data-arca-slot-parent");
    const slotName = slotElement.getAttribute("data-arca-slot");
    if (parentId === null || slotName === null) {
      return null;
    }
    parentElement = slotElement;
    target = { kind: "slot", parentIdHex: normalizeArcaHexId(parentId), slot: slotName };
  }

  const children = readTargetChildren(reader, target).map(normalizeArcaHexId);
  const candidates: ArcaBlockDropCandidate[] = [];
  const rects = new Map<string, ArcaEditorRect>();
  for (const childId of children) {
    if (excluded !== null && childId === excluded) {
      continue;
    }
    const childFrame = findChildFrame(parentElement, childId);
    if (childFrame === null) {
      continue;
    }
    const childRect = rectOfElement(childFrame);
    rects.set(childId, childRect);
    candidates.push({ blockId: childId, top: childRect.top, bottom: childRect.bottom });
  }
  const picked = pickNearestBlockByY(candidates, clientY);
  if (picked === null) {
    return {
      blockId: null,
      position: "after",
      target,
      index: children.length,
      rect: rectOfElement(parentElement),
    };
  }
  const pickedRect = rects.get(picked.blockId);
  const pickedIndex = children.indexOf(picked.blockId);
  if (pickedRect === undefined || pickedIndex < 0) {
    return null;
  }
  return {
    blockId: picked.blockId,
    position: picked.position,
    target,
    index: picked.position === "before" ? pickedIndex : pickedIndex + 1,
    rect: pickedRect,
  };
}

// MARK: - Block drag session

export interface ArcaBlockDragSessionInput {
  readonly blockId: string;
  readonly getContainer: () => HTMLElement | null;
  readonly getBindings: () => ArcaControllerViewBindings | null;
  readonly publishIndicator: (indicator: ArcaBlockDropIndicator | null) => void;
  readonly onEnd: () => void;
}

function sameIndicator(
  a: ArcaBlockDropIndicator | null,
  b: ArcaBlockDropIndicator | null,
): boolean {
  if (a === null || b === null) {
    return a === b;
  }
  return (
    a.blockId === b.blockId &&
    a.position === b.position &&
    a.index === b.index &&
    sameTarget(a.target, b.target) &&
    a.rect.top === b.rect.top &&
    a.rect.left === b.rect.left &&
    a.rect.width === b.rect.width &&
    a.rect.height === b.rect.height
  );
}

/**
 * Creates the headless drag session behind `ArcaEditorController.startBlockDrag`. The session reads
 * the container and the bindings lazily, so it follows a view that re-renders. It owns no listeners.
 */
export function createArcaBlockDragSession(
  input: ArcaBlockDragSessionInput,
): ArcaBlockDragSession {
  const blockId = normalizeArcaHexId(input.blockId);
  const initialBindings = input.getBindings();
  const initialBlock =
    initialBindings === null ? null : initialBindings.dataSource.getBlock(blockId);
  let active = initialBlock !== null && initialBlock.lifecycle.state === "attached";
  let last: ArcaBlockDropIndicator | null = null;

  const setLast = (next: ArcaBlockDropIndicator | null): void => {
    if (sameIndicator(last, next)) {
      return;
    }
    last = next;
    input.publishIndicator(next);
  };

  const end = (): void => {
    if (!active) {
      return;
    }
    active = false;
    setLast(null);
    input.onEnd();
  };

  return {
    blockId,
    get isActive(): boolean {
      return active;
    },
    updatePointer(clientX: number, clientY: number): ArcaBlockDropIndicator | null {
      if (!active) {
        return null;
      }
      const container = input.getContainer();
      const bindings = input.getBindings();
      if (container === null || bindings === null) {
        setLast(null);
        return null;
      }
      const doc = container.ownerDocument;
      const hit =
        typeof doc.elementFromPoint === "function"
          ? doc.elementFromPoint(clientX, clientY)
          : null;
      const resolved = resolveArcaBlockDropAt({
        container,
        reader: bindings.dataSource,
        hit,
        clientY,
        excludeBlockId: blockId,
      });
      setLast(resolved);
      return resolved;
    },
    async drop(): Promise<boolean> {
      if (!active) {
        return false;
      }
      const placement = last;
      const bindings = input.getBindings();
      end();
      if (placement === null || bindings === null) {
        return false;
      }
      const plan = planArcaBlockMove(bindings.dataSource, blockId, placement);
      if (plan === null) {
        return false;
      }
      if (plan.isNoop) {
        return true;
      }
      try {
        await bindings.dataSource.moveBlock(blockId, plan.target, plan.before, plan.after);
        return true;
      } catch (error) {
        reportArcaCommandError(bindings.getActions(), error);
        return false;
      }
    },
    cancel(): void {
      end();
    },
  };
}

// MARK: - Drop listeners of an editable view

export interface ArcaDropListenerInput {
  readonly container: HTMLElement;
  readonly dataSource: ArcaBlockDataSource;
  readonly getActions: () => ArcaBlockActions;
}

function collectDroppedFiles(transfer: DataTransfer): File[] {
  const files: File[] = [];
  const list = transfer.files;
  if (list !== null && list !== undefined && list.length > 0) {
    for (let i = 0; i < list.length; i += 1) {
      const file = list[i];
      if (file) {
        files.push(file);
      }
    }
    return files;
  }
  const items = transfer.items;
  if (items !== null && items !== undefined) {
    for (let i = 0; i < items.length; i += 1) {
      const item = items[i];
      if (item && item.kind === "file") {
        const file = item.getAsFile();
        if (file) {
          files.push(file);
        }
      }
    }
  }
  return files;
}

/**
 * Installs the capture-phase `dragover`, `drop` and `dragstart` listeners of an editable
 * `ArcaDocumentView` and returns the function that removes them.
 * - `dragover` with `Files`: default prevented, so the drop is accepted and the browser never navigates.
 * - `drop` with `Files`: default prevented, placement resolved from the event target, `onDropFiles` called.
 * - `drop` without `Files` whose `text/html` contains an image: default prevented, `onDropRefused("html-image")`.
 * - `dragstart` inside an editor: default prevented (a dragged text range is not modelled); selecting
 *   text with the mouse never raises `dragstart` and is not affected.
 */
export function installArcaDropListeners(input: ArcaDropListenerInput): () => void {
  const { container, dataSource, getActions } = input;

  const reportError = (error: unknown): void => {
    reportArcaCommandError(getActions(), error);
  };

  const refuse = (reason: ArcaDropRefusalReason): void => {
    const actions = getActions();
    try {
      actions.onDropRefused?.(reason);
    } catch (error) {
      actions.onError?.(error);
    }
  };

  const handleDragOver = (rawEvent: Event): void => {
    const event = rawEvent as DragEvent;
    const transfer = event.dataTransfer;
    if (!transfer || !hasFilesInDragTypes(transfer.types)) {
      return;
    }
    event.preventDefault();
    try {
      transfer.dropEffect = "copy";
    } catch {
      // Some engines refuse to assign dropEffect on a constructed DataTransfer.
    }
  };

  const handleDrop = (rawEvent: Event): void => {
    const event = rawEvent as DragEvent;
    const transfer = event.dataTransfer;
    if (!transfer) {
      return;
    }
    if (hasFilesInDragTypes(transfer.types)) {
      event.preventDefault();
      const files = collectDroppedFiles(transfer);
      if (files.length === 0) {
        return;
      }
      const resolution = resolveArcaBlockDropAt({
        container,
        reader: dataSource,
        hit: elementOfEventTarget(event.target),
        clientY: event.clientY,
        excludeBlockId: null,
      });
      if (resolution === null) {
        refuse("no-target");
        return;
      }
      const placement: ArcaBlockDropPlacement = {
        blockId: resolution.blockId,
        position: resolution.position,
        target: resolution.target,
        index: resolution.index,
      };
      const actions = getActions();
      void (async () => {
        try {
          await actions.onDropFiles?.(files, placement);
        } catch (error) {
          reportError(error);
        }
      })();
      return;
    }
    let html = "";
    try {
      html = transfer.getData("text/html");
    } catch {
      html = "";
    }
    if (html.length > 0 && htmlContainsImage(html)) {
      event.preventDefault();
      refuse("html-image");
    }
  };

  const handleDragStart = (event: Event): void => {
    const element = elementOfEventTarget(event.target);
    if (element === null || !container.contains(element)) {
      return;
    }
    if (element.closest('[data-arca-rich-editor="true"]') !== null) {
      event.preventDefault();
    }
  };

  container.addEventListener("dragover", handleDragOver, true);
  container.addEventListener("drop", handleDrop, true);
  container.addEventListener("dragstart", handleDragStart, true);
  return () => {
    container.removeEventListener("dragover", handleDragOver, true);
    container.removeEventListener("drop", handleDrop, true);
    container.removeEventListener("dragstart", handleDragStart, true);
  };
}
