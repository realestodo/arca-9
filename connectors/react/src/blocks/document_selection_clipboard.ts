import {
  ARCA_CLIPBOARD_MIME,
  isClipboardCarriedBlockType,
  resolveClipboardReplacement,
  serializeDocumentRange,
  type ArcaSerializableSlice,
} from "./clipboard_serializer";
import type { ArcaBlockDataSource } from "./data_source";
import {
  buildSingleEditorRange,
  documentRangeTextSlices,
  planDocumentRangeEdit,
  type ArcaDocumentTextSlice,
} from "./document_selection";
import { editorHostOf, readNativeEditorSelection } from "./document_selection_dom";
import type { ArcaDocumentSelectionCommands } from "./document_selection_editing";
import type { ArcaEditorController } from "./editor_controller";
import { normalizeArcaHexId, type ArcaBlockActions } from "./types";

export interface ArcaDocumentSelectionClipboardOptions {
  readonly container: HTMLElement;
  readonly controller: ArcaEditorController;
  readonly dataSource: ArcaBlockDataSource;
  readonly getActions: () => ArcaBlockActions;
  readonly commands: ArcaDocumentSelectionCommands;
  readonly getLinkSchemes?: () => readonly string[] | undefined;
}

export interface ArcaDocumentSelectionClipboard {
  readonly dispose: () => void;
}

class ArcaDocumentSelectionClipboardImpl implements ArcaDocumentSelectionClipboard {
  private readonly options: ArcaDocumentSelectionClipboardOptions;
  private disposed = false;

  constructor(options: ArcaDocumentSelectionClipboardOptions) {
    this.options = options;
    options.container.addEventListener("copy", this.onCopy, true);
    options.container.addEventListener("cut", this.onCut, true);
    options.container.addEventListener("paste", this.onPaste, true);
  }

  readonly dispose = (): void => {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.options.container.removeEventListener("copy", this.onCopy, true);
    this.options.container.removeEventListener("cut", this.onCut, true);
    this.options.container.removeEventListener("paste", this.onPaste, true);
  };

  /** Text slices to copy: the document selection, else a non-collapsed native range inside one editor. */
  private currentSlices(): readonly ArcaSerializableSlice[] | null {
    const { controller, dataSource, container } = this.options;
    let slices: readonly ArcaDocumentTextSlice[];
    if (controller.getDocumentSelection() !== null) {
      const range = controller.getDocumentRange();
      if (range === null) {
        return null;
      }
      slices = documentRangeTextSlices(range, (id) => dataSource.getText(id));
    } else {
      const native = readNativeEditorSelection(container);
      if (native === null || native.anchor.utf16 === native.focus.utf16) {
        return null;
      }
      slices = documentRangeTextSlices(
        buildSingleEditorRange(native.anchor, native.anchor.utf16, native.focus.utf16),
        (id) => dataSource.getText(id),
      );
    }
    const out: ArcaSerializableSlice[] = [];
    for (const slice of slices) {
      const block = dataSource.getBlock(slice.blockId);
      const text = dataSource.getText(slice.textId);
      if (block === null || text === null) {
        continue;
      }
      out.push({ block, text, fromUtf16: slice.fromUtf16, toUtf16: slice.toUtf16 });
    }
    return out.length > 0 ? out : null;
  }

  private write(event: ClipboardEvent): boolean {
    const data = event.clipboardData;
    if (data === null) {
      return false;
    }
    const slices = this.currentSlices();
    if (slices === null) {
      return false;
    }
    const serialized = serializeDocumentRange(slices);
    data.setData("text/plain", serialized.plain);
    data.setData("text/html", serialized.html);
    data.setData(ARCA_CLIPBOARD_MIME, serialized.json);
    return true;
  }

  private readonly onCopy = (event: ClipboardEvent): void => {
    if (editorHostOf(this.options.container, event.target as Node | null) === null) return;
    if (this.write(event)) {
      event.preventDefault();
      event.stopPropagation();
    }
  };

  private readonly onCut = (event: ClipboardEvent): void => {
    if (editorHostOf(this.options.container, event.target as Node | null) === null) return;
    const hadDocumentSelection = this.options.controller.getDocumentSelection() !== null;
    const native = hadDocumentSelection ? null : readNativeEditorSelection(this.options.container);
    if (!this.write(event)) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (hadDocumentSelection) {
      // A cut removes only what the clipboard carries with its own type (paragraphs, headings, code blocks).
      // Any other whole block in the range (media, tables, dividers, containers) stays in place: its text was
      // copied, but deleting it would lose what the payload cannot hold.
      const range = this.options.controller.getDocumentRange();
      const plan = range === null ? null : planDocumentRangeEdit(range, this.options.dataSource);
      const kept = new Set<string>();
      for (const id of plan?.tombstoneCandidates ?? []) {
        const block = this.options.dataSource.getBlock(id);
        if (block === null || !isClipboardCarriedBlockType(block.typeId)) {
          kept.add(normalizeArcaHexId(id));
        }
      }
      void this.options.commands.replaceSelection(
        null,
        true,
        false,
        kept.size > 0 ? { refusedDeletes: kept } : undefined,
      );
      return;
    }
    if (native === null) {
      return;
    }
    const low = Math.min(native.anchor.utf16, native.focus.utf16);
    const high = Math.max(native.anchor.utf16, native.focus.utf16);
    const { dataSource, commands, getActions } = this.options;
    if (typeof dataSource.replaceDocumentRange === "function") {
      void commands.replaceRange(buildSingleEditorRange(native.anchor, low, high), null, true);
      return;
    }
    void dataSource
      .replaceTextUtf16Range(native.anchor.textId, low, high - low, "")
      .catch((error: unknown) => {
        getActions().onError?.(error);
      });
  };

  private readonly onPaste = (event: ClipboardEvent): void => {
    if (editorHostOf(this.options.container, event.target as Node | null) === null) return;
    if (this.options.controller.getDocumentSelection() === null) {
      return;
    }
    const clipboard = event.clipboardData;
    if (clipboard === null) {
      return;
    }
    if ((clipboard.files?.length ?? 0) > 0 || Array.from(clipboard.items ?? []).some((i) => i.kind === "file")) return;
    event.preventDefault();
    event.stopPropagation();
    const replacement = resolveClipboardReplacement(
      (mimeType) => clipboard.getData(mimeType) ?? "",
      { linkSchemes: this.options.getLinkSchemes?.() },
    );
    if (replacement === null) {
      return;
    }
    void this.options.commands.replaceSelection(replacement, true);
  };
}

/** Attaches copy, cut and paste handling to `container`. */
export function createArcaDocumentSelectionClipboard(
  options: ArcaDocumentSelectionClipboardOptions,
): ArcaDocumentSelectionClipboard {
  return new ArcaDocumentSelectionClipboardImpl(options);
}
