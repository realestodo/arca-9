import type { CborValue, MarkBoundaryMode } from "@arca9/collab/client";

import type { ArcaDocumentRangeReplacement } from "./clipboard_serializer";
import type { ArcaBlockDataSource } from "./data_source";
import type { ArcaDocumentRangeResult } from "./document_range_script";
import {
  isCommandRefusedError,
  type ArcaDocumentRange,
  type ArcaDocumentRangeDecisions,
  type ArcaDocumentRangeMarkRequest,
} from "./document_selection";
import { editorHostOf } from "./document_selection_dom";
import type {
  ArcaDocumentSelectionMarkCommands,
  ArcaEditorController,
} from "./editor_controller";
import type { ArcaBlockActions } from "./types";

export interface ArcaDocumentSelectionEditingOptions {
  readonly container: HTMLElement;
  readonly controller: ArcaEditorController;
  readonly dataSource: ArcaBlockDataSource;
  readonly getActions: () => ArcaBlockActions;
}

function nextMacrotask(): Promise<void> {
  return new Promise<void>((resolve) => {
    setTimeout(resolve, 0);
  });
}

function markRequest(
  mode: "set" | "clear" | "toggle",
  key: string,
  value: CborValue | boolean | string | null | undefined,
  boundaryMode: MarkBoundaryMode | undefined,
): ArcaDocumentRangeMarkRequest {
  return {
    key,
    mode,
    ...(value !== undefined && value !== null ? { value } : {}),
    ...(boundaryMode !== undefined ? { boundaryMode } : {}),
  };
}

/** Executes range edits and mark commands over the current document selection or an explicit range. */
export class ArcaDocumentSelectionCommands implements ArcaDocumentSelectionMarkCommands {
  private readonly options: ArcaDocumentSelectionEditingOptions;
  private busy = false;
  private typedWhileBusy = "";

  constructor(options: ArcaDocumentSelectionEditingOptions) {
    this.options = options;
  }

  get isBusy(): boolean {
    return this.busy;
  }

  /** Remembers text typed while an edit is in flight; it is replayed at the resulting caret. */
  bufferTyped(text: string): void {
    this.typedWhileBusy += text;
  }

  private notifyRefusal(error: unknown): boolean {
    if (!isCommandRefusedError(error)) {
      return false;
    }
    const actions = this.options.getActions() as unknown as {
      readonly onCommandRefused?: (intent: unknown) => void;
    };
    actions.onCommandRefused?.((error as { readonly intent?: unknown }).intent);
    return true;
  }

  private reportError(error: unknown): void {
    this.options.getActions().onError?.(error);
  }

  private async flushTyped(result: ArcaDocumentRangeResult): Promise<void> {
    const text = this.typedWhileBusy;
    this.typedWhileBusy = "";
    if (text.length === 0 || result.focusTextId === null) {
      return;
    }
    await this.options.dataSource.replaceTextUtf16Range(
      result.focusTextId,
      result.focusUtf16Offset,
      0,
      text,
    );
    this.options.controller.requestFocus(result.focusTextId, result.focusUtf16Offset + text.length);
  }

  /**
   * Replaces `range` through the data source command (one undo step). Resolves to `null` when the data source
   * has no such command, an edit is already in flight, the guard refused or an error was reported.
   */
  async replaceRange(
    range: ArcaDocumentRange,
    replacement: ArcaDocumentRangeReplacement | null,
    closeAfter: boolean,
    immediateFocus = false,
    decisions?: ArcaDocumentRangeDecisions,
  ): Promise<ArcaDocumentRangeResult | null> {
    const { controller, dataSource } = this.options;
    if (typeof dataSource.replaceDocumentRange !== "function" || this.busy) {
      return null;
    }
    this.busy = true;
    try {
      await dataSource.closeUndoGroup();
      let result: ArcaDocumentRangeResult;
      try {
        result = await dataSource.replaceDocumentRange(range, replacement, decisions);
      } catch (error) {
        if (this.notifyRefusal(error)) {
          return null;
        }
        throw error;
      }
      if (!result.applied) {
        return result;
      }
      if (closeAfter) {
        await dataSource.closeUndoGroup();
      }
      if (!immediateFocus) {
        await nextMacrotask();
      }
      controller.setDocumentSelection(null);
      if (result.focusTextId !== null) {
        controller.requestFocus(result.focusTextId, result.focusUtf16Offset);
      }
      await this.flushTyped(result);
      return result;
    } catch (error) {
      this.reportError(error);
      return null;
    } finally {
      this.typedWhileBusy = "";
      this.busy = false;
    }
  }

