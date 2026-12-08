// apps/Arca9SectionHarness/harness.mjs
import { createElement, useState, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import * as collab from "@arca9/collab/browser";
import { ArcaReactStore } from "@arca9/react";
import * as blocks from "@arca9/react/blocks";
import { DOCUMENT_ID_HEX, SCOPE_ID_HEX } from "./lib/constants.mjs";
import { MENTION_PEOPLE, SECTION_TYPE_ID, SEED, SLASH_ITEMS, seedDocument } from "./seed.mjs";

// ===================================================================== 1. configuration (URL query)
const query = new URLSearchParams(window.location.search);
const MODE = query.get("mode") === "relay" ? "relay" : "local";
const REPLICA = query.get("replica") === "B" ? "B" : "A";
const RELAY_URL = query.get("relay");
const USE_TICKETS = query.get("auth") === "1";
const ACTOR_HEX = Object.freeze({ A: "11".repeat(16), B: "22".repeat(16) });
// Performance canary options (apps/Arca9SectionHarness/perf/canary.mjs): extra seeded paragraphs and a single rendered pane.
const PERF_BLOCKS = Math.max(0, Math.min(5000, Number.parseInt(query.get("perfBlocks") ?? "0", 10) || 0));
const SINGLE_PANE = query.get("single") === "1";
const EDITABLE_RELAY = query.has("editable") ? query.get("editable") === "1" : REPLICA === "A";
// Target options of G4 and G10 passed to ArcaDocumentView. alpha.3's ArcaDocumentView destructures a fixed list of props
// (document_view.tsx:192-207, no rest spread), so these are ignored today and never reach the DOM. Ruling 12: boundaryChars is "(,".
const MENTION_TRIGGER_OPTION = Object.freeze({ boundaryChars: "(,", appendSpace: true });
const LINK_SCHEMES = Object.freeze(["http", "https", "mailto", "tel"]);

// ===================================================================== 2. shared state, events, small utilities
// Event record shapes: flows order section 2.4 (table in section 4.4.2 of the harness order).
const events = { slash: [], mention: [], pasteFiles: [], pasteUrl: [], dropFiles: [], blockDrop: [], refused: [], errors: [], triggerKeys: [] };
const lockedSectionIds = new Set();
const readOnlyBlockIds = new Set();
const policyListeners = new Set();
const triggerState = { slash: { open: false, query: "", blockId: null }, mention: { open: false, query: "", blockId: null } };
let rt = null;            // the runtime, set by boot()
let bootError = null;
let ticketFetchCount = 0;
let checkpointToken = null;
let lastBlockIndicator = null; // last indicator received through actions.onBlockDropIndicator (G5)
let activeDrag = null;         // { blockId, session } while a package block-drag session is forwarded (section 6)

const norm = (id) => (typeof id === "string" ? id.toLowerCase() : id);
const errorResult = (error) => ({ ok: false, code: String(error?.code ?? error?.name ?? "error"), message: String(error?.message ?? error) });
function pushError(source, error) {
  const record = { source, message: String(error?.message ?? error) };
  if (error && error.code !== undefined && error.code !== null) record.code = String(error.code);
  events.errors.push(record);
}
function jsonSafe(value) {
  try {
    return JSON.parse(JSON.stringify(value, (_key, v) => (typeof v === "bigint" ? v.toString() : v instanceof Uint8Array ? Array.from(v) : v)));
  } catch {
    return { unserializable: String(value) };
  }
}
async function waitUntil(predicate, timeoutMs, label) {
  const deadline = performance.now() + timeoutMs;
  for (;;) {
    if (predicate()) return;
    if (performance.now() > deadline) throw new Error(`timeout (${timeoutMs} ms) waiting for: ${label}`);
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
}
window.addEventListener("error", (event) => pushError("window.error", event.error ?? event.message));
window.addEventListener("unhandledrejection", (event) => pushError("unhandledrejection", event.reason));

// CborValue (ARCA/connectors/typescript/src/cbor_codec.ts:7-18) -> JSON. Integers become numbers when safe, else strings.
function cborToJson(value) {
  switch (value.kind) {
    case "uint":
    case "nint": {
      const n = Number(value.value);
      return Number.isSafeInteger(n) ? n : value.value.toString();
    }
    case "text":
    case "bool":
      return value.value;
    case "null":
      return null;
    case "bytes":
      return Array.from(value.value, (b) => b.toString(16).padStart(2, "0")).join("");
    case "array":
      return value.value.map(cborToJson);
    case "map": {
      const out = {};
      for (const [k, v] of value.value) out[k.kind === "text" ? k.value : JSON.stringify(cborToJson(k))] = cborToJson(v);
      return out;
    }
    default:
      return null;
  }
}
// BlockNode.fields holds scalars only: compound CBOR values are returned as a JSON string.
function scalarFromCbor(value) {
  const json = cborToJson(value);
  return json !== null && typeof json === "object" ? JSON.stringify(json) : json;
}

// ===================================================================== 3. tree(): built from the data source, never from the DOM
// Verified readers: getRootChildren/getBlock/getSlotChildren/getText (data_source.ts:97-129), block snapshot shape
// (types.ts:38-45), text snapshot shape (types.ts:50-55), readBlockPrimaryOwnedTextId/readBlockStringField/
// getBlockSortedSlotNames/getBlockSlotChildren (index.ts:3-15). Mark and inline indices are SCALAR indices in the data
// source (read_surface.ts:83-94); the tree converts them to UTF-16 offsets with scalarIndexToUtf16Offset
// (editor_commands.ts:340, exported index.ts:99). Marks explicitly cleared (bool false) are not reported.
// A mark's `value` is the CBOR value as JSON: `true` for bold, `{url}` for a link.
function buildBlockNode(ds, blockId) {
  const block = ds.getBlock(blockId);
  if (!block) return null;
  const textId = blocks.readBlockPrimaryOwnedTextId(block);
  const snapshot = textId ? ds.getText(textId) : null;
  const text = snapshot ? snapshot.visibleText : "";
  const marks = snapshot
    ? snapshot.marks
        .filter((m) => !(m.value.kind === "bool" && m.value.value === false))
        .map((m) => ({ key: m.key, start: blocks.scalarIndexToUtf16Offset(text, m.start), end: blocks.scalarIndexToUtf16Offset(text, m.end), value: cborToJson(m.value) }))
    : [];
  const inlines = snapshot ? snapshot.inlines.map((i) => ({ kind: i.kind, offset: blocks.scalarIndexToUtf16Offset(text, i.index), value: cborToJson(i.value) })) : [];
  const fields = {};
  for (const [name, field] of block.fields) {
    if (field.kind === "value" && field.isSet) fields[name] = scalarFromCbor(field.value);
  }
  const slots = {};
  for (const slotName of blocks.getBlockSortedSlotNames(block)) {
    slots[slotName] = blocks.getBlockSlotChildren(block, slotName).map((childId) => buildBlockNode(ds, childId)).filter((node) => node !== null);
  }
  return { id: block.id, type: block.typeId, text, marks, inlines, fields, slots, readOnly: readOnlyBlockIds.has(block.id) };
}
function buildTree(ds) {
  return ds.getRootChildren().map((id) => {
    const block = ds.getBlock(id);
    if (block && block.typeId === SECTION_TYPE_ID) {
      return {
        key: blocks.readBlockStringField(block, "section_key"),
        id: block.id,
        type: block.typeId,
        title: blocks.readBlockStringField(block, "title") ?? "",
        description: blocks.readBlockStringField(block, "description") ?? "",
        locked: lockedSectionIds.has(block.id),
        blocks: blocks.getBlockSlotChildren(block, "content").map((childId) => buildBlockNode(ds, childId)).filter((node) => node !== null),
      };
    }
    // A non-section at ScopeRoot is a violation; it is reported, never hidden (extension: key null, type set).
    return { key: null, id, type: block ? block.typeId : null, title: "", description: "", locked: false, blocks: block ? [buildBlockNode(ds, id)] : [] };
  });
}
function findBlockByText(tree, text) {
  const visit = (node) => {
    if (node.text === text) return node;
    for (const slotName of Object.keys(node.slots)) {
      for (const child of node.slots[slotName]) {
        const hit = visit(child);
        if (hit) return hit;
      }
    }
    return null;
  };
  for (const section of tree) {
    for (const node of section.blocks) {
      const hit = visit(node);
      if (hit) return hit;
    }
  }
  return null;
}
function sectionIdByKey(ds, key) {
  for (const id of ds.getRootChildren()) {
    const block = ds.getBlock(id);
    if (block && block.typeId === SECTION_TYPE_ID && blocks.readBlockStringField(block, "section_key") === key) return block.id;
  }
  return null;
}
function seedLooksComplete(ds) {
  const roots = ds.getRootChildren();
  if (roots.length !== SEED.length) return false;
  return SEED.every((section, index) => {
    const block = ds.getBlock(roots[index]);
    return block !== null && blocks.getBlockSlotChildren(block, "content").length === section.blocks.length;
  });
}

// ===================================================================== 4. policy, guard, registry
// The host policy that Irrumpe's Front will supply (ruling 10): locked sections refuse delete, move, convert and duplicate; ScopeRoot accepts only section containers
// (create and move); read-only blocks. Moving a block from one section into another is allowed. It is consulted ONLY through createArcaGuardedBlockDataSource, which
// does not exist in alpha.3 (verified absent in src and in dist), so today it is never called.
// Intent shape (G2-G3-G6-design.md): { kind, blockId, targetBlockId?, target?, field?, spec? }. `create` carries `blockId: null`, the RESOLVED destination in `target` and (ruling 9)
// the create spec in `spec`; `move` carries the resolved destination in `target`. `target` is read first, then `placement.target`, then `placement` itself (the contract's name).
function makePolicy(getInner) {
  const isSection = (id) => (id ? getInner().getBlock(id)?.typeId === SECTION_TYPE_ID : false);
  const targetOf = (command) => command.target ?? command.placement?.target ?? command.placement ?? null;
  const createsSection = (spec) => !!spec && spec.kind === "custom" && spec.typeId === SECTION_TYPE_ID;
  function reasonToRefuse(command) {
    const kind = command.kind;
    const id = norm(command.blockId);
    if (["delete", "move", "convert", "duplicate"].includes(kind) && id && lockedSectionIds.has(id)) return "section is locked";
    const target = targetOf(command);
    if (kind === "create" && target && target.kind === "scopeRoot" && !createsSection(command.spec)) return "only sections may sit at the scope root";
    if (kind === "move" && target) {
      const movingSection = isSection(id);
      if (target.kind === "scopeRoot" && !movingSection) return "only sections may sit at the scope root";
      if (target.kind === "slot" && movingSection) return "a section may not leave the scope root";
    }
    const touchesBlock = ["delete", "merge", "convert", "move", "indent", "split", "editText", "setField"].includes(kind);
    if (touchesBlock && ((id && readOnlyBlockIds.has(id)) || (command.targetBlockId && readOnlyBlockIds.has(norm(command.targetBlockId))))) return "block is read-only";
    return null;
  }
  return {
    canExecute: (command) => reasonToRefuse(command) === null,
    isBlockReadOnly: (blockId) => readOnlyBlockIds.has(norm(blockId)),
    // Optional hook of the G2 design: lets the host change locks at runtime so the guard re-renders the affected blocks. Ignored by alpha.3.
    subscribe(listener) {
      policyListeners.add(listener);
      return () => policyListeners.delete(listener);
    },
  };
}
const notifyPolicy = () => {
  for (const listener of [...policyListeners]) listener();
};
// Feature detection through the NAMESPACE (never a named import). Today: undefined -> the inner data source is used.
const hasGuard = () => typeof blocks.createArcaGuardedBlockDataSource === "function";
function wrapWithGuard(inner, policy) {
  return hasGuard() ? blocks.createArcaGuardedBlockDataSource(inner, policy) : inner;
}

function renderSection(context) {
  const { block } = context;
  const key = blocks.readBlockStringField(block, "section_key") ?? "";
  const title = blocks.readBlockStringField(block, "title") ?? "";
  const description = blocks.readBlockStringField(block, "description") ?? "";
  return createElement(
    "section",
    { "data-arca-block-id": block.id, "data-arca-block-type": SECTION_TYPE_ID, "data-section-key": key },
    createElement(
      "header",
      { "data-section-header": "true", contentEditable: false },
      createElement("h2", { "data-section-title": "true", contentEditable: false }, title),
      createElement("p", { "data-section-description": "true", contentEditable: false }, description),
    ),
    // renderSlot and its emptyFallback option exist today (registry.tsx:60-66, :378-410).
    createElement(
      "div",
      { "data-section-content": "true" },
      context.renderSlot("content", { emptyFallback: createElement("div", { "data-section-empty": "true", contentEditable: false }, "Sección vacía") }),
    ),
  );
}
function createHarnessRegistry() {
  // standard + clone + register: registry.tsx:222-243 and :288-296; same pattern as the demo (seed_document.mjs:896-900).
  const registry = blocks.ArcaBlockRendererRegistry.standard.clone();
  registry.register(SECTION_TYPE_ID, renderSection, 1);
  return registry;
}

// ===================================================================== 5. host menus (slash and mention) and their keyboard hook
const menuUi = {
  slash: { active: 0, items: [], trigger: null, key: null, bump: () => {} },
  mention: { active: 0, items: [], trigger: null, key: null, bump: () => {} },
};
const itemIdOf = (kind, item) => (kind === "slash" ? item.id : item.ref);
function itemsFor(kind, trigger) {
  const q = trigger.query.trim().toLowerCase();
  if (kind === "slash") {
    return q ? SLASH_ITEMS.filter((i) => i.id.includes(q) || i.label.toLowerCase().includes(q) || i.keywords.includes(q)) : SLASH_ITEMS;
  }
  return q ? MENTION_PEOPLE.filter((p) => p.label.toLowerCase().includes(q) || p.ref.toLowerCase().includes(q)) : MENTION_PEOPLE;
}
// Records the controller's trigger on events.slash / events.mention: "open" the first time the trigger is non-null, "update" on every later evaluation
// while it stays open (the package calls onSlashTrigger(next) on each evaluation, rich_text.tsx:1403-1419), "close" when it becomes null.
function recordTrigger(kind, trigger) {
  const state = triggerState[kind];
  if (trigger === null) {
    state.open = false;
    events[kind].push({ phase: "close", query: state.query, blockId: state.blockId });
    return;
  }
  const phase = state.open ? "update" : "open";
  state.open = true;
  state.query = trigger.query;
  state.blockId = trigger.blockId;
  events[kind].push({ phase, query: trigger.query, blockId: trigger.blockId });
}
async function chooseItem(kind, item, trigger) {
  const base = { phase: "select", query: trigger.query, blockId: trigger.blockId };
  try {
    if (kind === "slash") {
      await trigger.replaceTriggerWithBlock(item.spec); // editor_controller.ts:45-56 (types.ts: ArcaSlashTriggerEvent)
      events.slash.push({ ...base, itemId: item.id });
    } else {
      await trigger.insertMention(item.ref, item.label); // ArcaMentionTriggerEvent.insertMention (types.ts)
      events.mention.push({ ...base, ref: item.ref, label: item.label });
    }
    return { ok: true };
  } catch (error) {
    pushError(`menu.${kind}.select`, error);
    return errorResult(error);
  }
}
// Target hook (G4): actions.onTriggerKeyDown({kind, key, event, trigger}) => boolean. alpha.3 never calls it (verified absent).
// The harness handles ArrowUp, ArrowDown, Enter and Tab; it returns false for Escape and everything else so that the
// EDITOR's default (the package under test) handles them (ruling 12). Every call is recorded in events.triggerKeys.
function handleTriggerKey(payload) {
  const kind = payload?.kind;
  const key = payload?.key ?? payload?.event?.key;
  events.triggerKeys.push({ kind, key });
  const ui = menuUi[kind];
  if (!ui || !ui.trigger) return false;
  const last = Math.max(0, ui.items.length - 1);
  if (key === "ArrowDown") {
    ui.active = Math.min(last, ui.active + 1);
    payload.event?.preventDefault?.();
    ui.bump();
    return true;
  }
  if (key === "ArrowUp") {
    ui.active = Math.max(0, ui.active - 1);
    payload.event?.preventDefault?.();
    ui.bump();
    return true;
  }
  if (key === "Enter" || key === "Tab") {
    const item = ui.items[ui.active];
    if (!item) return false;
    payload.event?.preventDefault?.();
    void chooseItem(kind, item, ui.trigger);
    return true;
  }
  return false;
}
function HostMenu({ rt: runtime, kind }) {
  const controller = runtime.primary.controller;
  const subscribe = kind === "slash" ? controller.subscribeSlashTrigger : controller.subscribeMentionTrigger; // editor_controller.ts:259, :278 (stable arrow properties)
  const getTrigger = kind === "slash" ? controller.getSlashTrigger : controller.getMentionTrigger;
  const trigger = useSyncExternalStore(subscribe, getTrigger, getTrigger);
  const [, setTick] = useState(0);
  const ui = menuUi[kind];
  ui.bump = () => setTick((n) => n + 1);
  if (!trigger) {
    ui.trigger = null;
    ui.items = [];
    ui.key = null;
    return null; // visibility == "the controller trigger is not null"; no other close logic exists
  }
  const items = itemsFor(kind, trigger);
  const key = `${trigger.blockId ?? ""}:${trigger.triggerStartUtf16}:${trigger.query}`;
  if (ui.key !== key) {
    ui.key = key;
    ui.active = 0;
  }
  ui.trigger = trigger;
  ui.items = items;
  ui.active = Math.min(ui.active, Math.max(0, items.length - 1));
  const rect = trigger.boundingRect;
  const top = rect ? Math.min(window.innerHeight - 290, Math.max(12, rect.bottom + 6)) : 120;
  const left = rect ? Math.max(12, Math.min(window.innerWidth - 270, rect.left)) : 28;
  return createElement(
    "div",
    // data-arca-trigger-surface (G4 design): the package must not dismiss the trigger when focus or a click goes to this element.
    { className: "harness-menu", role: "listbox", "data-harness-menu": kind, "data-arca-trigger-surface": "true", style: { top: `${top}px`, left: `${left}px` } },
    items.length === 0
      ? createElement("div", { className: "harness-menu__empty", "data-harness-empty": "true" }, "Sin resultados")
      : items.map((item, index) =>
          createElement(
            "button",
            {
              key: itemIdOf(kind, item),
              type: "button",
              role: "option",
              className: "harness-menu__item",
              "data-harness-item": itemIdOf(kind, item),
              "aria-selected": index === ui.active ? "true" : "false",
              onMouseDown: (event) => event.preventDefault(),
              onClick: () => {
                void chooseItem(kind, item, trigger);
              },
            },
            item.label,
          ),
        ),
  );
}

// ===================================================================== 6. drop indicator, inline atom hook and block-drag forwarding (target hooks G5, G10)
let dropIndicator = null;
const dropListeners = new Set();
const subscribeDrop = (listener) => {
  dropListeners.add(listener);
  return () => dropListeners.delete(listener);
};
const getDrop = () => dropIndicator;
function setDropIndicator(next) {
  dropIndicator = next ? jsonSafe(next) : null;
  for (const listener of dropListeners) listener();
}
// Indicator payload (G4-G5-G7-G8-G10-design.md): {blockId, position, rect} | null. The fallback to {blockId, position} alone draws at the block's own box.
function indicatorRect(indicator) {
  if (indicator.rect && typeof indicator.rect.top === "number") {
    const r = indicator.rect;
    return { left: r.left, top: r.top, bottom: r.bottom ?? r.top + (r.height ?? 0), width: r.width ?? (r.right ?? r.left) - r.left };
  }
  const id = indicator.blockId ?? indicator.targetBlockId;
  const el = id ? document.querySelector(`[data-harness-replica] [data-arca-block-id="${id}"]`) : null;
  const r = el ? el.getBoundingClientRect() : null;
  return r ? { left: r.left, top: r.top, bottom: r.bottom, width: r.width } : null;
}
function DropIndicator() {
  const indicator = useSyncExternalStore(subscribeDrop, getDrop, getDrop);
  if (!indicator) return null;
  const rect = indicatorRect(indicator);
  if (!rect) return null;
  const y = indicator.position === "after" ? rect.bottom : rect.top;
  return createElement("div", { "data-harness-drop-indicator": String(indicator.position ?? "unknown"), style: { left: `${rect.left}px`, top: `${y}px`, width: `${rect.width}px` } });
}
function renderHostAtom(atom, defaultNode) {
  const kind = atom?.kind ?? atom?.inlineKind ?? null;
  if (kind !== "core.mention") return defaultNode;
  const raw = atom.value;
  const value = raw && typeof raw.kind === "string" ? cborToJson(raw) : raw ?? {};
  const ref = typeof value.ref === "string" ? value.ref : "";
  const label = typeof value.label === "string" && value.label.length > 0 ? value.label : ref;
  return createElement("span", { "data-host-mention": ref, className: "harness-mention" }, `@${label}`);
}
// Block-drag forwarding. The package's session (controller.startBlockDrag, G5 design) is headless: the HOST forwards the pointer. The harness only passes coordinates
// to session.updatePointer and calls session.drop() on release; the package resolves the placement, publishes it through onBlockDropIndicator and moves the block through the guard.
// One events.blockDrop record is written per pointer release of a drag the harness started: accepted = what drop() resolved, placement = the last indicator when accepted, else null.
function onDragPointerMove(event) {
  if (activeDrag) activeDrag.session.updatePointer(event.clientX, event.clientY);
}
async function onDragPointerUp(event) {
  const drag = activeDrag;
  if (!drag) return;
  endDragForwarding();
  let accepted = false;
  let placement = null;
  try {
    drag.session.updatePointer(event.clientX, event.clientY);
    placement = lastBlockIndicator; // read BEFORE drop() clears the indicator
    accepted = (await drag.session.drop()) === true;
  } catch (error) {
    pushError("blockDrag.drop", error);
  }
  events.blockDrop.push({ blockId: drag.blockId, accepted, placement: accepted ? placement : null });
}
function onDragPointerCancel() {
  const drag = activeDrag;
  if (!drag) return;
  endDragForwarding();
  try {
    drag.session.cancel();
  } catch (error) {
    pushError("blockDrag.cancel", error);
  }
}
function beginDragForwarding(blockId, session) {
  activeDrag = { blockId, session };
  lastBlockIndicator = null;
  window.addEventListener("pointermove", onDragPointerMove, true);
  window.addEventListener("pointerup", onDragPointerUp, true);
  window.addEventListener("pointercancel", onDragPointerCancel, true);
}
function endDragForwarding() {
  window.removeEventListener("pointermove", onDragPointerMove, true);
  window.removeEventListener("pointerup", onDragPointerUp, true);
  window.removeEventListener("pointercancel", onDragPointerCancel, true);
  activeDrag = null;
}

// ===================================================================== 7. actions (host hooks)
// Existing hooks (types.ts:183-203): onError, onSlashTrigger, onMentionTrigger, onPasteFiles, onPasteUrl, resolveBlobURL.
// onBeforeBlockDelete is NOT set (it "stays as it is" per the contract and the harness does not lock through it).
// Target hooks (onTriggerKeyDown, onDropFiles, onBlockDropIndicator, onCommandRefused, renderInlineAtom) are plain extra keys on the actions
// object; alpha.3 never reads them (verified absent), so today they are inert and never throw. ONE frozen object is built and passed to
// BOTH document views (ruling 12): ArcaBlockNode is React.memo'd on `actions` (document_view.tsx:62-161).
function makeActions() {
  return Object.freeze({
    onError(error) {
      pushError("onError", error);
    },
    onSlashTrigger(trigger) {
      recordTrigger("slash", trigger);
    },
    onMentionTrigger(trigger) {
      recordTrigger("mention", trigger);
    },
    onPasteFiles(files, ctx) {
      events.pasteFiles.push({ blockId: ctx.blockId, names: files.map((file) => file.name) });
      return true; // handled: the editor inserts nothing (rich_text.tsx:2667-2672)
    },
    onPasteUrl(url, ctx) {
      events.pasteUrl.push({ blockId: ctx.blockId, url });
      return false; // ruling 12: not handled, the default URL behaviour continues (rich_text.tsx:2680-2702)
    },
    resolveBlobURL() {
      return null;
    },
    onTriggerKeyDown: handleTriggerKey,
    onDropFiles(files, placement) {
      events.dropFiles.push({ names: files.map((file) => file.name), placement: jsonSafe(placement) });
      return true;
    },
    onBlockDropIndicator(indicator) {
      lastBlockIndicator = indicator ? jsonSafe(indicator) : null;
      setDropIndicator(indicator);
    },
    // G2 design: the editor tells the host about a refusal it swallowed. host.command refusals are recorded in runCommand instead; each refusal is recorded at exactly one place.
    onCommandRefused(intent) {
      events.refused.push({ kind: intent?.kind ?? null, blockId: intent?.blockId ?? null, code: "CommandRefused" });
    },
    renderInlineAtom(atom, defaultNode) {
      return renderHostAtom(atom, defaultNode);
    },
  });
}

// ===================================================================== 8. runtime creation
function makeReplica(label, store, registry, actions) {
  const inner = blocks.createArcaEmbeddedBlockDataSource(store); // data_source.ts:1998-2003; autoAttach defaults to true
  const policy = makePolicy(() => inner);
  return {
    label,
    store,
    inner,                                // reads (tree, remote ops) go to the unguarded source
    ds: wrapWithGuard(inner, policy),     // everything the editor and host.command do goes through the guard when it exists
    controller: new blocks.ArcaEditorController(),
    localState: new blocks.ArcaBlockLocalState(),
    actions,                              // the SAME object for every replica of the page (ruling 12)
    registry,
  };
}
function makeRuntime(mode, primary, secondary, session) {
  const replicas = secondary ? [primary, secondary] : [primary];
  const subscribeAny = (listener) => {
    const unsubscribers = replicas.map((r) => r.store.subscribe(listener));
    if (session) unsubscribers.push(session.subscribe(listener));
    return () => {
      for (const unsubscribe of unsubscribers) unsubscribe();
    };
  };
  const getVersion = () => `${replicas.map((r) => r.store.getSnapshot().revision).join("|")}|${session ? session.getSnapshot().status : "local"}`;
  return { mode, primary, secondary, replicas, session, subscribeAny, getVersion };
}

async function createLocalRuntime() {
  const ids = (actorIdHex) => ({ documentIdHex: DOCUMENT_ID_HEX, scopeIdHex: SCOPE_ID_HEX, actorIdHex });
  const storeA = ArcaReactStore.create(ids(ACTOR_HEX.A));
  const storeB = ArcaReactStore.create(ids(ACTOR_HEX.B));
  // In-process bridge: verbatim logic of the demo (app.mjs:235-250, :279-281).
  let syncing = false;
  const syncFrom = (source, target) => {
    if (syncing) return;
    syncing = true;
    try {
      for (const change of source.drainOutboundChanges()) target.applyChange(change);
    } finally {
      syncing = false;
    }
  };
  storeA.subscribeOutboundChanges(() => syncFrom(storeA, storeB));
  storeB.subscribeOutboundChanges(() => syncFrom(storeB, storeA));
  await seedDocument(storeA, { collab, blocks, extraParagraphs: PERF_BLOCKS });
  performance.mark("harness:seeded");
  syncFrom(storeA, storeB); // demo app.mjs:301-302
  syncFrom(storeB, storeA);
  const registry = createHarnessRegistry();
  const actions = makeActions();
  const primary = makeReplica("A", storeA, registry, actions);
  const secondary = makeReplica("B", storeB, registry, actions);
  return { ...makeRuntime("local", primary, secondary, null), registry };
}

// Ticket provider (ruling 8: passed as the existing `ticket` option, a function). GET /ticket?replica=A|B returns { ticket }; the server owns the claims and the lifetime (section 4.3).
function makeTicketProvider() {
  return async () => {
    ticketFetchCount += 1;
    const response = await fetch(`/ticket?replica=${REPLICA}`, { cache: "no-store" });
    if (!response.ok) throw new Error(`ticket mint failed with HTTP ${response.status}`);
    return (await response.json()).ticket;
  };
}
async function createRelayRuntime() {
  if (!RELAY_URL || !/^wss?:\/\//.test(RELAY_URL)) throw new Error("mode=relay needs ?relay=ws://host:port");
  const store = ArcaReactStore.create({ documentIdHex: DOCUMENT_ID_HEX, scopeIdHex: SCOPE_ID_HEX, actorIdHex: ACTOR_HEX[REPLICA] });
  const session = new collab.ArcaRelaySyncSession({
    sessionIdHex: ACTOR_HEX[REPLICA],
    document: store.session,
    ticket: USE_TICKETS ? makeTicketProvider() : undefined, // exists today (relay_sync.ts:196); a function is called on every connect, reconnect and TokenExpired refresh
    autoReconnect: true, // ruling 8: target option of G3 (same name as ArcaThinClient's, thin_client.ts:465,487); alpha.3's constructor ignores it
  });
  try { await session.connect(RELAY_URL); } catch (error) { throw new Error(`relay_connect_failed: ${error?.message ?? error}`); } // rejects on failure -> `ready` rejects. There is NO fallback to local replicas.
  const registry = createHarnessRegistry();
  const primary = makeReplica(REPLICA, store, registry, makeActions());
  if (REPLICA === "A") {
    if (store.rootChildren().length === 0) await seedDocument(store, { collab, blocks });
    await waitUntil(
      () => store.pendingOutboundChangeCount() + session.getSnapshot().inFlightRequestCount === 0 && session.getSnapshot().status === "connected",
      20000,
      "the seed to be flushed to the relay",
    );
  } else {
    await waitUntil(() => seedLooksComplete(primary.inner), 20000, "replica B to receive the seeded document from the relay");
  }
  return { ...makeRuntime("relay", primary, null, session), registry };
}

// ===================================================================== 9. React shell
function StatusBar({ rt: runtime }) {
  useSyncExternalStore(runtime.subscribeAny, runtime.getVersion, runtime.getVersion);
  const revisions = runtime.replicas
    .map((r) => {
      const snap = r.store.getSnapshot();
      return snap.stateHashHex
        ? `${r.label}:r${snap.revision}(${snap.stateHashHex.slice(0, 10)})`
        : `${r.label}:r${snap.revision}`;
    })
    .join("  ");
  const converged =
    runtime.mode === "local"
      ? runtime.primary.store.pendingOutboundChangeCount() === 0 &&
        runtime.secondary.store.pendingOutboundChangeCount() === 0
      : runtime.session.getSnapshot().status === "connected" &&
        bridge.connection.pendingChanges() === 0;
  return createElement(
    "div",
    { className: "harness-status", "data-harness-status": "true", "data-harness-converged": converged ? "true" : "false" },
    createElement("span", null, `mode=${runtime.mode}`),
    createElement("span", null, revisions),
    createElement("span", null, `converged=${converged}`),
    runtime.mode === "relay" ? createElement("span", null, `relay=${bridge.connection.status()}`) : null,
  );
}
function Pane({ replica, editable, rt: runtime }) {
  return createElement(
    "div",
    { className: "harness-pane", "data-harness-pane": replica.label },
    createElement("div", { className: "harness-pane__header" }, `Réplica ${replica.label}${editable ? " (editable)" : " (solo lectura)"}`),
    // document_view.tsx:192-207 cannot carry extra attributes, so the contract's [data-harness-replica] root is this wrapper div.
    createElement(
      "div",
      { "data-harness-replica": replica.label },
      createElement(blocks.ArcaDocumentView, {
        dataSource: replica.ds,
        registry: runtime.registry,
        localState: replica.localState,
        controller: replica.controller,
        isEditable: editable,
        actions: replica.actions,
        mentionTrigger: MENTION_TRIGGER_OPTION, // ignored today
        linkSchemes: LINK_SCHEMES,              // ignored today
      }),
    ),
  );
}
function HarnessApp({ rt: runtime }) {
  const panes =
    runtime.mode === "local"
      ? [
          createElement(Pane, { key: "A", replica: runtime.primary, editable: true, rt: runtime }),
          SINGLE_PANE ? null : createElement(Pane, { key: "B", replica: runtime.secondary, editable: false, rt: runtime }),
        ]
      : [createElement(Pane, { key: runtime.primary.label, replica: runtime.primary, editable: EDITABLE_RELAY, rt: runtime })];
  return createElement(
    "div",
    { className: "harness-shell", "data-harness-ready": "true", "data-harness-mode": runtime.mode },
    createElement(StatusBar, { rt: runtime }),
    createElement(HostMenu, { rt: runtime, kind: "slash" }),
    createElement(HostMenu, { rt: runtime, kind: "mention" }),
    createElement(DropIndicator, null),
    createElement("main", { className: "harness-grid", "data-harness-layout": runtime.mode }, ...panes),
  );
}

// ===================================================================== 10. window.__SECTIONS__
const need = () => {
  if (rt === null) throw new Error("harness usage: the runtime is not ready; await window.__SECTIONS__.ready first");
  return rt;
};
const replicaOf = (label) => {
  const r = need();
  return label === "B" && r.secondary ? r.secondary : r.primary; // in relay mode the page holds one replica and every label means it
};
const remoteReplica = () => {
  const r = need();
  const replica = r.secondary ?? (REPLICA === "B" ? r.primary : null);
  if (!replica) throw new Error("harness usage: remote.* acts on replica B (local mode) or on a page opened with replica=B (relay mode)");
  return replica;
};
const textIdOf = (ds, blockId) => {
  const block = ds.getBlock(blockId);
  if (!block) throw new Error(`harness usage: unknown block ${blockId}`);
  const textId = blocks.readBlockPrimaryOwnedTextId(block);
  if (!textId) throw new Error(`harness usage: block ${blockId} has no owned text`);
  return textId;
};
const ok = (result) => ({ ok: true, result: jsonSafe(result) });
const notImplemented = (message) => ({ ok: false, code: "not_implemented", message });

// host.command names (flows order, section 2.3) and the guard intent kind each one maps to (G2-G3-G6-design.md).
const COMMAND_KIND = Object.freeze({ createBlock: "create", deleteBlock: "delete", moveBlock: "move", convertBlock: "convert", duplicate: "duplicate", editText: "editText" });
async function runCommand(name, args = {}) {
  if (!Object.keys(COMMAND_KIND).includes(name)) throw new Error(`harness usage: unknown command ${name}; supported: ${Object.keys(COMMAND_KIND).join(", ")}`);
  const replica = need().primary;
  // Usage validation happens BEFORE anything else so that a malformed call throws (flow "error") and is never reported as a product refusal or as not_implemented.
  if (name === "createBlock") {
    if (!args.spec || typeof args.spec.kind !== "string") throw new Error("harness usage: createBlock needs {spec, placement?}");
  } else {
    if (typeof args.blockId !== "string" || !replica.inner.getBlock(args.blockId)) throw new Error(`harness usage: unknown block ${args.blockId}`);
    if (name === "moveBlock" && !(args.target && args.before && args.after)) throw new Error("harness usage: moveBlock needs {blockId, target, before, after}");
    if (name === "convertBlock" && (!args.spec || typeof args.spec.kind !== "string")) throw new Error("harness usage: convertBlock needs {blockId, spec}");
    if (name === "editText" && !(Number.isInteger(args.startUtf16) && Number.isInteger(args.deleteLenUtf16) && typeof args.text === "string")) {
      throw new Error("harness usage: editText needs {blockId, startUtf16, deleteLenUtf16, text}");
    }
  }
  const textId = name === "editText" ? textIdOf(replica.inner, args.blockId) : null;
  // Ruling 3: a command whose safety depends on a capability the package does not have is NOT executed. Without createArcaGuardedBlockDataSource the harness policy cannot
  // refuse anything, so delete, move, convert, duplicate and editText answer not_implemented and a RED run never deletes, moves or converts a section. createBlock needs no
  // missing capability and executes (it is the positive control of G2-01 and the setup tool of many flows). duplicate also needs ds.duplicateBlock (ruling 9).
  if (name !== "createBlock" && !hasGuard()) return notImplemented("createArcaGuardedBlockDataSource does not exist in this package version: the command was not executed");
  if (name === "duplicate" && typeof replica.ds.duplicateBlock !== "function") return notImplemented("ArcaBlockDataSource.duplicateBlock does not exist in this package version: the command was not executed");
  try {
    switch (name) {
      case "createBlock":
        return ok(await replica.ds.createBlock(args.spec, args.placement));
      case "deleteBlock":
        return ok(await replica.ds.deleteBlock(args.blockId));
      case "moveBlock":
        await replica.ds.moveBlock(args.blockId, args.target, args.before, args.after);
        return ok(null);
      case "convertBlock":
        return ok(await replica.ds.convertBlock(args.blockId, args.spec));
      case "duplicate":
        return ok(await replica.ds.duplicateBlock(args.blockId));
      case "editText":
        await replica.ds.replaceTextUtf16Range(textId, args.startUtf16, args.deleteLenUtf16, args.text);
        return ok(null);
      default:
        throw new Error(`harness usage: unreachable command ${name}`);
    }
  } catch (error) {
    // A guard refusal arrives here as {ok:false, code:"CommandRefused"} once the guard exists (ArcaBlockCommandRefusedError, code "CommandRefused").
    if (error?.code === "CommandRefused") events.refused.push({ kind: error.intent?.kind ?? COMMAND_KIND[name], blockId: error.intent?.blockId ?? args.blockId ?? null, code: "CommandRefused" });
    return errorResult(error);
  }
}

const bridge = {
  mode: MODE,
  replica: MODE === "relay" ? REPLICA : "A",
  ready: null, // assigned below
  tree: (replica = "A") => buildTree(replicaOf(replica).inner),
  rootTypes: (replica = "A") => {
    const ds = replicaOf(replica).inner;
    return ds.getRootChildren().map((id) => ds.getBlock(id)?.typeId ?? null);
  },
  stateHash: (replica = "A") => replicaOf(replica).store.stateHashHex(),
  isConverged() {
    const r = need();
    if (r.mode === "local") return r.primary.store.stateHashHex() === r.secondary.store.stateHashHex();
    return r.session.getSnapshot().status === "connected" && bridge.connection.pendingChanges() === 0;
  },
  findBlock: (text, replica = "A") => findBlockByText(buildTree(replicaOf(replica).inner), text),
  events,
  clearEvents() {
    for (const list of Object.values(events)) list.length = 0;
  },
  host: {
    lockSection(key, locked) {
      const id = sectionIdByKey(need().primary.inner, key);
      if (!id) throw new Error(`harness usage: unknown section key ${key}`);
      if (locked) lockedSectionIds.add(id);
      else lockedSectionIds.delete(id);
      notifyPolicy();
    },
    setReadOnly(blockId, readOnly) {
      if (!need().primary.inner.getBlock(blockId)) throw new Error(`harness usage: unknown block ${blockId}`);
      if (readOnly) readOnlyBlockIds.add(norm(blockId));
      else readOnlyBlockIds.delete(norm(blockId));
      notifyPolicy();
    },
    command: runCommand,
    async slashSelect(itemId) {
      const trigger = need().primary.controller.getSlashTrigger();
      if (!trigger) return { ok: false, code: "no_trigger" };
      const item = SLASH_ITEMS.find((i) => i.id === itemId);
      if (!item) throw new Error(`harness usage: unknown slash item ${itemId}`);
      return chooseItem("slash", item, trigger);
    },
    async slashCancel() {
      const trigger = need().primary.controller.getSlashTrigger();
      if (!trigger) return { ok: false, code: "no_trigger" };
      if (typeof trigger.cancel !== "function") return { ok: false, code: "not_implemented" }; // target API (G4); absent today
      try {
        trigger.cancel();
        events.slash.push({ phase: "cancel", query: trigger.query, blockId: trigger.blockId });
        return { ok: true };
      } catch (error) {
        return errorResult(error);
      }
    },
    async mentionSelect(ref, label) {
      const trigger = need().primary.controller.getMentionTrigger();
      if (!trigger) return { ok: false, code: "no_trigger" };
      return chooseItem("mention", { ref, label }, trigger);
    },
    async checkpoint() {
      const replica = need().primary;
      const source = typeof replica.ds.createUndoCheckpoint === "function" ? replica.ds : typeof replica.inner.createUndoCheckpoint === "function" ? replica.inner : null;
      if (!source) return { ok: false, code: "not_implemented" }; // target API (G6); absent today
      try {
        checkpointToken = source.createUndoCheckpoint();
        return { ok: true };
      } catch (error) {
        return errorResult(error);
      }
    },
    async discard() {
      const replica = need().primary;
      const source = typeof replica.ds.undoToCheckpoint === "function" ? replica.ds : typeof replica.inner.undoToCheckpoint === "function" ? replica.inner : null;
      if (!source) return { ok: false, code: "not_implemented" };
      if (checkpointToken === null) return { ok: false, code: "no_checkpoint" };
      try {
        const undone = await source.undoToCheckpoint(checkpointToken);
        checkpointToken = null;
        return { ok: true, undone };
      } catch (error) {
        return errorResult(error);
      }
    },
    startBlockDrag(blockId) {
      const controller = need().primary.controller;
      if (typeof controller.startBlockDrag !== "function") return { ok: false, code: "not_implemented" }; // target API (G5); absent today
      if (activeDrag !== null) return { ok: false, code: "drag_in_progress" };
      try {
        const result = controller.startBlockDrag(blockId);
        // G5 design: a session { blockId, updatePointer, drop, cancel }; the host forwards the pointer (section 6). The contract's {ok, code?} form is passed through.
        if (result && typeof result.updatePointer === "function" && typeof result.drop === "function") {
          beginDragForwarding(blockId, result);
          return { ok: true };
        }
        return result && typeof result === "object" && "ok" in result ? result : { ok: result !== false };
      } catch (error) {
        return errorResult(error);
      }
    },
  },
  remote: {
    async insertText(blockId, utf16Offset, text) {
      const replica = remoteReplica();
      await replica.inner.replaceTextUtf16Range(textIdOf(replica.inner, blockId), utf16Offset, 0, text);
    },
    async appendParagraph(sectionKey, text) {
      const replica = remoteReplica();
      const sectionId = sectionIdByKey(replica.inner, sectionKey);
      if (!sectionId) throw new Error(`harness usage: unknown section key ${sectionKey}`);
      const created = await replica.inner.createBlock({ kind: "paragraph", text }, { target: { kind: "slot", parentIdHex: sectionId, slot: "content" } });
      return created.blockId;
    },
    // Ruling 4: inserts a paragraph BEFORE an existing child of the section's content slot, on replica B's unguarded source (a remote peer is not subject to the local guard).
    // {beforeBlockId} placement: resolveArcaPlacement, editor_commands.ts:832-850.
    async insertParagraph(sectionKey, placement, text) {
      const replica = remoteReplica();
      const sectionId = sectionIdByKey(replica.inner, sectionKey);
      if (!sectionId) throw new Error(`harness usage: unknown section key ${sectionKey}`);
      if (!placement || typeof placement.beforeBlockId !== "string") throw new Error("harness usage: remote.insertParagraph needs a placement {beforeBlockId}");
      if (!replica.inner.getSlotChildren(sectionId, "content").includes(norm(placement.beforeBlockId))) {
        throw new Error(`harness usage: block ${placement.beforeBlockId} is not a child of the content slot of section ${sectionKey}`);
      }
      const created = await replica.inner.createBlock({ kind: "paragraph", text }, { beforeBlockId: placement.beforeBlockId });
      return created.blockId;
    },
  },
  connection: {
    status: () => (need().session ? need().session.getSnapshot().status : "local"),
    // Ruling 8: the snapshot field only (ArcaThinClient exposes it on its snapshot, thin_client.ts:515); 0 when absent (alpha.3: ArcaRelaySyncSession has no such field).
    reconnectCount() {
      const session = need().session;
      if (!session) return 0;
      const count = session.getSnapshot().reconnectCount;
      return typeof count === "number" ? count : 0;
    },
    pendingChanges() {
      const r = need();
      if (r.session) return r.primary.store.pendingOutboundChangeCount() + r.session.getSnapshot().inFlightRequestCount; // index.tsx:276, relay_sync.ts:155
      return r.primary.store.pendingOutboundChangeCount() + r.secondary.store.pendingOutboundChangeCount();
    },
    ticketFetches: () => ticketFetchCount, // extension (ruling 4): evidence for G3-03
  },
  // Extension (ruling 4, not in the contract): which target capabilities the page can detect. Flows must NEVER branch on this.
  get capabilities() {
    const r = rt;
    return {
      guard: hasGuard(),
      undoCheckpoint: !!r && typeof r.primary.inner.createUndoCheckpoint === "function",
      blockDrag: !!r && typeof r.primary.controller.startBlockDrag === "function",
      documentSelection: !!r && typeof r.primary.controller.getDocumentSelection === "function",
      relayReconnect: !!r && !!r.session && (typeof r.session.refreshAndReconnect === "function" || "reconnectCount" in r.session.getSnapshot()),
    };
  },
  get bootError() {
    return bootError ? String(bootError.stack ?? bootError.message ?? bootError) : null;
  },
};
let resolveReady;
let rejectReady;
bridge.ready = new Promise((resolve, reject) => {
  resolveReady = resolve;
  rejectReady = reject;
});
bridge.ready.catch(() => {}); // a handled branch: no 'unhandledrejection' noise; awaiting consumers still see the rejection
window.__SECTIONS__ = bridge;

// ===================================================================== 11. boot
async function waitForDom(runtime) {
  const rendered = SINGLE_PANE && runtime.mode === "local" ? runtime.replicas.filter((r) => r.label === "A") : runtime.replicas;
  const selectors = rendered.map((r) => `[data-harness-replica="${r.label}"] section[data-section-key]`);
  await waitUntil(() => selectors.every((selector) => document.querySelectorAll(selector).length === SEED.length), 15000, "the three sections to render");
  await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
}
async function boot() {
  const rootElement = document.getElementById("root");
  if (!rootElement) throw new Error("missing #root");
  await collab.initArcaBrowserBundle(); // loads /pkg/collab/collab_wasm_bg.wasm (demo app.mjs:1398)
  rt = MODE === "relay" ? await createRelayRuntime() : await createLocalRuntime();
  performance.mark("harness:render-start");
  createRoot(rootElement).render(createElement(HarnessApp, { rt }));
  await waitForDom(rt);
  performance.mark("harness:mounted");
}
boot().then(
  () => resolveReady(),
  (error) => {
    bootError = error;
    const rootElement = document.getElementById("root");
    if (rootElement) rootElement.textContent = `Arca-9 Section Harness failed to boot: ${error?.stack ?? error?.message ?? error}`;
    console.error("harness boot failed", error);
    rejectReady(error);
  },
);
