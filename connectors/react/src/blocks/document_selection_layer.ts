import type { ArcaBlockDataSource } from "./data_source";
import {
  nextGraphemeBoundary,
  nextWordBoundary,
  previousGraphemeBoundary,
  previousWordBoundary,
  selectionCollapseDirection,
  selectionMoveKind,
  type ArcaDocumentPoint,
  type ArcaDocumentSelectionState,
  type ArcaSelectionMoveKind,
} from "./document_selection";
import {
  caretBoxAtOffset,
  editorHostOf,
  isInteractiveControl,
  readNativeEditorSelection,
  resolveEditorPoint,
  utf16AtCoordinates,
} from "./document_selection_dom";
import type { ArcaEditorController, ArcaMountedEditorHandle } from "./editor_controller";
import { applyUtf16SelectionToDom } from "./rich_text_dom";

export interface ArcaDocumentSelectionLayerOptions {
  readonly container: HTMLElement;
  readonly controller: ArcaEditorController;
  readonly dataSource: ArcaBlockDataSource;
}

export interface ArcaDocumentSelectionLayer {
  readonly dispose: () => void;
}

interface ArcaPointerDrag {
  readonly startHost: HTMLElement;
  readonly startTextId: string;
  readonly x: number;
  readonly y: number;
  readonly handles: readonly ArcaMountedEditorHandle[];
  anchor: ArcaDocumentPoint | null;
}

class ArcaDocumentSelectionLayerImpl implements ArcaDocumentSelectionLayer {
  private readonly container: HTMLElement;
  private readonly controller: ArcaEditorController;
  private readonly dataSource: ArcaBlockDataSource;
  private drag: ArcaPointerDrag | null = null;
  private verticalX: number | null = null;
  private disposed = false;

  constructor(options: ArcaDocumentSelectionLayerOptions) {
    this.container = options.container;
    this.controller = options.controller;
    this.dataSource = options.dataSource;
    this.container.addEventListener("mousedown", this.onMouseDown, true);
    this.container.addEventListener("keydown", this.onKeyDown, true);
    document.addEventListener("mousedown", this.onOutsideMouseDown, true);
  }

  readonly dispose = (): void => {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.endDrag();
    this.container.removeEventListener("mousedown", this.onMouseDown, true);
    this.container.removeEventListener("keydown", this.onKeyDown, true);
    document.removeEventListener("mousedown", this.onOutsideMouseDown, true);
    this.controller.setDocumentSelection(null);
  };

  // -- helpers ---------------------------------------------------------------

  private orderedHandles(): readonly ArcaMountedEditorHandle[] {
    return this.controller
      .getOrderedMountedEditors()
      .filter((handle) => handle.blockId !== null && handle.getElement() !== null);
  }

  private pointOf(handle: ArcaMountedEditorHandle, utf16: number): ArcaDocumentPoint | null {
    if (handle.blockId === null) {
      return null;
    }
    return Object.freeze({
      blockId: handle.blockId,
      textId: handle.textId,
      utf16: Math.max(0, Math.trunc(utf16)),
    });
  }

  private textOf(textId: string): string {
    return this.dataSource.getText(textId)?.visibleText ?? "";
  }

  private resolve(
    x: number,
    y: number,
    handles?: readonly ArcaMountedEditorHandle[],
  ): { readonly handle: ArcaMountedEditorHandle; readonly utf16: number } | null {
    return resolveEditorPoint(
      this.container,
      handles ?? this.orderedHandles(),
      (textId) => this.textOf(textId).length,
      x,
      y,
    );
  }

  private endDrag(): void {
    this.drag = null;
    document.removeEventListener("mousemove", this.onDragMove, true);
    document.removeEventListener("mouseup", this.onDragEnd, true);
  }

