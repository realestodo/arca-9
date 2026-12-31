# `@arca9/react`

React connector and 24-block renderer/editor library for **Arca-9** (`v0.1.0-alpha.11`, MIT License, Node.js `>=22.0.0`, `react >=18.0.0`).

`@arca9/react` supports both embedded WebAssembly stores (`@arca9/react`, `@arca9/react/browser`) and **100% WASM-free, Node-free** thin-client stores and block editors (`@arca9/react/client`, `@arca9/react/blocks`).

## Collaborative presence

Pass a session's `ArcaPresenceController` to `ArcaDocumentView` and
`ArcaParticipantList` from `@arca9/react/blocks`. Connect the list's
`onFollowChange` to the same `followSessionIdHex` state on both components.
The editor publishes the local selection when editable. Use
`presenceOptions.renderLabel`, `labelTimeoutMs` and `animate` to customize
the display. `useArcaPresence(controller)` returns the live peer snapshot.
Dispose the controller before closing its connection.

## Installation

### External repositories (pinned release tarballs + `npm ci`)

`@arca9/react` declares both `react` and `@arca9/collab` in `peerDependencies` (packed tarballs contain zero `file:../typescript` runtime dependencies). Build both tarballs and `SHA256SUMS.txt` from a committed Arca-9 checkout:

```bash
node tools/pack_js_connectors.mjs --out-dir /tmp/arca9-tarballs --verify-install
```

Copy both `.tgz` archives into your repository (for example `vendor/`), verify their SHA-256 digests against `SHA256SUMS.txt`, and pin them together in `package.json`:

```json
{
  "dependencies": {
    "@arca9/collab": "file:./vendor/arca9-collab-0.1.0-alpha.11.tgz",
    "@arca9/react": "file:./vendor/arca9-react-0.1.0-alpha.11.tgz",
    "react": "^19.0.0",
    "react-dom": "^19.0.0"
  }
}
```

Generate `package-lock.json` once (`npm install`), commit it, and install reproducibly with:

```bash
npm ci
```

Declaring `@arca9/collab` as a peer dependency ensures `@arca9/react` and your application share a single `@arca9/collab` module instance and one initialized WASM binding registry.

### In-repo development

`connectors/react/package.json` keeps `"@arca9/collab": "file:../typescript"` in `devDependencies` for workspace builds and tests:

```bash
npm ci --prefix connectors/typescript
npm ci --prefix connectors/react
npm run build --prefix connectors/react
npm test --prefix connectors/react
```

## Exported Subpaths

| Subpath | Artifact | WASM-free | Node-free | Description |
|---|---|---|---|---|
| `@arca9/react` | `dist/browser.mjs` (ESM/browser) / `dist/index.js` (Node CJS) | No | Browser condition only | `ArcaReactStore`, `ArcaRuntimeProvider`, reactive hooks (`useArcaSnapshot`, `useArcaRootChildren`, `useArcaText`, `useArcaTableProjection`, `useArcaChartProjection`, `useArcaSelectionAnchors`, etc.; plus `useArcaThinComponent` via `./client`), `ArcaCollaborativeEditor`, `ArcaText`, `ArcaTableView`, plus re-exports of `./client` and `./blocks`. |
| `@arca9/react/browser` | `dist/browser.mjs` (ESM) | No | **Yes** | Explicit browser ESM entrypoint bound to `@arca9/collab/browser`, `./thin_client.mjs`, and `./blocks.bundle.mjs`. |
| `@arca9/react/client` | `dist/thin_client.mjs` (ESM) / `dist/thin_client.js` (CJS) | **Yes** | **Yes** | **100% WASM-free and Node-free** `ArcaThinReactStore`, `ArcaThinDocumentProvider`, thin-client hooks (`useArcaThinStore`, `useArcaThinSnapshot`, `useArcaThinChildren`, `useArcaThinComponent`, `useArcaThinText`, etc.), and re-exports of `@arca9/collab/client`. |
| `@arca9/react/blocks` | `dist/blocks.bundle.mjs` (ESM) / `dist/blocks/index.js` (CJS) | **Yes** | **Yes** | **100% WASM-free and Node-free** 24-block renderer & rich-text editor library (`<ArcaDocumentView />`, `ArcaBlockRendererRegistry`, `ArcaEmbeddedBlockDataSource`, `ArcaThinBlockDataSource`, `ArcaInMemoryBlockDataSource` with JSON snapshot export/import, `createArcaGuardedBlockDataSource`, `ArcaEditorShortcutOptions`, `--arca-*` theme tokens, and `unstyled` mode). |

## Browser Bootstrap (`initArcaBrowserBundle()`)

Bootstrap is required **only** when using the embedded WASM entrypoints (`@arca9/react` or `@arca9/react/browser`). Initialize `@arca9/collab/browser` once before rendering components that construct `ArcaReactStore`:

```tsx
import { createRoot } from "react-dom/client";
import { initArcaBrowserBundle } from "@arca9/collab/browser";

// Default: resolves ./collab_wasm_bg.wasm from @arca9/collab
await initArcaBrowserBundle();

// Or pass an explicit bundler-resolved URL for "@arca9/collab/wasm":
// await initArcaBrowserBundle(wasmUrl);

createRoot(document.getElementById("root")!).render(<App />);
```

Apps importing only `@arca9/react/client` and `@arca9/react/blocks` do **not** call `initArcaBrowserBundle()` and ship zero WebAssembly.

