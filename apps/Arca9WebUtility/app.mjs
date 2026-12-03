import React, {
  createElement,
  useCallback,
  useEffect,
  useMemo,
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
  OFFICIAL_BLOCK_TYPE_IDS,
  createArcaEmbeddedBlockDataSource,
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
      wireInProcessFallback();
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
  const localStateA = new ArcaBlockLocalState();
  const localStateB = new ArcaBlockLocalState();
  // Open core.details@1 ONLY in Replica A to showcase local-only UI state (0 CRDT mutations)
  localStateA.setDetailsOpen(seeded.ids.detailsId, true);

  return {
    storeA,
    storeB,
    dataSourceA,
    dataSourceB,
    localStateA,
    localStateB,
    seeded,
    relayUrl,
    dispose() {
      if (disposed) {
        return;
      }
      disposed = true;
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

/**
 * Isolated convergence pill subscribing directly to `storeA` and `storeB`
 * so the studio shell does not re-render on individual document mutations.
 */
function ConvergencePill({ storeA, storeB }) {
  const snapA = useSyncExternalStore(
    storeA.subscribe,
    storeA.getSnapshot,
    storeA.getSnapshot,
  );
  const snapB = useSyncExternalStore(
    storeB.subscribe,
    storeB.getSnapshot,
    storeB.getSnapshot,
  );

  const converged = snapA.stateHashHex === snapB.stateHashHex;
  const blockCount = collectComponents(storeA).size;
  const shortHash = snapA.stateHashHex.slice(0, 12);

  return createElement(
    "div",
    {
      className: `studio-pill ${converged ? "studio-pill--converged" : "studio-pill--syncing"}`,
      "data-studio-converged": converged ? "true" : "false",
      "data-studio-hash": snapA.stateHashHex,
      "data-studio-block-count": String(blockCount),
      title: `Replica A: ${snapA.stateHashHex}\nReplica B: ${snapB.stateHashHex}`,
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
          replicaA: runtime.storeA.getSnapshot().stateHashHex,
          replicaB: runtime.storeB.getSnapshot().stateHashHex,
        };
      },
      getBlockCount() {
        return collectComponents(runtime.storeA).size;
      },
      isConverged() {
        return (
          runtime.storeA.getSnapshot().stateHashHex ===
          runtime.storeB.getSnapshot().stateHashHex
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
    }),
    [],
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
              : "In-browser two-replica WASM convergence · 24 official + 2 custom 131 Irrumpe blocks",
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
          createElement(
            "span",
            { className: "studio-pane__meta" },
            isEditable ? "Interactive Editor · LocalState A" : "Read-only · LocalState A",
          ),
        ),
        createElement(
          "div",
          { className: "studio-pane__body" },
          createElement(ArcaDocumentView, {
            dataSource: runtime.dataSourceA,
            registry,
            theme,
            unstyled,
            localState: runtime.localStateA,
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
          createElement(
            "span",
            { className: "studio-pane__meta" },
            "Live Incremental Mirror · LocalState B",
          ),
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
            isEditable: false,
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
  }
}

void bootstrap();
