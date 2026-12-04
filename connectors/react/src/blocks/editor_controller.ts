import type { CborValue, MarkBoundaryMode } from "@arca9/collab/client";

import type {
  ArcaBlockCreateSpec,
  ArcaConvertBlockResult,
  ArcaCreatedBlockResult,
} from "./editor_commands";
import type { ArcaEditorRect } from "./rich_text_dom";
import { normalizeArcaHexId } from "./types";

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

export type ArcaControllerUnsubscribe = () => void;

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
  private slashTrigger: ArcaSlashTriggerEvent | null = null;
  private mentionTrigger: ArcaMentionTriggerEvent | null = null;
  private readonly selectionListeners = new Set<() => void>();
  private readonly slashListeners = new Set<() => void>();
  private readonly mentionListeners = new Set<() => void>();

  setContainer(el: HTMLElement | null): void {
    this.containerEl = el;
  }

  getContainer(): HTMLElement | null {
    return this.containerEl;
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

  getSelection = (): ArcaEditorSelectionState | null => this.selection;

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

  /** Toggles a formatting mark on the currently focused block editor (range or collapsed pending mark). */
  async toggleMarkOnActiveSelection(
    key: string,
    value?: CborValue | boolean | string | null,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean> {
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
