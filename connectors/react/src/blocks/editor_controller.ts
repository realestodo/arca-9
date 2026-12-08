import type { CborValue, MarkBoundaryMode } from "@arca9/collab/client";

import type {
  ArcaBlockCreateSpec,
  ArcaConvertBlockResult,
  ArcaCreatedBlockResult,
} from "./editor_commands";
import type { ArcaEditorRect } from "./rich_text_dom";
import {
  buildDocumentRange,
  createDocumentSelectionState,
  sameDocumentSelectionState,
  type ArcaDocumentRange,
  type ArcaDocumentSelection,
  type ArcaDocumentSelectionState,
  type ArcaOrderedEditorRef,
} from "./document_selection";
import { createArcaBlockDragSession } from "./block_drag";
import type { ArcaBlockDataSource } from "./data_source";
import { normalizeArcaHexId, type ArcaBlockActions } from "./types";
import type { PlacementTarget } from "@arca9/collab/client";

/** Snapshot of active rich-text formatting marks at the current selection or collapsed caret. */
export interface ArcaActiveMarksSnapshot {
  readonly bold: boolean;
  readonly italic: boolean;
  readonly underline: boolean;
  readonly strikethrough: boolean;
  readonly code: boolean;
  readonly superscript: boolean;
  readonly subscript: boolean;
  readonly kbd: boolean;
  readonly highlight: boolean;
  readonly color: string | null;
  readonly background: string | null;
  readonly fontSize: string | null;
  readonly fontFamily: string | null;
  readonly linkUrl: string | null;
  readonly comment: string | boolean | null;
}

/** Headless selection payload emitted by `onSelectionChange` and `ArcaEditorController`. */
export interface ArcaEditorSelectionState {
  readonly blockId: string | null;
  readonly textId: string;
  readonly startUtf16: number;
  readonly endUtf16: number;
  readonly startScalar: number;
  readonly endScalar: number;
  readonly isCollapsed: boolean;
  readonly activeMarks: ArcaActiveMarksSnapshot;
  readonly activeLinkHref: string | null;
  readonly boundingRect: ArcaEditorRect | null;
}

/** Headless `/` slash trigger event emitted by `onSlashTrigger` and `ArcaEditorController`. */
export interface ArcaSlashTriggerEvent {
  readonly blockId: string;
  readonly textId: string;
  readonly query: string;
  readonly triggerStartUtf16: number;
  readonly triggerEndUtf16: number;
  readonly boundingRect: ArcaEditorRect | null;
  readonly dismiss: () => void;
  /**
   * Sticky dismissal that also undoes the opening keystroke: closes the menu, keeps it closed while
   * the caret stays inside the same trigger token, and removes the `/` character when the query is
   * empty (one text replacement). Does nothing when this trigger is no longer open.
   */
  readonly cancel: () => void;
  readonly replaceTriggerWithBlock: (
    spec: ArcaBlockCreateSpec,
  ) => Promise<ArcaCreatedBlockResult | ArcaConvertBlockResult | null>;
}

/** Headless `@` mention trigger event emitted by `onMentionTrigger` and `ArcaEditorController`. */
export interface ArcaMentionTriggerEvent {
  readonly blockId: string | null;
  readonly textId: string;
  readonly query: string;
  readonly triggerStartUtf16: number;
  readonly triggerEndUtf16: number;
  readonly boundingRect: ArcaEditorRect | null;
  readonly dismiss: () => void;
  /**
   * Sticky dismissal that also undoes the opening keystroke: closes the menu, keeps it closed while
   * the caret stays inside the same trigger token, and removes the `@` character when the query is
   * empty (one text replacement). Does nothing when this trigger is no longer open.
   */
  readonly cancel: () => void;
  readonly insertMention: (ref: string, label?: string) => Promise<void>;
}

/** Caret/selection context delivered to `onPasteFiles` and `onPasteUrl`. */
export interface ArcaBlockPasteLocation {
  readonly blockId: string | null;
  readonly textId: string;
  readonly startUtf16: number;
  readonly endUtf16: number;
  readonly startScalar: number;
  readonly endScalar: number;
}