  replaceSelection(
    replacement: ArcaDocumentRangeReplacement | null,
    closeAfter: boolean,
    immediateFocus = false,
    decisions?: ArcaDocumentRangeDecisions,
  ): Promise<ArcaDocumentRangeResult | null> {
    const range = this.options.controller.getDocumentRange();
    if (range === null) {
      return Promise.resolve(null);
    }
    return this.replaceRange(range, replacement, closeAfter, immediateFocus, decisions);
  }

  async deleteSelection(): Promise<void> {
    await this.replaceSelection(null, true);
  }

  async typeOver(text: string): Promise<void> {
    await this.replaceSelection({ kind: "text", text }, false);
  }

  /** Enter over a selection: delete it, then split the block at the caret (two undo steps). */
  async enter(): Promise<void> {
    const result = await this.replaceSelection(null, false);
    if (result === null || result.focusBlockId === null) {
      return;
    }
    const { controller, dataSource } = this.options;
    try {
      const split = await dataSource.splitBlock(result.focusBlockId, result.focusUtf16Offset, {
        exitCodeBlock: false,
      });
      if (split.focusTextId !== null) {
        controller.requestFocus(split.focusTextId, split.focusUtf16Offset);
      }
    } catch (error) {
      if (!this.notifyRefusal(error)) {
        this.reportError(error);
      }
    }
  }

  /** First key of an IME session over a selection: the selection is deleted before the composition runs. */
  async beginComposition(): Promise<void> {
    if (this.options.controller.getDocumentSelection() === null) {
      return;
    }
    await this.replaceSelection(null, false, true);
  }

  private async applyMark(request: ArcaDocumentRangeMarkRequest): Promise<boolean> {
    const { controller, dataSource } = this.options;
    const range = controller.getDocumentRange();
    if (range === null || typeof dataSource.applyDocumentRangeMark !== "function") {
      return false;
    }
    try {
      await dataSource.closeUndoGroup();
      return await dataSource.applyDocumentRangeMark(range, request);
    } catch (error) {
      if (!this.notifyRefusal(error)) {
        this.reportError(error);
      }
      return false;
    }
  }

  toggleMark(
    key: string,
    value?: CborValue | boolean | string | null,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<boolean> {
    return this.applyMark(markRequest("toggle", key, value, boundaryMode));
  }

  async setMark(
    key: string,
    value: CborValue | boolean | string,
    boundaryMode?: MarkBoundaryMode,
  ): Promise<void> {
    await this.applyMark(markRequest("set", key, value, boundaryMode));
  }

  async clearMark(key: string, boundaryMode?: MarkBoundaryMode): Promise<void> {
    await this.applyMark(markRequest("clear", key, undefined, boundaryMode));
  }
}

export interface ArcaDocumentSelectionEditing {
  readonly commands: ArcaDocumentSelectionCommands;
  readonly dispose: () => void;
}

/** Mark key of a Mod shortcut (same map as the per-editor handler), or `null`. */
function markKeyFor(event: KeyboardEvent): string | null {
  const mod = event.metaKey || event.ctrlKey;
  if (!mod || event.altKey) {
    return null;
  }
  const lower = event.key.toLowerCase();
  if (!event.shiftKey) {
    if (lower === "b") return "core.bold";
    if (lower === "i") return "core.italic";
    if (lower === "u") return "core.underline";
    if (lower === "e" || event.key === "`") return "core.code";
    return null;
  }
  if (lower === "s" || lower === "x") {
    return "core.strikethrough";
  }
  return null;
}

class ArcaDocumentSelectionEditingImpl implements ArcaDocumentSelectionEditing {
  readonly commands: ArcaDocumentSelectionCommands;
  private readonly options: ArcaDocumentSelectionEditingOptions;
  private readonly unregister: () => void;
  private disposed = false;

