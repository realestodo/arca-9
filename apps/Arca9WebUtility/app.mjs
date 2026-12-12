import React, {
  createElement,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { createRoot } from "react-dom/client";
import * as collab from "@arca9/collab/browser";
import { ArcaReactStore } from "@arca9/react";
import {
  ArcaBlockLocalState,
  ArcaBlockRendererRegistry,
  ArcaDocumentView,
  ArcaEditorController,
  ArcaParticipantList,
  OFFICIAL_BLOCK_TYPE_IDS,
  createArcaEmbeddedBlockDataSource,
  readBlockPrimaryOwnedTextId,
} from "@arca9/react/blocks";

import {
  createIrrumpeCustomRegistry,
  seedBlockLibraryStudio,
} from "./seed_document.mjs";

const DOCUMENT_ID_HEX = "51".repeat(16);
const SCOPE_ID_HEX = "52".repeat(16);
const ACTOR_A_HEX = "11".repeat(16);
const ACTOR_B_HEX = "22".repeat(16);

const LIGHT_THEME = Object.freeze({
  surface: "rgba(15, 23, 42, 0.03)",
  surfaceSubtle: "rgba(15, 23, 42, 0.05)",
  codeBackground: "rgba(15, 23, 42, 0.045)",
  codeHeaderBackground: "rgba(15, 23, 42, 0.08)",
  equationBackground: "rgba(79, 70, 229, 0.06)",
  blockquoteBackground: "rgba(15, 23, 42, 0.03)",
  blockquoteAccent: "#2563eb",
  tableHeaderBackground: "rgba(15, 23, 42, 0.06)",
  border: "rgba(15, 23, 42, 0.14)",
  tableBorder: "rgba(15, 23, 42, 0.18)",
  accent: "#2563eb",
  text: "#0f172a",
  textMuted: "#475569",
});

const DARK_THEME = Object.freeze({
  surface: "rgba(148, 163, 184, 0.08)",
  surfaceSubtle: "rgba(148, 163, 184, 0.11)",
  codeBackground: "rgba(15, 23, 42, 0.65)",
  codeHeaderBackground: "rgba(30, 41, 59, 0.9)",
  equationBackground: "rgba(129, 140, 248, 0.12)",
  blockquoteBackground: "rgba(148, 163, 184, 0.08)",
  blockquoteAccent: "#60a5fa",
  tableHeaderBackground: "rgba(148, 163, 184, 0.14)",
  border: "rgba(148, 163, 184, 0.24)",
  tableBorder: "rgba(148, 163, 184, 0.28)",
  accent: "#60a5fa",
  text: "#e2e8f0",
  textMuted: "#94a3b8",
});

const SLASH_ITEMS = Object.freeze([
  { id: "paragraph", label: "Paragraph", keywords: "text p", spec: { kind: "paragraph" } },
  { id: "heading-1", label: "Heading 1", keywords: "h1 title", spec: { kind: "heading", level: 1 } },
  { id: "heading-2", label: "Heading 2", keywords: "h2 subtitle", spec: { kind: "heading", level: 2 } },
  { id: "heading-3", label: "Heading 3", keywords: "h3", spec: { kind: "heading", level: 3 } },
  { id: "bulleted-list", label: "Bulleted List", keywords: "ul bullet", spec: { kind: "bulleted-list" } },
  { id: "numbered-list", label: "Numbered List", keywords: "ol ordered", spec: { kind: "numbered-list" } },
  { id: "task-list", label: "Task List", keywords: "todo checkbox", spec: { kind: "task-list", checked: false } },
  { id: "blockquote", label: "Blockquote", keywords: "quote", spec: { kind: "blockquote" } },
  { id: "callout", label: "Callout", keywords: "note info alert", spec: { kind: "callout", icon: "💡", variant: "info" } },
  { id: "details", label: "Toggle Details", keywords: "toggle collapse accordion", spec: { kind: "details" } },
  { id: "code-block", label: "Code Block", keywords: "code pre snippet", spec: { kind: "code-block", language: "typescript" } },
  { id: "column-group", label: "2 Columns", keywords: "columns layout grid", spec: { kind: "column-group", columnCount: 2 } },
  { id: "table", label: "Table (2×2)", keywords: "table grid rows", spec: { kind: "table", rows: 2, columns: 2, headerRow: true } },
  { id: "horizontal-rule", label: "Divider", keywords: "hr rule line", spec: { kind: "horizontal-rule" } },
  { id: "equation", label: "Equation", keywords: "math tex latex", spec: { kind: "equation" } },
  { id: "toc", label: "Table of Contents", keywords: "toc outline", spec: { kind: "toc" } },
]);

const MENTION_PEOPLE = Object.freeze([
  { ref: "user:ada", label: "Ada Lovelace", role: "Protocol Architect" },
  { ref: "user:grace", label: "Grace Hopper", role: "Runtime Systems" },
  { ref: "user:alan", label: "Alan Turing", role: "Formal Verification" },
]);

const TOOLBAR_MARKS = Object.freeze([
  { key: "core.bold", field: "bold", label: "B", title: "Bold (Mod+B)", className: "toolbar-btn--bold" },
  { key: "core.italic", field: "italic", label: "I", title: "Italic (Mod+I)", className: "toolbar-btn--italic" },
  { key: "core.underline", field: "underline", label: "U", title: "Underline (Mod+U)", className: "toolbar-btn--underline" },
  { key: "core.strikethrough", field: "strikethrough", label: "S", title: "Strikethrough (Mod+Shift+S)", className: "toolbar-btn--strike" },
  { key: "core.code", field: "code", label: "</>", title: "Inline Code (Mod+E)", className: "toolbar-btn--mono" },
  { key: "core.highlight", field: "highlight", label: "Hi", title: "Highlight", className: "" },
]);

function parseOptionalRelayUrl() {
  try {
    const params = new URLSearchParams(window.location.search);
    const raw = params.get("relay");
    if (!raw) {
      return null;
    }
    const parsed = new URL(raw);
    if (parsed.protocol === "ws:" || parsed.protocol === "wss:") {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

function collectComponents(store) {
  const visited = new Map();
  const queue = [...store.rootChildren()];
  while (queue.length > 0) {
    const id = queue.shift();
    if (!id || visited.has(id)) {
      continue;
    }
    const comp = store.readComponent(id);
    visited.set(id, comp);
    for (const slotView of comp.slots) {
      for (const childId of slotView.childrenIdHex) {
        if (!visited.has(childId)) {
          queue.push(childId);
        }
      }
    }
  }
  return visited;
}

function findFirstTextInSubtree(dataSource, blockId) {
  const visited = new Set();
  const queue = [blockId];
  while (queue.length > 0) {
    const cid = queue.shift();
    if (!cid || visited.has(cid)) {
      continue;
    }
    visited.add(cid);
    const block = dataSource.getBlock(cid);
    if (!block) {
      continue;
    }
    const tid = readBlockPrimaryOwnedTextId(block);
    if (tid) {
      return { blockId: cid, textId: tid };
    }
    for (const children of block.slots.values()) {
      for (const childId of children) {
        if (!visited.has(childId)) {
          queue.push(childId);
        }
      }
    }
  }
  return null;
}

function resolveContainerContext(dataSource, startBlockId) {
  let table = null;
  let columnGroup = null;
  let curId = startBlockId;
  const seen = new Set();
  while (curId && !seen.has(curId)) {
    seen.add(curId);
    const block = dataSource.getBlock(curId);
    if (!block || block.lifecycle.state !== "attached") {
      break;
    }
    const target = block.lifecycle.target;
    if (target.kind !== "slot") {
      break;
    }
    const parent = dataSource.getBlock(target.parentIdHex);
    if (!parent) {
      break;
    }
    if (
      !table &&
      parent.typeId === "core.table-row" &&
      target.slot.startsWith("cell:")
    ) {
      const colId = target.slot.slice("cell:".length);
      if (
        parent.lifecycle.state === "attached" &&
        parent.lifecycle.target.kind === "slot"
      ) {
        const tableBlock = dataSource.getBlock(parent.lifecycle.target.parentIdHex);
        if (tableBlock?.typeId === "core.table") {
          table = {
            tableId: tableBlock.id,
            rowId: parent.id,
            colId,
          };
        }
      }
    }
    if (
      !columnGroup &&
      parent.typeId === "core.column" &&
      parent.lifecycle.state === "attached" &&
      parent.lifecycle.target.kind === "slot"
    ) {
      const groupBlock = dataSource.getBlock(parent.lifecycle.target.parentIdHex);
      if (groupBlock?.typeId === "core.column-group") {
        columnGroup = {
          groupId: groupBlock.id,
          columnId: parent.id,
        };
      }
    }
    curId = parent.id;
  }
  return { table, columnGroup };
}

// The in-process document link carries Changes. Keep presence on a separate,
// ephemeral channel with the same opaque payloads as a connected relay.
function localPresenceLink(store, sessionIdHex) {
  const listeners = new Set();
  let peerPresence = {};
  return {
    sessionIdHex,
    document: store.session,
    getSnapshot: () => ({ status: "connected", peerPresence }),
    subscribe(listener) {
      const unsubscribe = store.subscribe(listener);
      listeners.add(listener);
      return () => {
        unsubscribe();
        listeners.delete(listener);
      };
    },
    receive(peerId, body) {
      peerPresence = { [peerId]: body.slice() };
      for (const listener of listeners) listener();
    },
  };
}

function createStudioRuntime(relayUrl, onStatusMessage) {
  const storeA = ArcaReactStore.create({
    documentIdHex: DOCUMENT_ID_HEX,
    scopeIdHex: SCOPE_ID_HEX,
    actorIdHex: ACTOR_A_HEX,
  });
  const storeB = ArcaReactStore.create({
    documentIdHex: DOCUMENT_ID_HEX,
    scopeIdHex: SCOPE_ID_HEX,
    actorIdHex: ACTOR_B_HEX,
  });

  let disposed = false;
  let syncing = false;
  const syncFrom = (source, target) => {
    if (syncing || disposed) {
      return;
    }
    syncing = true;
    try {
      const changes = source.drainOutboundChanges();
      for (const change of changes) {
        target.applyChange(change);
      }
    } finally {
      syncing = false;
    }
  };

  let unsubA = () => {};
  let unsubB = () => {};
  let relaySessionA = null;
  let relaySessionB = null;
  let presenceA;
  let presenceB;
  const connectPresence = () => {
    presenceA?.dispose();
    presenceB?.dispose();
    const a = relaySessionA ?? localPresenceLink(storeA, ACTOR_A_HEX);
    const b = relaySessionB ?? localPresenceLink(storeB, ACTOR_B_HEX);
    if (!relaySessionA) {
      a.sendPresence = body => b.receive(ACTOR_A_HEX, body);
      b.sendPresence = body => a.receive(ACTOR_B_HEX, body);
    }
    presenceA = new collab.ArcaPresenceController(a, {
      kind: "human", name: "Replica A", color: "#6941C6",
    });
    presenceB = new collab.ArcaPresenceController(b, {
      kind: "human", name: "Replica B", color: "#047857",
    });
  };

  const wireInProcessFallback = () => {
    if (disposed) {
      return;
    }
    unsubA();
    unsubB();
    unsubA = storeA.subscribeOutboundChanges(() => syncFrom(storeA, storeB));
    unsubB = storeB.subscribeOutboundChanges(() => syncFrom(storeB, storeA));
    syncFrom(storeA, storeB);
    syncFrom(storeB, storeA);
  };

  if (relayUrl) {
    relaySessionA = new collab.ArcaRelaySyncSession({
      sessionIdHex: ACTOR_A_HEX,
      document: storeA.session,
    });
    relaySessionB = new collab.ArcaRelaySyncSession({
      sessionIdHex: ACTOR_B_HEX,
      document: storeB.session,
    });
  } else {
    unsubA = storeA.subscribeOutboundChanges(() => syncFrom(storeA, storeB));
    unsubB = storeB.subscribeOutboundChanges(() => syncFrom(storeB, storeA));
  }

  const seeded = seedBlockLibraryStudio(storeA, collab);
  connectPresence();

  if (relayUrl && relaySessionA && relaySessionB) {
    void Promise.all([
      relaySessionB.connect(relayUrl),
      relaySessionA.connect(relayUrl),
    ]).catch(() => {
      if (disposed) {
        return;
      }
      relaySessionA?.disconnect();
      relaySessionB?.disconnect();
      relaySessionA = relaySessionB = null;
      wireInProcessFallback();
      connectPresence();
      onStatusMessage?.(
        `Relay ${relayUrl} unreachable — fell back to in-process two-replica convergence.`,
      );
    });
  } else {
    syncFrom(storeA, storeB);
    syncFrom(storeB, storeA);
  }

  const dataSourceA = createArcaEmbeddedBlockDataSource(storeA);
  const dataSourceB = createArcaEmbeddedBlockDataSource(storeB);
  const controllerA = new ArcaEditorController();
  const localStateA = new ArcaBlockLocalState();
  const localStateB = new ArcaBlockLocalState();
  // Open core.details@1 ONLY in Replica A to showcase local-only UI state (0 CRDT mutations)
  localStateA.setDetailsOpen(seeded.ids.detailsId, true);

  // Per-block lock registry demonstrating headless `onBeforeBlockDelete`
  let lockedIdsSnapshot = Object.freeze([]);
  const lockedBlockIds = new Set();
  const lockListeners = new Set();
  const notifyLocks = () => {
    lockedIdsSnapshot = Object.freeze([...lockedBlockIds]);
    for (const listener of lockListeners) {
      listener();
    }
  };
  const subscribeLocks = (listener) => {
    lockListeners.add(listener);
    return () => lockListeners.delete(listener);
  };
  const getLockedBlockIds = () => lockedIdsSnapshot;
  const isBlockLocked = (blockId) =>
    typeof blockId === "string" && lockedBlockIds.has(blockId.toLowerCase());
  const toggleLockBlock = (blockId) => {
    if (!blockId) {
      return false;
    }
    const norm = blockId.toLowerCase();
    if (lockedBlockIds.has(norm)) {
      lockedBlockIds.delete(norm);
      notifyLocks();
      return false;
    }
    lockedBlockIds.add(norm);
    notifyLocks();
    return true;
  };

  return {
    storeA,
    storeB,
    dataSourceA,
    dataSourceB,
    controllerA,
    get presenceA() { return presenceA; },
    get presenceB() { return presenceB; },
    localStateA,
    localStateB,
    seeded,
    relayUrl,
    subscribeLocks,
    getLockedBlockIds,
    isBlockLocked,
    toggleLockBlock,
    dispose() {
      if (disposed) {
        return;
      }
      disposed = true;
      presenceA.dispose();
      presenceB.dispose();
      unsubA();
      unsubB();
      relaySessionA?.disconnect();
      relaySessionB?.disconnect();
      dataSourceA.dispose();
      dataSourceB.dispose();
      storeA.free();
      storeB.free();
    },
  };
}

const CONVERGENCE_DEBOUNCE_MS = 120;

/**
 * Isolated convergence pill subscribing directly to `storeA` and `storeB`
 * so the studio shell does not re-render on individual document mutations.
 *
 * Computes canonical `KernelStateHash` digests inside a debounced `useEffect`
 * (immediate on initial mount/reset, 120ms debounce on subsequent edits) so
 * active keystrokes trigger zero synchronous hashing during render.
 */
function ConvergencePill({ storeA, storeB }) {
  const revA = useSyncExternalStore(
    storeA.subscribe,
    () => storeA.getSnapshot().revision,
    () => storeA.getSnapshot().revision,
  );
  const revB = useSyncExternalStore(
    storeB.subscribe,
    () => storeB.getSnapshot().revision,
    () => storeB.getSnapshot().revision,
  );

  const [digest, setDigest] = useState(null);
  const initializedPairRef = useRef({ storeA: null, storeB: null });

  useEffect(() => {
    let cancelled = false;
    const computeDigest = () => {
      if (cancelled || storeA.isDisposed() || storeB.isDisposed()) {
        return;
      }
      const hashA = storeA.stateHashHex();
      const hashB = storeB.stateHashHex();
      const blockCount = collectComponents(storeA).size;
      setDigest({
        storeA,
        storeB,
        revA,
        revB,
        hashA,
        hashB,
        blockCount,
      });
    };

    const isInitialForStores =
      initializedPairRef.current.storeA !== storeA ||
      initializedPairRef.current.storeB !== storeB;
    if (isInitialForStores) {
      initializedPairRef.current = { storeA, storeB };
      computeDigest();
      return () => {
        cancelled = true;
      };
    }

    const timer = setTimeout(computeDigest, CONVERGENCE_DEBOUNCE_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [storeA, storeB, revA, revB]);

  const isCurrent =
    digest !== null &&
    digest.storeA === storeA &&
    digest.storeB === storeB &&
    digest.revA === revA &&
    digest.revB === revB;
  const hashA = digest !== null && digest.storeA === storeA ? digest.hashA : "";
  const hashB = digest !== null && digest.storeB === storeB ? digest.hashB : "";
  const blockCount =
    digest !== null && digest.storeA === storeA ? digest.blockCount : 0;
  const converged = isCurrent && hashA.length > 0 && hashA === hashB;
  const shortHash = hashA.length > 0 ? hashA.slice(0, 12) : "pending…";

  return createElement(
    "div",
    {
      className: `studio-pill ${converged ? "studio-pill--converged" : "studio-pill--syncing"}`,
      "data-studio-converged": converged ? "true" : "false",
      "data-studio-hash": hashA,
      "data-studio-block-count": String(blockCount),
      title:
        hashA.length > 0
          ? `Replica A: ${hashA}\nReplica B: ${hashB}`
          : "Computing canonical convergence digest…",
    },
    createElement("span", { className: "studio-pill__dot" }),
    createElement(
      "span",
      { className: "studio-pill__status" },
      converged ? "Converged" : "Syncing",
    ),
    createElement("code", { className: "studio-pill__hash" }, shortHash),
    createElement(
      "span",
      { className: "studio-pill__count" },
      `${blockCount} blocks`,
    ),
  );
}

/**
 * Isolated Undo/Redo toolbar controls so undo availability updates cleanly
 * without re-rendering either `<ArcaDocumentView />`.
 */
function HistoryControls({ storeA, onAction }) {
  useSyncExternalStore(
    storeA.subscribe,
    storeA.getSnapshot,
    storeA.getSnapshot,
  );
  const canUndo = storeA.canUndo();
  const canRedo = storeA.canRedo();

  return createElement(
    React.Fragment,
    null,
    createElement(
      "button",
      {
        type: "button",
        className: "studio-btn",
        disabled: !canUndo,
        "data-studio-action": "undo",
        onClick: () => {
          const outcome = storeA.undoSession();
          onAction(
            outcome
              ? "Undid latest change on Replica A (synced to Replica B)."
              : "Nothing to undo.",
          );
        },
      },
      "Undo",
    ),
    createElement(
      "button",
      {
        type: "button",
        className: "studio-btn",
        disabled: !canRedo,
        "data-studio-action": "redo",
        onClick: () => {
          const outcome = storeA.redoSession();
          onAction(
            outcome
              ? "Redid change on Replica A (synced to Replica B)."
              : "Nothing to redo.",
          );
        },
      },
      "Redo",
    ),
  );
}

/**
 * Reference Floating Mark Toolbar driven solely by headless `ArcaEditorController`
 * selection snapshots (0 re-renders on `<ArcaDocumentView />`).
 */
function FloatingMarkToolbar({ controller, isEditable, onAction }) {
  const selection = useSyncExternalStore(
    controller.subscribeSelection,
    controller.getSelection,
    controller.getSelection,
  );
  const [linkDraftOpen, setLinkDraftOpen] = useState(false);
  const [linkDraftUrl, setLinkDraftUrl] = useState("https://");

  useEffect(() => {
    if (!selection || selection.isCollapsed) {
      setLinkDraftOpen(false);
    }
  }, [selection]);

  if (!isEditable || !selection || selection.isCollapsed) {
    return null;
  }

  const rect = selection.boundingRect;
  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const top = rect ? Math.max(8, rect.top - 46) : 72;
  const left = rect ? Math.max(12, Math.min(vw - 380, rect.left)) : 24;

  return createElement(
    "div",
    {
      className: "arca-floating-toolbar",
      role: "toolbar",
      "aria-label": "Text formatting",
      "data-arca-floating-toolbar": "true",
      style: { top: `${top}px`, left: `${left}px` },
    },
    ...TOOLBAR_MARKS.map((item) => {
      const pressed = Boolean(selection.activeMarks[item.field]);
      return createElement(
        "button",
        {
          key: item.key,
          type: "button",
          className: `arca-floating-toolbar__btn ${item.className} ${
            pressed ? "arca-floating-toolbar__btn--active" : ""
          }`,
          title: item.title,
          "data-arca-toolbar-mark": item.key,
          "aria-pressed": pressed ? "true" : "false",
          onMouseDown: (e) => e.preventDefault(),
          onClick: () => {
            void controller.toggleMarkOnActiveSelection(item.key);
          },
        },
        item.label,
      );
    }),
    createElement(
      "button",
      {
        type: "button",
        className: `arca-floating-toolbar__btn ${
          selection.activeLinkHref ? "arca-floating-toolbar__btn--active" : ""
        }`,
        title: selection.activeLinkHref
          ? `Remove link (${selection.activeLinkHref})`
          : "Add link",
        "data-arca-toolbar-mark": "core.link",
        "aria-pressed": selection.activeLinkHref ? "true" : "false",
        onMouseDown: (e) => e.preventDefault(),
        onClick: () => {
          if (selection.activeLinkHref) {
            void controller.clearMarkOnActiveSelection("core.link");
            setLinkDraftOpen(false);
            onAction("Removed link mark.");
          } else {
            setLinkDraftUrl("https://");
            setLinkDraftOpen((v) => !v);
          }
        },
      },
      "Link",
    ),
    linkDraftOpen
      ? createElement(
          "form",
          {
            className: "arca-floating-toolbar__link-form",
            onSubmit: (e) => {
              e.preventDefault();
              const trimmed = linkDraftUrl.trim();
              if (/^https?:\/\//i.test(trimmed)) {
                void controller.setMarkOnActiveSelection("core.link", trimmed);
                setLinkDraftOpen(false);
                onAction(`Applied link ${trimmed}`);
              }
            },
          },
          createElement("input", {
            type: "url",
            className: "arca-floating-toolbar__link-input",
            value: linkDraftUrl,
            placeholder: "https://arca9.dev",
            "aria-label": "Link URL",
            onChange: (e) => setLinkDraftUrl(e.target.value),
          }),
          createElement(
            "button",
            {
              type: "submit",
              className: "arca-floating-toolbar__btn arca-floating-toolbar__btn--active",
            },
            "Apply",
          ),
        )
      : null,
  );
}

/**
 * Reference `/` Slash Command Menu wired to `ArcaEditorController.subscribeSlashTrigger`.
 */
function SlashCommandMenu({ controller, isEditable, onAction }) {
  const trigger = useSyncExternalStore(
    controller.subscribeSlashTrigger,
    controller.getSlashTrigger,
    controller.getSlashTrigger,
  );

  if (!isEditable || !trigger) {
    return null;
  }

  const q = trigger.query.trim().toLowerCase();
  const filtered = q
    ? SLASH_ITEMS.filter(
        (item) =>
          item.id.includes(q) ||
          item.label.toLowerCase().includes(q) ||
          item.keywords.includes(q),
      )
    : SLASH_ITEMS;

  const rect = trigger.boundingRect;
  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const vh = typeof window !== "undefined" ? window.innerHeight : 900;
  const top = rect ? Math.min(vh - 280, Math.max(12, rect.bottom + 6)) : 120;
  const left = rect ? Math.max(12, Math.min(vw - 260, rect.left)) : 28;

  return createElement(
    "div",
    {
      className: "arca-popover-menu",
      role: "listbox",
      "aria-label": "Insert block",
      "data-arca-slash-menu": "true",
      style: { top: `${top}px`, left: `${left}px` },
    },
    createElement(
      "div",
      { className: "arca-popover-menu__header" },
      q ? `Blocks matching "/${q}"` : "Insert block",
    ),
    filtered.length === 0
      ? createElement(
          "div",
          { className: "arca-popover-menu__empty" },
          "No matching blocks",
        )
      : filtered.map((item) =>
          createElement(
            "button",
            {
              key: item.id,
              type: "button",
              role: "option",
              className: "arca-popover-menu__item",
              "data-arca-slash-item": item.id,
              onMouseDown: (e) => e.preventDefault(),
              onClick: () => {
                void trigger.replaceTriggerWithBlock(item.spec).then(() => {
                  onAction(`Inserted ${item.label} via / command.`);
                });
              },
            },
            createElement("span", { className: "arca-popover-menu__label" }, item.label),
            createElement("span", { className: "arca-popover-menu__hint" }, `/${item.id}`),
          ),
        ),
  );
}

/**
 * Reference `@` Mention Picker wired to `ArcaEditorController.subscribeMentionTrigger`.
 */
function MentionMenu({ controller, isEditable, onAction }) {
  const trigger = useSyncExternalStore(
    controller.subscribeMentionTrigger,
    controller.getMentionTrigger,
    controller.getMentionTrigger,
  );

  if (!isEditable || !trigger) {
    return null;
  }

  const q = trigger.query.trim().toLowerCase();
  const filtered = q
    ? MENTION_PEOPLE.filter(
        (person) =>
          person.label.toLowerCase().includes(q) ||
          person.ref.toLowerCase().includes(q),
      )
    : MENTION_PEOPLE;

  const rect = trigger.boundingRect;
  const vw = typeof window !== "undefined" ? window.innerWidth : 1280;
  const vh = typeof window !== "undefined" ? window.innerHeight : 900;
  const top = rect ? Math.min(vh - 200, Math.max(12, rect.bottom + 6)) : 120;
  const left = rect ? Math.max(12, Math.min(vw - 260, rect.left)) : 28;

  return createElement(
    "div",
    {
      className: "arca-popover-menu",
      role: "listbox",
      "aria-label": "Mention person",
      "data-arca-mention-menu": "true",
      style: { top: `${top}px`, left: `${left}px` },
    },
    createElement(
      "div",
      { className: "arca-popover-menu__header" },
      q ? `People matching "@${q}"` : "Mention someone",
    ),
    filtered.length === 0
      ? createElement(
          "div",
          { className: "arca-popover-menu__empty" },
          "No matching people",
        )
      : filtered.map((person) =>
          createElement(
            "button",
            {
              key: person.ref,
              type: "button",
              role: "option",
              className: "arca-popover-menu__item",
              "data-arca-mention-item": person.ref,
              onMouseDown: (e) => e.preventDefault(),
              onClick: () => {
                void trigger.insertMention(person.ref, person.label).then(() => {
                  onAction(`Inserted mention @${person.label}.`);
                });
              },
            },
            createElement("span", { className: "arca-popover-menu__label" }, person.label),
            createElement("span", { className: "arca-popover-menu__hint" }, person.role),
          ),
        ),
  );
}

/**
 * Compact block, table, and column action bar isolated from `<ArcaDocumentView />`.
 */
function BlockActionBar({ runtime, isEditable, onAction }) {
  const { dataSourceA, controllerA, storeA } = runtime;
  const selection = useSyncExternalStore(
    controllerA.subscribeSelection,
    controllerA.getSelection,
    controllerA.getSelection,
  );
  useSyncExternalStore(
    runtime.subscribeLocks,
    runtime.getLockedBlockIds,
    runtime.getLockedBlockIds,
  );
  useSyncExternalStore(storeA.subscribe, storeA.getSnapshot, storeA.getSnapshot);

  const lastBlockIdRef = useRef(null);
  if (selection?.blockId) {
    lastBlockIdRef.current = selection.blockId;
  }

  let activeBlockId = selection?.blockId ?? lastBlockIdRef.current;
  if (activeBlockId && !dataSourceA.getBlock(activeBlockId)) {
    activeBlockId = null;
    lastBlockIdRef.current = null;
  }

  const activeBlock = activeBlockId ? dataSourceA.getBlock(activeBlockId) : null;
  const locked = activeBlockId ? runtime.isBlockLocked(activeBlockId) : false;
  const containerCtx = activeBlockId
    ? resolveContainerContext(dataSourceA, activeBlockId)
    : { table: null, columnGroup: null };

  const preventBlur = (e) => e.preventDefault();

  const handleMove = (delta) => {
    if (!activeBlockId) return;
    void dataSourceA.moveBlockByDelta(activeBlockId, delta).then((moved) => {
      if (moved) {
        onAction(`Moved block ${delta < 0 ? "up" : "down"}.`);
      }
    });
  };

  const handleDelete = () => {
    if (!activeBlockId) return;
    if (runtime.isBlockLocked(activeBlockId)) {
      onAction("Delete prevented: block is locked via onBeforeBlockDelete.");
      return;
    }
    void dataSourceA.deleteBlock(activeBlockId).then((res) => {
      if (res.deleted) {
        lastBlockIdRef.current = res.focusBlockId;
        if (res.focusTextId) {
          controllerA.requestFocus(res.focusTextId, "end");
        }
        onAction("Deleted active block.");
      }
    });
  };

  const handleToggleLock = () => {
    if (!activeBlockId) return;
    const nowLocked = runtime.toggleLockBlock(activeBlockId);
    onAction(nowLocked ? "Locked active block against deletion." : "Unlocked active block.");
  };

  const focusSurvivingTableCell = (tableId, preferRowId, preferColId) => {
    const rows = dataSourceA.getSlotChildren(tableId, "rows");
    const cols = dataSourceA.getSlotChildren(tableId, "columns");
    const targetRowId = rows.includes(preferRowId) ? preferRowId : rows[0];
    const targetColId = cols.includes(preferColId) ? preferColId : cols[0];
    if (!targetRowId || !targetColId) {
      return;
    }
    const cellBlocks = dataSourceA.getSlotChildren(targetRowId, `cell:${targetColId}`);
    for (const cid of cellBlocks) {
      const found = findFirstTextInSubtree(dataSourceA, cid);
      if (found) {
        lastBlockIdRef.current = found.blockId;
        controllerA.requestFocus(found.textId, 0);
        return;
      }
    }
  };

  const tableCtx = containerCtx.table;
  const colGroupCtx = containerCtx.columnGroup;
  const tableRows = tableCtx ? dataSourceA.getSlotChildren(tableCtx.tableId, "rows") : [];
  const tableCols = tableCtx ? dataSourceA.getSlotChildren(tableCtx.tableId, "columns") : [];
  const groupCols = colGroupCtx ? dataSourceA.getSlotChildren(colGroupCtx.groupId, "columns") : [];

  return createElement(
    "div",
    {
      className: "arca-block-actions",
      role: "toolbar",
      "aria-label": "Active block actions",
      "data-arca-block-actions": "true",
    },
    createElement(
      "span",
      { className: "arca-block-actions__badge" },
      activeBlock ? activeBlock.typeId : "Click any block to edit",
    ),
    createElement(
      "button",
      {
        type: "button",
        className: "arca-action-btn",
        disabled: !isEditable || !activeBlockId,
        "data-arca-action": "move-up",
        onMouseDown: preventBlur,
        onClick: () => handleMove(-1),
      },
      "↑ Up",
    ),
    createElement(
      "button",
      {
        type: "button",
        className: "arca-action-btn",
        disabled: !isEditable || !activeBlockId,
        "data-arca-action": "move-down",
        onMouseDown: preventBlur,
        onClick: () => handleMove(1),
      },
      "↓ Down",
    ),
    createElement(
      "button",
      {
        type: "button",
        className: `arca-action-btn ${locked ? "arca-action-btn--active" : ""}`,
        disabled: !isEditable || !activeBlockId,
        "data-arca-action": "toggle-lock",
        "aria-pressed": locked ? "true" : "false",
        onMouseDown: preventBlur,
        onClick: handleToggleLock,
      },
      locked ? "Locked" : "Lock",
    ),
    createElement(
      "button",
      {
        type: "button",
        className: "arca-action-btn arca-action-btn--danger",
        disabled: !isEditable || !activeBlockId,
        "data-arca-action": "delete-block",
        onMouseDown: preventBlur,
        onClick: handleDelete,
      },
      "Delete",
    ),
    tableCtx
      ? createElement(
          React.Fragment,
          null,
          createElement("span", { className: "studio-divider", "aria-hidden": "true" }),
          createElement(
            "button",
            {
              type: "button",
              className: "arca-action-btn",
              disabled: !isEditable,
              "data-arca-action": "table-add-row",
              onMouseDown: preventBlur,
              onClick: () => {
                void dataSourceA.addTableRow(tableCtx.tableId, tableCtx.rowId).then(() => {
                  onAction("Added table row.");
                });
              },
            },
            "+ Row",
          ),
          createElement(
            "button",
            {
              type: "button",
              className: "arca-action-btn",
              disabled: !isEditable || tableRows.length <= 1,
              "data-arca-action": "table-delete-row",
              onMouseDown: preventBlur,
              onClick: () => {
                const rowIdx = tableRows.indexOf(tableCtx.rowId);
                const nextRowId =
                  tableRows[rowIdx > 0 ? rowIdx - 1 : rowIdx + 1] ?? null;
                void dataSourceA.deleteTableRow(tableCtx.tableId, tableCtx.rowId).then(() => {
                  if (nextRowId) {
                    focusSurvivingTableCell(tableCtx.tableId, nextRowId, tableCtx.colId);
                  }
                  onAction("Deleted table row.");
                });
              },
            },
            "− Row",
          ),
          createElement(
            "button",
            {
              type: "button",
              className: "arca-action-btn",
              disabled: !isEditable,
              "data-arca-action": "table-add-col",
              onMouseDown: preventBlur,
              onClick: () => {
                void dataSourceA.addTableColumn(tableCtx.tableId, tableCtx.colId).then(() => {
                  onAction("Added table column.");
                });
              },
            },
            "+ Col",
          ),
          createElement(
            "button",
            {
              type: "button",
              className: "arca-action-btn",
              disabled: !isEditable || tableCols.length <= 1,
              "data-arca-action": "table-delete-col",
              onMouseDown: preventBlur,
              onClick: () => {
                const colIdx = tableCols.indexOf(tableCtx.colId);
                const nextColId =
                  tableCols[colIdx > 0 ? colIdx - 1 : colIdx + 1] ?? null;
                void dataSourceA.deleteTableColumn(tableCtx.tableId, tableCtx.colId).then(() => {
                  if (nextColId) {
                    focusSurvivingTableCell(tableCtx.tableId, tableCtx.rowId, nextColId);
                  }
                  onAction("Deleted table column.");
                });
              },
            },
            "− Col",
          ),
          createElement(
            "button",
            {
              type: "button",
              className: "arca-action-btn",
              disabled: !isEditable,
              "data-arca-action": "table-toggle-header",
              onMouseDown: preventBlur,
              onClick: () => {
                void dataSourceA
                  .toggleTableHeaderRow(tableCtx.tableId, tableCtx.rowId)
                  .then((isHeader) => {
                    onAction(isHeader ? "Marked row as header." : "Cleared header row style.");
                  });
              },
            },
            "Header",
          ),
        )
      : null,
    colGroupCtx
      ? createElement(
          React.Fragment,
          null,
          createElement("span", { className: "studio-divider", "aria-hidden": "true" }),
          createElement(
            "button",
            {
              type: "button",
              className: "arca-action-btn",
              disabled: !isEditable,
              "data-arca-action": "column-add",
              onMouseDown: preventBlur,
              onClick: () => {
                void dataSourceA.addColumn(colGroupCtx.groupId, colGroupCtx.columnId).then((res) => {
                  if (res.textId) {
                    controllerA.requestFocus(res.textId, 0);
                  }
                  onAction("Added column.");
                });
              },
            },
            "+ Column",
          ),
          createElement(
            "button",
            {
              type: "button",
              className: "arca-action-btn",
              disabled: !isEditable || groupCols.length <= 1,
              "data-arca-action": "column-delete",
              onMouseDown: preventBlur,
              onClick: () => {
                const idx = groupCols.indexOf(colGroupCtx.columnId);
                const nextColId = groupCols[idx > 0 ? idx - 1 : idx + 1] ?? null;
                void dataSourceA.deleteColumn(colGroupCtx.groupId, colGroupCtx.columnId).then(() => {
                  if (nextColId) {
                    const found = findFirstTextInSubtree(dataSourceA, nextColId);
                    if (found) {
                      lastBlockIdRef.current = found.blockId;
                      controllerA.requestFocus(found.textId, 0);
                    }
                  }
                  onAction("Deleted column.");
                });
              },
            },
            "− Column",
          ),
        )
      : null,
  );
}

function StudioApp({ initialRelayUrl }) {
  const [toastMessage, setToastMessage] = useState(
    "Ready — 24 official catalog blocks + 2 custom 131 Irrumpe extensions live across two WASM replicas.",
  );
  const [runtime, setRuntime] = useState(() =>
    createStudioRuntime(initialRelayUrl, setToastMessage),
  );
  const [isEditable, setIsEditable] = useState(true);
  const [unstyled, setUnstyled] = useState(false);
  const [darkMode, setDarkMode] = useState(false);
  const [followingA, setFollowingA] = useState(null);
  const [followingB, setFollowingB] = useState(null);

  const registry = useMemo(
    () => createIrrumpeCustomRegistry(ArcaBlockRendererRegistry.standard, React),
    [],
  );

  const theme = useMemo(
    () => (darkMode ? DARK_THEME : LIGHT_THEME),
    [darkMode],
  );

  useEffect(() => {
    document.documentElement.dataset.theme = darkMode ? "dark" : "light";
  }, [darkMode]);

  useEffect(() => {
    window.__ARCA_DEMO__ = {
      getStateHashes() {
        return {
          replicaA: runtime.storeA.stateHashHex(),
          replicaB: runtime.storeB.stateHashHex(),
        };
      },
      getBlockCount() {
        return collectComponents(runtime.storeA).size;
      },
      isConverged() {
        return (
          runtime.storeA.stateHashHex() ===
          runtime.storeB.stateHashHex()
        );
      },
      getOfficialTypesPresent() {
        const present = new Set(
          [...collectComponents(runtime.storeA).values()].map(
            (c) => c.definition.typeId,
          ),
        );
        return OFFICIAL_BLOCK_TYPE_IDS.filter((typeId) => present.has(typeId));
      },
      getCustomTypesPresent() {
        const present = new Set(
          [...collectComponents(runtime.storeA).values()].map(
            (c) => c.definition.typeId,
          ),
        );
        return [...present]
          .filter((typeId) => !OFFICIAL_BLOCK_TYPE_IDS.includes(typeId))
          .sort();
      },
      getSeededIds() {
        return runtime.seeded.ids;
      },
      getDataSourceA() {
        return runtime.dataSourceA;
      },
      getControllerA() {
        return runtime.controllerA;
      },
      getBlockText(textId) {
        return runtime.dataSourceA.getText(textId)?.visibleText ?? "";
      },
      toggleLockBlock(blockId) {
        return runtime.toggleLockBlock(blockId);
      },
      getLockedBlockIds() {
        return [...runtime.getLockedBlockIds()];
      },
    };
    return () => {
      runtime.dispose();
    };
  }, [runtime]);

  const actions = useMemo(
    () => ({
      onSelectHeading(headingId) {
        setToastMessage(`Selected TOC heading ${headingId.slice(0, 8)}…`);
        const candidates = document.querySelectorAll(
          '[data-studio-pane="replica-a"] [data-arca-block-id]',
        );
        for (const el of candidates) {
          if (el.getAttribute("data-arca-block-id") === headingId) {
            el.scrollIntoView?.({ behavior: "smooth", block: "center" });
            break;
          }
        }
      },
      onActivateLink(url) {
        setToastMessage(`Activated link: ${url}`);
      },
      onActivateMention(ref, label) {
        setToastMessage(
          label
            ? `Activated mention ${label} (${ref})`
            : `Activated mention ${ref}`,
        );
      },
      onActivateFootnote(identifier) {
        setToastMessage(`Jumped to footnote [^${identifier}]`);
        const candidates = document.querySelectorAll(
          '[data-studio-pane="replica-a"] [data-arca-footnote-identifier]',
        );
        for (const el of candidates) {
          if (el.getAttribute("data-arca-footnote-identifier") === identifier) {
            el.scrollIntoView?.({ behavior: "smooth", block: "center" });
            break;
          }
        }
      },
      onOpenMedia(blockId, url) {
        setToastMessage(`Opened media asset: ${url ?? blockId.slice(0, 8)}`);
      },
      resolveBlobURL(_sha256, mediaType) {
        if (mediaType === "image/svg+xml" && typeof window !== "undefined") {
          return `${window.location.origin}/assets/architecture-diagram.svg`;
        }
        return null;
      },
      onPasteFiles(files) {
        const captured = files.map((file) => ({
          name: file.name,
          type: file.type,
          size: file.size,
        }));
        if (typeof window !== "undefined") {
          window.__arcaLastPastedFiles = captured;
        }
        setToastMessage(
          `Captured ${captured.length} pasted file(s): ${captured.map((f) => f.name).join(", ")}`,
        );
        return true;
      },
      onPasteUrl() {
        return false;
      },
      onBeforeBlockDelete(blockId) {
        if (runtime.isBlockLocked(blockId)) {
          setToastMessage("Delete prevented: block is locked via onBeforeBlockDelete.");
          return false;
        }
        return true;
      },
    }),
    [runtime],
  );

  const handleReset = useCallback(() => {
    setRuntime(() => createStudioRuntime(initialRelayUrl, setToastMessage));
    setToastMessage("Reset Replica A and Replica B to a fresh 24+2 block studio document.");
  }, [initialRelayUrl]);

  return createElement(
    "div",
    {
      className: `studio-shell ${darkMode ? "studio-shell--dark" : "studio-shell--light"} ${
        unstyled ? "studio-shell--unstyled" : ""
      }`,
      "data-studio-ready": "true",
    },
    createElement(
      "header",
      { className: "studio-topbar" },
      createElement(
        "div",
        { className: "studio-brand" },
        createElement("span", { className: "studio-brand__mark" }, "A9"),
        createElement(
          "div",
          { className: "studio-brand__titles" },
          createElement(
            "h1",
            { className: "studio-brand__title" },
            "Arca-9 Web Utility",
          ),
          createElement(
            "p",
            { className: "studio-brand__subtitle" },
            runtime.relayUrl
              ? `Live relay: ${runtime.relayUrl}`
              : "In-browser two-replica WASM convergence · Rich-text editor + 24 official + 2 custom 131 blocks",
          ),
        ),
      ),
      createElement(ConvergencePill, {
        storeA: runtime.storeA,
        storeB: runtime.storeB,
      }),
      createElement(
        "div",
        { className: "studio-controls", role: "toolbar", "aria-label": "Studio controls" },
        createElement(
          "button",
          {
            type: "button",
            className: `studio-btn ${isEditable ? "studio-btn--active" : ""}`,
            "data-studio-toggle": "editable",
            onClick: () => setIsEditable((v) => !v),
          },
          isEditable ? "Editable" : "Read-only",
        ),
        createElement(
          "button",
          {
            type: "button",
            className: `studio-btn ${unstyled ? "studio-btn--active" : ""}`,
            "data-studio-toggle": "unstyled",
            onClick: () => setUnstyled((v) => !v),
          },
          unstyled ? "Unstyled" : "Styled",
        ),
        createElement(
          "button",
          {
            type: "button",
            className: `studio-btn ${darkMode ? "studio-btn--active" : ""}`,
            "data-studio-toggle": "theme",
            onClick: () => setDarkMode((v) => !v),
          },
          darkMode ? "Dark" : "Light",
        ),
        createElement("span", { className: "studio-divider", "aria-hidden": "true" }),
        createElement(HistoryControls, {
          storeA: runtime.storeA,
          onAction: setToastMessage,
        }),
        createElement(
          "button",
          {
            type: "button",
            className: "studio-btn",
            "data-studio-action": "reset",
            onClick: handleReset,
          },
          "Reset",
        ),
      ),
    ),
    createElement(
      "div",
      {
        className: "studio-toast",
        role: "status",
        "aria-live": "polite",
        "data-studio-toast": "true",
      },
      createElement("span", { className: "studio-toast__label" }, "Event"),
      createElement("span", { className: "studio-toast__text" }, toastMessage),
    ),
    createElement(FloatingMarkToolbar, {
      controller: runtime.controllerA,
      isEditable,
      onAction: setToastMessage,
    }),
    createElement(SlashCommandMenu, {
      controller: runtime.controllerA,
      isEditable,
      onAction: setToastMessage,
    }),
    createElement(MentionMenu, {
      controller: runtime.controllerA,
      isEditable,
      onAction: setToastMessage,
    }),
    createElement(
      "main",
      { className: "studio-grid" },
      createElement(
        "section",
        { className: "studio-pane", "data-studio-pane": "replica-a" },
        createElement(
          "div",
          { className: "studio-pane__header" },
          createElement("span", { className: "studio-pane__title" }, "Replica A — Local-First WASM"),
          createElement(ArcaParticipantList, {
            presence: runtime.presenceA,
            followSessionIdHex: followingA,
            onFollowChange: setFollowingA,
          }),
        ),
        createElement(BlockActionBar, {
          runtime,
          isEditable,
          onAction: setToastMessage,
        }),
        createElement(
          "div",
          { className: "studio-pane__body" },
          createElement(ArcaDocumentView, {
            dataSource: runtime.dataSourceA,
            registry,
            theme,
            unstyled,
            localState: runtime.localStateA,
            controller: runtime.controllerA,
            presence: runtime.presenceA,
            followSessionIdHex: followingA,
            isEditable,
            actions,
          }),
        ),
      ),
      createElement(
        "section",
        { className: "studio-pane", "data-studio-pane": "replica-b" },
        createElement(
          "div",
          { className: "studio-pane__header" },
          createElement("span", { className: "studio-pane__title" }, "Replica B — Converged Peer"),
          createElement(ArcaParticipantList, {
            presence: runtime.presenceB,
            followSessionIdHex: followingB,
            onFollowChange: setFollowingB,
          }),
        ),
        createElement(
          "div",
          { className: "studio-pane__body" },
          createElement(ArcaDocumentView, {
            dataSource: runtime.dataSourceB,
            registry,
            theme,
            unstyled,
            localState: runtime.localStateB,
            presence: runtime.presenceB,
            followSessionIdHex: followingB,
            isEditable,
            actions,
          }),
        ),
      ),
    ),
  );
}

async function bootstrap() {
  const rootEl = document.getElementById("root");
  if (!rootEl) {
    throw new Error("Missing #root mount element");
  }
  const relayUrl = parseOptionalRelayUrl();
  try {
    await collab.initArcaBrowserBundle();
    const root = createRoot(rootEl);
    root.render(createElement(StudioApp, { initialRelayUrl: relayUrl }));
  } catch (error) {
    const message = error instanceof Error ? error.stack || error.message : String(error);
    rootEl.textContent = `Arca-9 Web Utility failed to initialize WASM runtime: ${message}`;
    console.error("Arca-9 Web Utility bootstrap failed:", error);
  }
}

void bootstrap();