/** Imperative registration handle for one mounted editable text block. */
export interface ArcaMountedEditorHandle {
  readonly textId: string;
  readonly blockId: string | null;
  readonly getElement: () => HTMLElement | null;
  readonly focusAt: (utf16Offset: number | "start" | "end") => void;
  readonly toggleMark: (
    key: string,
    value?: CborValue | boolean | string | null,
    boundaryMode?: MarkBoundaryMode,
  ) => Promise<boolean>;
  readonly setMark: (
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ) => Promise<void>;
  readonly clearMark: (
    key: string,
    boundaryMode?: MarkBoundaryMode,
  ) => Promise<void>;
  readonly dismissTriggers: () => void;
}

/** Keys an open slash or mention menu may claim from the editor through `ArcaBlockActions.onTriggerKeyDown`. */
export type ArcaTriggerKey = "Enter" | "ArrowUp" | "ArrowDown" | "Tab" | "Escape";

/**
 * Payload of `ArcaBlockActions.onTriggerKeyDown`. `trigger` is the open trigger owned by the focused
 * editor; `event` is the native `keydown` (the host may inspect `shiftKey`).
 */
export type ArcaTriggerKeyDownInput =
  | {
      readonly kind: "slash";
      readonly key: ArcaTriggerKey;
      readonly event: KeyboardEvent;
      readonly trigger: ArcaSlashTriggerEvent;
    }
  | {
      readonly kind: "mention";
      readonly key: ArcaTriggerKey;
      readonly event: KeyboardEvent;
      readonly trigger: ArcaMentionTriggerEvent;
    };

/** Options of the `@` mention trigger (`ArcaDocumentViewProps.mentionTrigger`). */
export interface ArcaMentionTriggerOptions {
  /** Characters, besides the start of the text and whitespace, that may precede `@`. Default: none. */
  readonly boundaryChars?: string;
  /** When `true`, `insertMention` appends one space after the atom, in the same transaction, and puts the caret after it. */
  readonly appendSpace?: boolean;
}

const EMPTY_MENTION_TRIGGER_OPTIONS: ArcaMentionTriggerOptions = Object.freeze({});

/** Which half of a block a drop lands on: the upper half is `"before"`, the lower half `"after"`. */
export type ArcaBlockDropPosition = "before" | "after";

/**
 * Where a dropped file or a dragged block lands. `blockId` is the block the drop is anchored on (the
 * block under the pointer) and is `null` only when the target has no other block to anchor on.
 * `target` and `index` are the slot (or the scope root) and the position in its child list at the
 * moment of the drop; `index` is information: it becomes stale as soon as the document changes, so a
 * host creating a block later should use `{ afterBlockId }` or `{ beforeBlockId }` with `blockId`.
 */
export interface ArcaBlockDropPlacement {
  readonly blockId: string | null;
  readonly position: ArcaBlockDropPosition;
  readonly target: PlacementTarget;
  readonly index: number;
}

/** A placement plus the client rectangle of its anchor block (or of the empty target) for drawing the drop line. */
export interface ArcaBlockDropIndicator extends ArcaBlockDropPlacement {
  readonly rect: ArcaEditorRect;
}

/** Why `ArcaBlockActions.onDropRefused` was called. */
export type ArcaDropRefusalReason = "html-image" | "no-target";

/**
 * Headless block drag started by `ArcaEditorController.startBlockDrag`. The host decides what starts
 * a drag (for example the `pointerdown` of its own handle) and feeds the pointer: call `updatePointer`
 * on every pointer move and `drop()` (or `cancel()`) on release. A session whose block is not attached
 * is inert: `isActive` is `false`, `updatePointer` returns `null` and `drop()` resolves `false`.
 */
export interface ArcaBlockDragSession {
  readonly blockId: string;
  readonly isActive: boolean;
  updatePointer(clientX: number, clientY: number): ArcaBlockDropIndicator | null;
  /** Moves the block to the last resolved placement through `dataSource.moveBlock`; resolves `false` when nothing moved or the move was refused. */
  drop(): Promise<boolean>;
  cancel(): void;
}