  /** Puts a non-collapsed native range inside the anchor editor so `copy` and `cut` fire in every engine. */
  private syncNativeSelection(): void {
    const state = this.controller.getDocumentSelection();
    if (state === null) {
      return;
    }
    const handle = this.orderedHandles().find((candidate) => candidate.textId === state.anchor.textId);
    const element = handle?.getElement() ?? null;
    if (element === null) {
      return;
    }
    const length = this.textOf(state.anchor.textId).length;
    const forward = state.anchor.textId === state.start.textId;
    const anchor = Math.min(length, state.anchor.utf16);
    let low: number;
    let high: number;
    if (forward) {
      low = anchor < length ? anchor : Math.max(0, length - 1);
      high = length;
    } else {
      low = 0;
      high = anchor > 0 ? anchor : Math.min(1, length);
    }
    if (high <= low) {
      return;
    }
    const native = readNativeEditorSelection(this.container);
    if (
      native !== null &&
      native.host === element &&
      native.anchor.utf16 !== native.focus.utf16
    ) {
      return;
    }
    if (document.activeElement !== element) {
      element.focus({ preventScroll: true });
    }
    applyUtf16SelectionToDom(element, low, high);
  }

  private collapseToSingleEditor(anchor: ArcaDocumentPoint, focus: ArcaDocumentPoint): void {
    this.controller.setDocumentSelection(null);
    const handle = this.orderedHandles().find((candidate) => candidate.textId === anchor.textId);
    const element = handle?.getElement() ?? null;
    if (element === null) {
      return;
    }
    element.focus({ preventScroll: true });
    applyUtf16SelectionToDom(
      element,
      Math.min(anchor.utf16, focus.utf16),
      Math.max(anchor.utf16, focus.utf16),
    );
  }

  // -- mouse -----------------------------------------------------------------

  private readonly onMouseDown = (event: MouseEvent): void => {
    if (event.button !== 0) {
      return;
    }
    if (event.shiftKey && !event.metaKey && !event.ctrlKey && !event.altKey) {
      if (isInteractiveControl(event.target)) return;
      if (this.extendWithPointer(event)) {
        event.preventDefault();
        event.stopPropagation();
      }
      return;
    }
    this.verticalX = null;
    if (this.controller.getDocumentSelection() !== null) {
      this.controller.setDocumentSelection(null);
    }
    this.endDrag();
    const host = editorHostOf(this.container, event.target as Node | null);
    const startTextId = host === null ? null : host.getAttribute("data-arca-text-id");
    if (host === null || startTextId === null) {
      return;
    }
    this.drag = {
      startHost: host,
      startTextId: startTextId.toLowerCase(),
      x: event.clientX,
      y: event.clientY,
      handles: this.orderedHandles(),
      anchor: null,
    };
    document.addEventListener("mousemove", this.onDragMove, true);
    document.addEventListener("mouseup", this.onDragEnd, true);
  };

  private extendWithPointer(event: MouseEvent): boolean {
    const hit = this.resolve(event.clientX, event.clientY);
    if (hit === null) {
      return false;
    }
    const current = this.controller.getDocumentSelection();
    const native = current === null ? readNativeEditorSelection(this.container) : null;
    const anchor = current !== null ? current.anchor : native !== null ? native.anchor : null;
    const focus = this.pointOf(hit.handle, hit.utf16);
    if (anchor === null || focus === null) {
      return false;
    }
    if (focus.textId === anchor.textId) {
      if (current === null) {
        return false;
      }
      this.collapseToSingleEditor(anchor, focus);
      return true;
    }
    this.verticalX = null;
    this.controller.setDocumentSelection({ anchor, focus });
    this.syncNativeSelection();
    return true;
  }

  private readonly onDragMove = (event: MouseEvent): void => {
    const drag = this.drag;
    if (drag === null) {
      return;
    }
    if ((event.buttons & 1) === 0) {
      this.endDrag();
      return;
    }
    const hit = this.resolve(event.clientX, event.clientY, drag.handles);
    if (hit === null) {
      return;
    }
    if (hit.handle.textId === drag.startTextId) {
      if (this.controller.getDocumentSelection() !== null) {
        this.controller.setDocumentSelection(null);
      }
      return;
    }
    if (drag.anchor === null) {
      const native = readNativeEditorSelection(this.container);
      if (native !== null && native.host === drag.startHost) {
        drag.anchor = native.anchor;
      } else {
        const startHit = this.resolve(drag.x, drag.y, drag.handles);
        drag.anchor = startHit === null ? null : this.pointOf(startHit.handle, startHit.utf16);
      }
    }
    const focus = this.pointOf(hit.handle, hit.utf16);
    if (drag.anchor === null || focus === null) {
      return;
    }
    this.controller.setDocumentSelection({ anchor: drag.anchor, focus });
  };

