import type { ArcaBlockDataSource } from "./data_source";
import {
  documentRangeTextSlices,
  planDocumentRangeEdit,
  type ArcaDocumentSelectionState,
  type ArcaDocumentTextSlice,
} from "./document_selection";
import { ARCA_EDITOR_SELECTOR } from "./document_selection_dom";
import type { ArcaEditorController } from "./editor_controller";
import { utf16OffsetToDomPoint, type ArcaEditorRect } from "./rich_text_dom";
import type { ArcaBlockActions } from "./types";

/** Name of the Custom Highlight the selected text is painted with (one per document, shared by all views). */
export const ARCA_DOCUMENT_SELECTION_HIGHLIGHT = "arca-document-selection";

const STYLE_ATTRIBUTE = "data-arca-document-selection-styles";
const STYLE_TEXT = [
  `::highlight(${ARCA_DOCUMENT_SELECTION_HIGHLIGHT}){background-color:Highlight;color:HighlightText}`,
  '[data-arca-range-selecting="true"] ::selection{background:transparent}',
  '[data-arca-in-selection="true"]:not([data-arca-rich-editor]){outline:2px solid Highlight;outline-offset:1px}',
].join("\n");

const NO_RECTS: readonly ArcaEditorRect[] = Object.freeze([]);

const installedDocuments = new WeakSet<Document>();

/** Installs the selection stylesheet once per document (constructed stylesheet when available, `<style>` otherwise). */
export function ensureArcaDocumentSelectionStyles(doc: Document): void {
  if (installedDocuments.has(doc)) {
    return;
  }
  installedDocuments.add(doc);
  try {
    const view = doc.defaultView as (Window & { CSSStyleSheet?: typeof CSSStyleSheet }) | null;
    const SheetConstructor = view === null ? undefined : view.CSSStyleSheet;
    const adopting = doc as unknown as { adoptedStyleSheets?: CSSStyleSheet[] };
    if (
      SheetConstructor !== undefined &&
      adopting.adoptedStyleSheets !== undefined &&
      typeof SheetConstructor.prototype.replaceSync === "function"
    ) {
      const sheet = new SheetConstructor();
      sheet.replaceSync(STYLE_TEXT);
      adopting.adoptedStyleSheets = [...Array.from(adopting.adoptedStyleSheets), sheet];
      return;
    }
  } catch {
    // Fall back to a <style> element below.
  }
  const style = doc.createElement("style");
  style.setAttribute(STYLE_ATTRIBUTE, "true");
  style.textContent = STYLE_TEXT;
  (doc.head ?? doc.documentElement).appendChild(style);
}

interface ArcaHighlightRegistryLike {
  set(name: string, value: unknown): unknown;
  delete(name: string): unknown;
}

type ArcaHighlightConstructor = new (...ranges: Range[]) => unknown;

function highlightSupport(): {
  readonly registry: ArcaHighlightRegistryLike;
  readonly create: ArcaHighlightConstructor;
} | null {
  const scope = globalThis as unknown as {
    CSS?: { highlights?: ArcaHighlightRegistryLike };
    Highlight?: ArcaHighlightConstructor;
  };
  const registry = scope.CSS?.highlights;
  const create = scope.Highlight;
  if (
    registry === undefined ||
    typeof registry.set !== "function" ||
    typeof create !== "function"
  ) {
    return null;
  }
  return { registry, create };
}

const activeRanges = new Map<ArcaDocumentSelectionPainter, readonly Range[]>();

function publishHighlights(): void {
  const support = highlightSupport();
  if (support === null) {
    return;
  }
  const all: Range[] = [];
  for (const ranges of activeRanges.values()) {
    all.push(...ranges);
  }
  if (all.length === 0) {
    support.registry.delete(ARCA_DOCUMENT_SELECTION_HIGHLIGHT);
    return;
  }
  support.registry.set(ARCA_DOCUMENT_SELECTION_HIGHLIGHT, new support.create(...all));
}

function rangeForSlice(host: HTMLElement, fromUtf16: number, toUtf16: number): Range | null {
  try {
    const start = utf16OffsetToDomPoint(host, fromUtf16);
    const end = utf16OffsetToDomPoint(host, toUtf16);
    const range = host.ownerDocument.createRange();
    range.setStart(start.node, start.offset);
    range.setEnd(end.node, end.offset);
    return range;
  } catch {
    return null;
  }
}

function toEditorRect(rect: DOMRect): ArcaEditorRect {
  return {
    top: rect.top,
    left: rect.left,
    right: rect.right,
    bottom: rect.bottom,
    width: rect.width,
    height: rect.height,
  };
}

export interface ArcaDocumentSelectionPaintInput {
  readonly slices: readonly ArcaDocumentTextSlice[];
  /** Whole-covered subtrees (tombstone candidates); marked when they hold no editor, or always without the Highlight API. */
  readonly wholeBlockIds: readonly string[];
  /** Every covered block; marked only without the Highlight API. */
  readonly coveredBlockIds: readonly string[];
}

/** Paints the selected text of one view. Returns the client rectangles when the engine has no Highlight API. */
export class ArcaDocumentSelectionPainter {
  private readonly container: HTMLElement;
  private marked = new Set<Element>();

  constructor(container: HTMLElement) {
    this.container = container;
  }