/** The data source and actions of the `ArcaDocumentView` that owns a controller; set by the view, never by hosts. */
export interface ArcaControllerViewBindings {
  readonly dataSource: ArcaBlockDataSource;
  readonly getActions: () => ArcaBlockActions;
}

export type ArcaControllerUnsubscribe = () => void;

/** Mark commands the editing layer registers so toolbar helpers keep working over a document selection. */
export interface ArcaDocumentSelectionMarkCommands {
  readonly toggleMark: (
    key: string,
    value?: CborValue | boolean | string | null,
    boundaryMode?: MarkBoundaryMode,
  ) => Promise<boolean>;
  readonly setMark: (
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ) => Promise<void>;
  readonly clearMark: (key: string, boundaryMode?: MarkBoundaryMode) => Promise<void>;
}

/**
 * Headless imperative editor coordinator shared across all editable blocks in an
 * `<ArcaDocumentView />` without triggering React re-renders of sibling blocks or the
 * document root.
 */
export class ArcaEditorController {
  private containerEl: HTMLElement | null = null;
  private readonly editorsByTextId = new Map<string, ArcaMountedEditorHandle>();
  private readonly editorsByBlockId = new Map<string, ArcaMountedEditorHandle>();
  private pendingFocus: {
    readonly textId: string;
    readonly offset: number | "start" | "end";
  } | null = null;
  private selection: ArcaEditorSelectionState | null = null;
  private documentSelection: ArcaDocumentSelectionState | null = null;
  private documentSelectionMarkCommands: ArcaDocumentSelectionMarkCommands | null = null;
  private readonly documentSelectionListeners = new Set<() => void>();
  private slashTrigger: ArcaSlashTriggerEvent | null = null;
  private mentionTrigger: ArcaMentionTriggerEvent | null = null;
  private readonly selectionListeners = new Set<() => void>();
  private readonly slashListeners = new Set<() => void>();
  private readonly mentionListeners = new Set<() => void>();
  private viewBindings: ArcaControllerViewBindings | null = null;
  private blockDropIndicator: ArcaBlockDropIndicator | null = null;
  private activeBlockDrag: ArcaBlockDragSession | null = null;
  private readonly blockDropListeners = new Set<() => void>();
  private mentionTriggerOptions: ArcaMentionTriggerOptions = EMPTY_MENTION_TRIGGER_OPTIONS;
  private lastPointerDown: { readonly target: EventTarget | null; readonly at: number } | null =
    null;
  private pointerTrackingAttached = false;
  private readonly handlePointerDown = (event: Event): void => {
    this.lastPointerDown = { target: event.target, at: Date.now() };
  };

  setContainer(el: HTMLElement | null): void {
    this.containerEl = el;
    this.setPointerTracking(el !== null);
  }

  getContainer(): HTMLElement | null {
    return this.containerEl;
  }

  /** Options of the `@` trigger, set by `ArcaDocumentView`; every editor reads them when it evaluates triggers. */
  setMentionTriggerOptions(options: ArcaMentionTriggerOptions | undefined): void {
    this.mentionTriggerOptions = options ?? EMPTY_MENTION_TRIGGER_OPTIONS;
  }

  getMentionTriggerOptions(): ArcaMentionTriggerOptions {
    return this.mentionTriggerOptions;
  }

  /**
   * Target of the most recent pointer press anywhere in the document, or `null` when it happened
   * more than `maxAgeMs` ago. Lets an editor tell where focus went when the engine reports no
   * `relatedTarget` on blur (a click on a non-focusable element, or on a button in Safari).
   */
  getRecentPointerDownTarget(maxAgeMs = 1000): EventTarget | null {
    const last = this.lastPointerDown;
    return last !== null && Date.now() - last.at <= maxAgeMs ? last.target : null;
  }