  private readonly onDragEnd = (): void => {
    this.endDrag();
  };

  private readonly onOutsideMouseDown = (event: MouseEvent): void => {
    if (this.controller.getDocumentSelection() === null) {
      return;
    }
    const target = event.target as Node | null;
    if (target !== null && this.container.contains(target)) {
      return;
    }
    if (isInteractiveControl(event.target)) {
      return;
    }
    this.controller.setDocumentSelection(null);
  };

  // -- keyboard --------------------------------------------------------------

  private readonly onKeyDown = (event: KeyboardEvent): void => {
    if (editorHostOf(this.container, event.target as Node | null) === null) return;
    if (event.defaultPrevented || event.isComposing) {
      return;
    }
    const selection = this.controller.getDocumentSelection();
    const key = event.key;
    const mod = event.metaKey || event.ctrlKey;

    if (event.shiftKey && selectionMoveKind(event) !== null) {
      const handled = this.handleShiftNavigation(event, selection);
      if (handled || selection !== null) {
        event.preventDefault();
        event.stopPropagation();
      }
      return;
    }
    if (mod && !event.shiftKey && !event.altKey && key.toLowerCase() === "a") {
      if (this.handleSelectAll(selection)) {
        event.preventDefault();
        event.stopPropagation();
      }
      return;
    }
    if (selection === null) {
      return;
    }
    if (key === "Escape") {
      this.verticalX = null;
      this.controller.collapseDocumentSelection(
        selection.focus.textId === selection.end.textId ? "end" : "start",
      );
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    const collapse = selectionCollapseDirection(key);
    if (collapse !== null) {
      this.verticalX = null;
      this.controller.collapseDocumentSelection(collapse);
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    const lower = key.toLowerCase();
    if (mod && !event.shiftKey && (lower === "z" || lower === "y")) {
      this.controller.setDocumentSelection(null);
    }
  };

  private handleShiftNavigation(
    event: KeyboardEvent,
    selection: ArcaDocumentSelectionState | null,
  ): boolean {
    const kind = selectionMoveKind(event);
    if (kind === null) {
      return false;
    }
    if (kind !== "vertical") {
      this.verticalX = null;
    }
    if (selection !== null) {
      const next = this.moveFocus(selection.focus, event.key, kind);
      if (next === null) {
        return true;
      }
      if (next.textId === selection.anchor.textId) {
        this.collapseToSingleEditor(selection.anchor, next);
        return true;
      }
      this.controller.setDocumentSelection({ anchor: selection.anchor, focus: next });
      return true;
    }
    const native = readNativeEditorSelection(this.container);
    if (native === null) {
      return false;
    }
    const next = this.moveFocus(native.focus, event.key, kind);
    if (next === null || next.textId === native.focus.textId) {
      return false;
    }
    this.controller.setDocumentSelection({ anchor: native.anchor, focus: next });
    this.syncNativeSelection();
    return true;
  }

  private handleSelectAll(selection: ArcaDocumentSelectionState | null): boolean {
    const handles = this.orderedHandles();
    const first = handles[0];
    const last = handles[handles.length - 1];
    if (first === undefined || last === undefined || first.textId === last.textId) {
      return false;
    }
    if (selection === null) {
      const native = readNativeEditorSelection(this.container);
      if (native === null) {
        return false;
      }
      const length = this.textOf(native.anchor.textId).length;
      const low = Math.min(native.anchor.utf16, native.focus.utf16);
      const high = Math.max(native.anchor.utf16, native.focus.utf16);
      if (low !== 0 || high !== length) {
        return false;
      }
    }
    const anchor = this.pointOf(first, 0);
    const focus = this.pointOf(last, this.textOf(last.textId).length);
    if (anchor === null || focus === null) {
      return false;
    }
    this.verticalX = null;
    this.controller.setDocumentSelection({ anchor, focus });
    this.syncNativeSelection();
    return true;
  }

  // -- focus movement --------------------------------------------------------

  private moveFocus(
    from: ArcaDocumentPoint,
    key: string,
    kind: ArcaSelectionMoveKind,
  ): ArcaDocumentPoint | null {
    const handles = this.orderedHandles();
    const index = handles.findIndex((handle) => handle.textId === from.textId);
    if (index < 0) {
      return null;
    }
    const handle = handles[index]!;
    const text = this.textOf(from.textId);
    const offset = Math.max(0, Math.min(text.length, from.utf16));
    const rtl = handle.getElement() !== null && getComputedStyle(handle.getElement()!).direction === "rtl";
    const backward = (key === "ArrowLeft" && !rtl) || (key === "ArrowRight" && rtl) || key === "ArrowUp" || key === "Home";
    switch (kind) {
      case "char":
      case "word": {
        if (backward) {
          if (offset > 0) {
            return this.pointOf(
              handle,
              kind === "char"
                ? previousGraphemeBoundary(text, offset)
                : previousWordBoundary(text, offset),
            );
          }
          const previous = handles[index - 1];
          return previous === undefined
            ? null
            : this.pointOf(previous, this.textOf(previous.textId).length);
        }
        if (offset < text.length) {
          return this.pointOf(
            handle,
            kind === "char" ? nextGraphemeBoundary(text, offset) : nextWordBoundary(text, offset),
          );
        }
        const next = handles[index + 1];
        return next === undefined ? null : this.pointOf(next, 0);
      }
      case "line":
        return this.pointOf(handle, this.lineBoundary(handle, text, offset, backward ? "start" : "end"));
      case "doc": {
        const target = backward ? handles[0] : handles[handles.length - 1];
        if (target === undefined) {
          return null;
        }
        return this.pointOf(target, backward ? 0 : this.textOf(target.textId).length);
      }
      case "vertical":
        return this.moveVertical(handle, handles, index, text, offset, backward ? -1 : 1);
      default:
        return null;
    }
  }

  private lineBoundary(
    handle: ArcaMountedEditorHandle,
    text: string,
    offset: number,
    edge: "start" | "end",
  ): number {
    const element = handle.getElement();
    const box = element === null ? null : caretBoxAtOffset(element, text, offset);
    if (element !== null && box !== null) {
      const rect = element.getBoundingClientRect();
      const y = (box.top + box.bottom) / 2;
      const hit = utf16AtCoordinates(element, edge === "start" ? rect.left + 1 : rect.right - 1, y);
      if (hit !== null) {
        return Math.max(0, Math.min(text.length, hit));
      }
    }
    if (edge === "start") {
      return offset === 0 ? 0 : text.lastIndexOf("\n", offset - 1) + 1;
    }
    const next = text.indexOf("\n", offset);
    return next < 0 ? text.length : next;
  }

  private moveVertical(
    handle: ArcaMountedEditorHandle,
    handles: readonly ArcaMountedEditorHandle[],
    index: number,
    text: string,
    offset: number,
    direction: -1 | 1,
  ): ArcaDocumentPoint | null {
    const element = handle.getElement();
    const box = element === null ? null : caretBoxAtOffset(element, text, offset);
    if (element !== null && box !== null) {
      const x = this.verticalX ?? box.x;
      this.verticalX = x;
      const height = Math.max(8, box.bottom - box.top);
      const probeY = direction > 0 ? box.top + height * 1.75 : box.top - height * 0.75;
      const rect = element.getBoundingClientRect();
      if (probeY >= rect.top && probeY <= rect.bottom) {
        const hit = utf16AtCoordinates(element, x, probeY);
        if (hit !== null && hit !== offset) {
          return this.pointOf(handle, Math.max(0, Math.min(text.length, hit)));
        }
      }
    }
    const target = handles[index + direction];
    if (target === undefined) {
      return null;
    }
    const targetElement = target.getElement();
    const targetLength = this.textOf(target.textId).length;
    if (targetElement !== null && this.verticalX !== null) {
      const rect = targetElement.getBoundingClientRect();
      const y = direction > 0 ? rect.top + 2 : rect.bottom - 2;
      const hit = utf16AtCoordinates(targetElement, this.verticalX, y);
      if (hit !== null) {
        return this.pointOf(target, Math.max(0, Math.min(targetLength, hit)));
      }
    }
    return this.pointOf(target, Math.min(targetLength, offset));
  }
}

/** Attaches the document selection input layer to `container`. `dispose` removes every listener. */
export function createArcaDocumentSelectionLayer(
  options: ArcaDocumentSelectionLayerOptions,
): ArcaDocumentSelectionLayer {
  return new ArcaDocumentSelectionLayerImpl(options);
}