  constructor(options: ArcaDocumentSelectionEditingOptions) {
    this.options = options;
    this.commands = new ArcaDocumentSelectionCommands(options);
    this.unregister = options.controller.setDocumentSelectionMarkCommands(this.commands);
    options.container.addEventListener("keydown", this.onKeyDown, true);
    options.container.addEventListener("beforeinput", this.onBeforeInput, true);
    options.container.addEventListener("compositionstart", this.onCompositionStart, true);
  }

  readonly dispose = (): void => {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.options.container.removeEventListener("keydown", this.onKeyDown, true);
    this.options.container.removeEventListener("beforeinput", this.onBeforeInput, true);
    this.options.container.removeEventListener("compositionstart", this.onCompositionStart, true);
    this.unregister();
  };

  private readonly onKeyDown = (event: KeyboardEvent): void => {
    if (editorHostOf(this.options.container, event.target as Node | null) === null) return;
    if (event.defaultPrevented) {
      return;
    }
    if (this.options.controller.getDocumentSelection() === null && !this.commands.isBusy) {
      return;
    }
    if (!event.isComposing && (event.keyCode === 229 || event.key === "Process")) {
      void this.commands.beginComposition();
      return;
    }
    if (event.isComposing) {
      return;
    }
    const key = event.key;
    const markKey = markKeyFor(event);
    if (key !== "Backspace" && key !== "Delete" && key !== "Enter" && markKey === null) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (this.commands.isBusy) {
      return;
    }
    if (key === "Backspace" || key === "Delete") {
      void this.commands.deleteSelection();
      return;
    }
    if (key === "Enter") {
      if (event.shiftKey) {
        void this.commands.typeOver("\n");
      } else {
        void this.commands.enter();
      }
      return;
    }
    if (markKey !== null) {
      void this.commands.toggleMark(markKey);
    }
  };

  private readonly onBeforeInput = (rawEvent: Event): void => {
    const event = rawEvent as InputEvent;
    if (editorHostOf(this.options.container, event.target as Node | null) === null) return;
    if (event.isComposing) {
      return;
    }
    if (this.options.controller.getDocumentSelection() === null && !this.commands.isBusy) {
      return;
    }
    const inputType = event.inputType;
    if (inputType === "historyUndo" || inputType === "historyRedo") {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    const data =
      event.data ?? (event.dataTransfer ? event.dataTransfer.getData("text/plain") : "");
    if (this.commands.isBusy) {
      if (
        (inputType === "insertText" || inputType === "insertReplacementText") &&
        data.length > 0
      ) {
        this.commands.bufferTyped(data);
      }
      return;
    }
    switch (inputType) {
      case "insertText":
      case "insertReplacementText":
        if (data.length > 0) {
          void this.commands.typeOver(data);
        } else {
          void this.commands.deleteSelection();
        }
        return;
      case "insertLineBreak":
        void this.commands.typeOver("\n");
        return;
      case "insertParagraph":
        void this.commands.enter();
        return;
      case "deleteContent":
      case "deleteContentBackward":
      case "deleteContentForward":
      case "deleteWordBackward":
      case "deleteWordForward":
      case "deleteSoftLineBackward":
      case "deleteSoftLineForward":
      case "deleteHardLineBackward":
      case "deleteHardLineForward":
      case "deleteByCut":
      case "deleteByDrag":
        void this.commands.deleteSelection();
        return;
      case "formatBold":
        void this.commands.toggleMark("core.bold");
        return;
      case "formatItalic":
        void this.commands.toggleMark("core.italic");
        return;
      case "formatUnderline":
        void this.commands.toggleMark("core.underline");
        return;
      case "formatStrikeThrough":
        void this.commands.toggleMark("core.strikethrough");
        return;
      default:
        return;
    }
  };

  private readonly onCompositionStart = (event: Event): void => {
    if (editorHostOf(this.options.container, event.target as Node | null) === null) return;
    if (this.options.controller.getDocumentSelection() !== null) {
      void this.commands.beginComposition();
    }
  };
}

/** Attaches typing, deletion, Enter, mark shortcuts and IME start handling over a document selection. */
export function createArcaDocumentSelectionEditing(
  options: ArcaDocumentSelectionEditingOptions,
): ArcaDocumentSelectionEditing {
  return new ArcaDocumentSelectionEditingImpl(options);
}