  private setPointerTracking(wanted: boolean): void {
    if (typeof document === "undefined") {
      return;
    }
    if (wanted && !this.pointerTrackingAttached) {
      document.addEventListener("pointerdown", this.handlePointerDown, true);
      document.addEventListener("mousedown", this.handlePointerDown, true);
      this.pointerTrackingAttached = true;
    } else if (!wanted && this.pointerTrackingAttached) {
      document.removeEventListener("pointerdown", this.handlePointerDown, true);
      document.removeEventListener("mousedown", this.handlePointerDown, true);
      this.pointerTrackingAttached = false;
    }
  }

  registerEditor(handle: ArcaMountedEditorHandle): () => void {
    const tid = normalizeArcaHexId(handle.textId);
    const bid = handle.blockId ? normalizeArcaHexId(handle.blockId) : null;
    this.editorsByTextId.set(tid, handle);
    if (bid) {
      this.editorsByBlockId.set(bid, handle);
    }
    return () => {
      if (this.editorsByTextId.get(tid) === handle) {
        this.editorsByTextId.delete(tid);
      }
      if (bid && this.editorsByBlockId.get(bid) === handle) {
        this.editorsByBlockId.delete(bid);
      }
    };
  }

  /**
   * Focuses `textId` immediately if mounted, or queues a pending focus that executes
   * synchronously inside `useLayoutEffect` as soon as the block mounts.
   */
  requestFocus(textId: string | null, offset: number | "start" | "end" = 0): void {
    if (!textId) {
      return;
    }
    const tid = normalizeArcaHexId(textId);
    const existing = this.editorsByTextId.get(tid);
    if (existing && existing.getElement() !== null) {
      this.pendingFocus = null;
      existing.focusAt(offset);
      return;
    }
    this.pendingFocus = { textId: tid, offset };
  }

  requestFocusBlock(
    blockId: string | null,
    offset: number | "start" | "end" = 0,
  ): void {
    if (!blockId) {
      return;
    }
    const bid = normalizeArcaHexId(blockId);
    const handle = this.editorsByBlockId.get(bid);
    if (handle) {
      handle.focusAt(offset);
    }
  }

  consumePendingFocus(
    textId: string,
  ): { readonly offset: number | "start" | "end" } | null {
    const tid = normalizeArcaHexId(textId);
    if (this.pendingFocus && this.pendingFocus.textId === tid) {
      const match = this.pendingFocus;
      this.pendingFocus = null;
      return { offset: match.offset };
    }
    return null;
  }

  /** Lists all mounted editable `[data-arca-rich-editor="true"]` handles in DOM order. */
  getOrderedMountedEditors(): readonly ArcaMountedEditorHandle[] {
    const scopeRoot =
      this.containerEl ??
      (typeof document !== "undefined" ? document.body : null);
    if (!scopeRoot) {
      return Array.from(this.editorsByTextId.values());
    }
    const nodes = scopeRoot.querySelectorAll<HTMLElement>(
      '[data-arca-rich-editor="true"]',
    );
    const ordered: ArcaMountedEditorHandle[] = [];
    for (let i = 0; i < nodes.length; i += 1) {
      const tid = nodes[i]?.getAttribute("data-arca-text-id");
      if (!tid) {
        continue;
      }
      const handle = this.editorsByTextId.get(normalizeArcaHexId(tid));
      if (handle) {
        ordered.push(handle);
      }
    }
    return ordered;
  }

  focusAdjacentEditor(
    currentTextId: string,
    direction: -1 | 1,
    caretPosition: "start" | "end",
  ): boolean {
    const tid = normalizeArcaHexId(currentTextId);
    const ordered = this.getOrderedMountedEditors();
    const idx = ordered.findIndex((h) => normalizeArcaHexId(h.textId) === tid);
    if (idx < 0) {
      return false;
    }
    const target = ordered[idx + direction];
    if (!target) {
      return false;
    }
    target.focusAt(caretPosition);
    return true;
  }

  getSelection = (): ArcaEditorSelectionState | null =>
    this.documentSelection !== null ? null : this.selection;

  subscribeSelection = (listener: () => void): ArcaControllerUnsubscribe => {
    this.selectionListeners.add(listener);
    return () => {
      this.selectionListeners.delete(listener);
    };
  };