## Deferred Hashing (`hashMode`)

`ArcaReactStore.create(...)` and `ArcaReactStore.fromSnapshot(...)` default to `hashMode: "deferred"` (`hashMode?: "deferred" | "eager"`):

- `store.getSnapshot().stateHashHex` is `string | null` and stays `null` in deferred mode (never mutated out-of-band by read calls).
- React hooks and `<ArcaDocumentView />` subscribe and memoize on the monotonic `revision` counter, so keystrokes and remote patches never trigger full-document SHA-256 hashing.
- Call `store.stateHashHex()` on demand when you need the canonical `KernelStateHash`; it is purely read-only with respect to `getSnapshot()` (`Object.is(before, after)` stays `true` for React `useSyncExternalStore`), caching the digest privately until the next mutation, or opt into `hashMode: "eager"` if your UI requires an eager hash on every snapshot.

## Store Lifecycle (`store.free()` and `thinStore.dispose()`)

`ArcaReactStore` owns a WebAssembly `ArcaDocumentSession` handle in WASM linear memory:

- Call `store.free()` (or use `using` via `[Symbol.dispose]()`) when permanently tearing down a document store (for example on route exit, document switch, or workspace close).
- `store.free()` is idempotent; calling operational methods after `store.free()` fails closed with `ArcaError("RuntimeDisposed")`.
- If connected to a relay via `ArcaRelaySyncSession`, call `sync.dispose()` before `store.free()`.
- Under React `StrictMode` in development, effects mount, clean up, and remount once; create the store inside the owning effect (or controller) rather than freeing a `useMemo`-retained store inside an effect cleanup that will remount the same instance:

```tsx
import { useEffect, useState } from "react";
import { ArcaReactStore, ArcaRelaySyncSession } from "@arca9/react";
import { ArcaDocumentView } from "@arca9/react/blocks";

export function EmbeddedDocumentEditor({
  documentIdHex,
  scopeIdHex,
  actorIdHex,
  sessionIdHex,
  relayUrl,
  fetchTicket,
}: {
  documentIdHex: string;
  scopeIdHex: string;
  actorIdHex: string;
  sessionIdHex: string;
  relayUrl: string;
  fetchTicket: () => Promise<string>;
}) {
  const [store, setStore] = useState<ArcaReactStore | null>(null);

  useEffect(() => {
    const nextStore = ArcaReactStore.create({
      documentIdHex,
      scopeIdHex,
      actorIdHex,
    });
    const sync = new ArcaRelaySyncSession({
      sessionIdHex,
      document: nextStore.session,
      ticket: fetchTicket,
      autoReconnect: true,
    });
    setStore(nextStore);
    void sync.connect(relayUrl);

    return () => {
      sync.dispose();
      nextStore.free();
    };
  }, [documentIdHex, scopeIdHex, actorIdHex, sessionIdHex, relayUrl, fetchTicket]);

  if (!store) return null;
  return <ArcaDocumentView store={store} isEditable />;
}
```

For WASM-free thin stores (`ArcaThinReactStore`), call `thinStore.dispose()` on unmount to close the WebSocket and remove listeners.

## WASM-Free Thin & Standalone Editors (`./client` and `./blocks`)

Both `@arca9/react/client` and `@arca9/react/blocks` are verified free of `WebAssembly`, `collab_wasm`, `node:*`, and CommonJS `require()`:

```tsx
import { useEffect, useMemo } from "react";
import { ArcaThinReactStore } from "@arca9/react/client";
import { ArcaDocumentView } from "@arca9/react/blocks";

export function ThinDocumentEditor({
  documentIdHex,
  scopeIdHex,
  relayUrl,
  fetchTicket,
}: {
  documentIdHex: string;
  scopeIdHex: string;
  relayUrl: string;
  fetchTicket: () => Promise<string>;
}) {
  const thinStore = useMemo(
    () =>
      ArcaThinReactStore.create({
        documentIdHex,
        scopeIdHex,
        ticket: fetchTicket,
      }),
    [documentIdHex, scopeIdHex, fetchTicket],
  );

  useEffect(() => {
    void thinStore.connect(relayUrl);
    return () => thinStore.dispose();
  }, [thinStore, relayUrl]);

  return <ArcaDocumentView thinStore={thinStore} isEditable unstyled />;
}
```

`@arca9/react/blocks` also provides:

- `ArcaInMemoryBlockDataSource` for standalone non-collaborative editors, including deterministic versioned JSON snapshot export/import (`exportDocumentJson()`, `importDocument()`, `ArcaInMemoryBlockDataSource.fromDocument()`).
- `createArcaGuardedBlockDataSource` for client-side command/formatting policies (with `markKey` / `markKeys` / `inlineKind` / `inlineKinds` metadata on `editText` intents and atomic pre-flight refusal on shortcuts and triggers).
- Per-editor shortcut configuration via `shortcuts` (`ArcaEditorShortcutOptions`) on `<ArcaDocumentView />` and `ArcaBlockTextEditor`.

## Related Documentation

- [`@arca9/collab` README](../typescript/README.md)
- [Getting Started Guide](../../docs/getting-started.md)
- [Room Ticket Authentication (`SPEC-013`)](../../docs/auth-room-tickets.md)
- [WASM Runtime & Packaging Contract (`ADR-0020`)](../../adrs/0020-wasm-runtime-and-worker-harness-contract.md)
- [Security Policy](../../SECURITY.md)