  paint(input: ArcaDocumentSelectionPaintInput | null): readonly ArcaEditorRect[] {
    if (input === null) {
      this.clear();
      return NO_RECTS;
    }
    const support = highlightSupport();
    this.container.setAttribute("data-arca-range-selecting", "true");
    const ranges: Range[] = [];
    const rects: ArcaEditorRect[] = [];
    const hosts = new Map<string, HTMLElement>();
    for (const el of Array.from(this.container.querySelectorAll<HTMLElement>(ARCA_EDITOR_SELECTOR))) {
      const id = el.getAttribute("data-arca-text-id");
      if (id) hosts.set(id.toLowerCase(), el);
    }
    for (const slice of input.slices) {
      if (slice.toUtf16 <= slice.fromUtf16) {
        continue;
      }
      const host = hosts.get(slice.textId);
      if (host === undefined) {
        continue;
      }
      const range = rangeForSlice(host, slice.fromUtf16, slice.toUtf16);
      if (range === null) {
        continue;
      }
      ranges.push(range);
      if (support === null) {
        const list = range.getClientRects();
        for (let i = 0; i < list.length; i += 1) {
          const rect = list[i];
          if (rect !== undefined) {
            rects.push(toEditorRect(rect));
          }
        }
      }
    }
    activeRanges.set(this, ranges);
    publishHighlights();
    this.mark(support !== null ? input.wholeBlockIds : input.coveredBlockIds, support !== null);
    return rects;
  }

  clear(): void {
    this.container.removeAttribute("data-arca-range-selecting");
    activeRanges.delete(this);
    publishHighlights();
    this.mark([], false);
  }

  private mark(blockIds: readonly string[], onlyWithoutEditor: boolean): void {
    const next = new Set<Element>();
    const wanted = new Set<string>(blockIds);
    const nodes = this.container.querySelectorAll("[data-arca-block-id]");
    for (const node of Array.from(nodes)) {
      const id = node.getAttribute("data-arca-block-id");
      if (id === null || !wanted.has(id)) {
        continue;
      }
      if (node.matches(ARCA_EDITOR_SELECTOR)) {
        continue;
      }
      if (onlyWithoutEditor && node.querySelector(ARCA_EDITOR_SELECTOR) !== null) {
        continue;
      }
      next.add(node);
    }
    for (const node of this.marked) {
      if (!next.has(node)) {
        node.removeAttribute("data-arca-in-selection");
      }
    }
    for (const node of next) {
      node.setAttribute("data-arca-in-selection", "true");
    }
    this.marked = next;
  }
}

export interface ArcaDocumentSelectionPresenterOptions {
  readonly container: HTMLElement;
  readonly controller: ArcaEditorController;
  readonly dataSource: ArcaBlockDataSource;
  readonly getActions: () => ArcaBlockActions;
}

export interface ArcaDocumentSelectionPresenter {
  readonly dispose: () => void;
}

class ArcaDocumentSelectionPresenterImpl implements ArcaDocumentSelectionPresenter {
  private readonly options: ArcaDocumentSelectionPresenterOptions;
  private readonly painter: ArcaDocumentSelectionPainter;
  private readonly unsubscribe: () => void;
  private observer: MutationObserver | null = null;
  private lastState: ArcaDocumentSelectionState | null = null;
  private disposed = false;

  constructor(options: ArcaDocumentSelectionPresenterOptions) {
    this.options = options;
    ensureArcaDocumentSelectionStyles(options.container.ownerDocument);
    this.painter = new ArcaDocumentSelectionPainter(options.container);
    this.unsubscribe = options.controller.subscribeDocumentSelection(this.onSelectionChanged);
    if (typeof MutationObserver === "function") {
      this.observer = new MutationObserver(this.onMutation);
      this.observer.observe(options.container, {
        childList: true,
        subtree: true,
        characterData: true,
      });
    }
    if (options.controller.getDocumentSelection() !== null) {
      this.onSelectionChanged();
    }
  }

  readonly dispose = (): void => {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.unsubscribe();
    if (this.observer !== null) {
      this.observer.disconnect();
      this.observer = null;
    }
    this.painter.clear();
  };

  private repaint(state: ArcaDocumentSelectionState | null): readonly ArcaEditorRect[] {
    if (state === null) {
      this.painter.paint(null);
      return NO_RECTS;
    }
    const range = this.options.controller.getDocumentRange();
    if (range === null) {
      this.painter.paint(null);
      return NO_RECTS;
    }
    const slices = documentRangeTextSlices(range, (id) => this.options.dataSource.getText(id));
    const plan = planDocumentRangeEdit(range, this.options.dataSource);
    const whole = plan === null ? [] : plan.tombstoneCandidates;
    const covered = Array.from(new Set<string>([...state.blockIds, ...whole]));
    return this.painter.paint({ slices, wholeBlockIds: whole, coveredBlockIds: covered });
  }

  private readonly onSelectionChanged = (): void => {
    if (this.disposed) {
      return;
    }
    const state = this.options.controller.getDocumentSelection();
    const wasActive = this.lastState !== null;
    this.lastState = state;
    const rects = this.repaint(state);
    const actions = this.options.getActions();
    if (state !== null && !wasActive) {
      actions.onSelectionChange?.(null);
    }
    actions.onDocumentSelectionChange?.(
      state === null ? null : Object.freeze({ ...state, rects }),
    );
  };

  private readonly onMutation = (): void => {
    if (this.disposed) {
      return;
    }
    const state = this.options.controller.getDocumentSelection();
    if (state === null) {
      return;
    }
    this.options.controller.setDocumentSelection({ anchor: state.anchor, focus: state.focus });
    if (this.options.controller.getDocumentSelection() === state) {
      this.repaint(state);
    }
  };
}

/** Paints the document selection of one view and notifies the host hooks. `dispose` clears everything. */
export function createArcaDocumentSelectionPresenter(
  options: ArcaDocumentSelectionPresenterOptions,
): ArcaDocumentSelectionPresenter {
  return new ArcaDocumentSelectionPresenterImpl(options);
}