  setSelection(next: ArcaEditorSelectionState | null): void {
    if (this.selection === next) {
      return;
    }
    this.selection = next;
    for (const listener of this.selectionListeners) {
      listener();
    }
  }

  /** Current selection that spans several editors, or `null`. While it exists `getSelection()` returns `null`. */
  getDocumentSelection = (): ArcaDocumentSelectionState | null => this.documentSelection;

  subscribeDocumentSelection = (listener: () => void): ArcaControllerUnsubscribe => {
    this.documentSelectionListeners.add(listener);
    return () => {
      this.documentSelectionListeners.delete(listener);
    };
  };

  hasDocumentSelection(): boolean {
    return this.documentSelection !== null;
  }

  /** Ordered range of the current document selection, computed from the editors mounted now; `null` when there is none. */
  getDocumentRange(): ArcaDocumentRange | null {
    const state = this.documentSelection;
    if (state === null) {
      return null;
    }
    return buildDocumentRange(
      { anchor: state.anchor, focus: state.focus },
      this.orderedEditorRefs(),
    );
  }

  /** Sets (or, with `null`, clears) the document selection. A selection inside one editor, or with an unmounted end editor, clears it. */
  setDocumentSelection(next: ArcaDocumentSelection | null): void {
    const state =
      next === null ? null : createDocumentSelectionState(next, this.orderedEditorRefs());
    if (sameDocumentSelectionState(this.documentSelection, state)) {
      return;
    }
    this.documentSelection = state;
    for (const listener of Array.from(this.documentSelectionListeners)) {
      listener();
    }
    for (const listener of Array.from(this.selectionListeners)) {
      listener();
    }
  }

  /** Clears the document selection and puts the caret at its start or its end. */
  collapseDocumentSelection(to: "start" | "end"): void {
    const state = this.documentSelection;
    if (state === null) {
      return;
    }
    const point = to === "start" ? state.start : state.end;
    this.setDocumentSelection(null);
    this.requestFocus(point.textId, point.utf16);
  }

  /** Registers the mark commands used while a document selection exists; returns the unregister function. */
  setDocumentSelectionMarkCommands(
    commands: ArcaDocumentSelectionMarkCommands | null,
  ): () => void {
    this.documentSelectionMarkCommands = commands;
    return () => {
      if (this.documentSelectionMarkCommands === commands) {
        this.documentSelectionMarkCommands = null;
      }
    };
  }

  private orderedEditorRefs(): ArcaOrderedEditorRef[] {
    const refs: ArcaOrderedEditorRef[] = [];
    for (const handle of this.getOrderedMountedEditors()) {
      if (handle.blockId !== null) {
        refs.push({ blockId: handle.blockId, textId: handle.textId });
      }
    }
    return refs;
  }

  getSlashTrigger = (): ArcaSlashTriggerEvent | null => this.slashTrigger;

  subscribeSlashTrigger = (listener: () => void): ArcaControllerUnsubscribe => {
    this.slashListeners.add(listener);
    return () => {
      this.slashListeners.delete(listener);
    };
  };

  setSlashTrigger(next: ArcaSlashTriggerEvent | null): void {
    if (this.slashTrigger === next) {
      return;
    }
    this.slashTrigger = next;
    for (const listener of this.slashListeners) {
      listener();
    }
  }

  getMentionTrigger = (): ArcaMentionTriggerEvent | null => this.mentionTrigger;

  subscribeMentionTrigger = (listener: () => void): ArcaControllerUnsubscribe => {
    this.mentionListeners.add(listener);
    return () => {
      this.mentionListeners.delete(listener);
    };
  };

  setMentionTrigger(next: ArcaMentionTriggerEvent | null): void {
    if (this.mentionTrigger === next) {
      return;
    }
    this.mentionTrigger = next;
    for (const listener of this.mentionListeners) {
      listener();
    }
  }

  dismissTriggers(): void {
    for (const handle of this.editorsByTextId.values()) {
      handle.dismissTriggers();
    }
    this.setSlashTrigger(null);
    this.setMentionTrigger(null);
  }

  /** Called by `ArcaDocumentView` when it mounts; hosts never call it. */
  setViewBindings(bindings: ArcaControllerViewBindings): void {
    this.viewBindings = bindings;
  }

  /**
   * Called by `ArcaDocumentView` on unmount. Clears the bindings only when `expected` is still the
   * current object (safe under React StrictMode) and cancels a running block drag.
   */
  clearViewBindings(expected: ArcaControllerViewBindings): void {
    if (this.viewBindings !== expected) {
      return;
    }
    // Cancel first: ending the session clears the indicator through the still-bound host actions.
    this.activeBlockDrag?.cancel();
    this.viewBindings = null;
  }

  /**
   * Starts a headless block drag of `blockId` (see `ArcaBlockDragSession`). Starting a new drag
   * cancels the previous one. The controller must be the one passed to `ArcaDocumentView`.
   */
  startBlockDrag(blockId: string): ArcaBlockDragSession {
    this.activeBlockDrag?.cancel();
    const session: ArcaBlockDragSession = createArcaBlockDragSession({
      blockId,
      getContainer: () => this.containerEl,
      getBindings: () => this.viewBindings,
      publishIndicator: (next) => {
        this.publishBlockDropIndicator(next);
      },
      onEnd: () => {
        if (this.activeBlockDrag === session) {
          this.activeBlockDrag = null;
        }
      },
    });
    this.activeBlockDrag = session.isActive ? session : null;
    return session;
  }

  getBlockDropIndicator = (): ArcaBlockDropIndicator | null => this.blockDropIndicator;

  subscribeBlockDropIndicator = (listener: () => void): ArcaControllerUnsubscribe => {
    this.blockDropListeners.add(listener);
    return () => {
      this.blockDropListeners.delete(listener);
    };
  };

  setBlockDropIndicator(next: ArcaBlockDropIndicator | null): void {
    if (this.blockDropIndicator === next) {
      return;
    }
    this.blockDropIndicator = next;
    for (const listener of this.blockDropListeners) {
      listener();
    }
  }

  private publishBlockDropIndicator(next: ArcaBlockDropIndicator | null): void {
    this.setBlockDropIndicator(next);
    const actions = this.viewBindings?.getActions();
    if (actions === undefined) {
      return;
    }
    try {
      actions.onBlockDropIndicator?.(next);
    } catch (error) {
      actions.onError?.(error);
    }
  }

  /** Toggles a formatting mark on the currently focused block editor (range or collapsed pending mark). */
  async toggleMarkOnActiveSelection(
    key: string,
    value?: CborValue | boolean | string | null,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean> {
    if (this.documentSelection !== null && this.documentSelectionMarkCommands !== null) {
      return this.documentSelectionMarkCommands.toggleMark(key, value, boundaryMode);
    }
    const sel = this.selection;
    if (!sel) {
      return false;
    }
    const handle = this.editorsByTextId.get(normalizeArcaHexId(sel.textId));
    if (!handle) {
      return false;
    }
    return handle.toggleMark(key, value, boundaryMode);
  }

  /** Sets a formatting mark on the currently focused block editor (e.g. `core.link`). */
  async setMarkOnActiveSelection(
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    if (this.documentSelection !== null && this.documentSelectionMarkCommands !== null) {
      await this.documentSelectionMarkCommands.setMark(key, value, boundaryMode);
      return;
    }
    const sel = this.selection;
    if (!sel) {
      return;
    }
    const handle = this.editorsByTextId.get(normalizeArcaHexId(sel.textId));
    if (!handle) {
      return;
    }
    await handle.setMark(key, value, boundaryMode);
  }

  /** Clears a formatting mark on the currently focused block editor. */
  async clearMarkOnActiveSelection(
    key: string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    if (this.documentSelection !== null && this.documentSelectionMarkCommands !== null) {
      await this.documentSelectionMarkCommands.clearMark(key, boundaryMode);
      return;
    }
    const sel = this.selection;
    if (!sel) {
      return;
    }
    const handle = this.editorsByTextId.get(normalizeArcaHexId(sel.textId));
    if (!handle) {
      return;
    }
    await handle.clearMark(key, boundaryMode);
  }
}
