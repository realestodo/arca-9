# `@arca9/collab`

TypeScript connector for the **Arca-9** collaborative document runtime (`v0.1.0-alpha.10`, MIT License, Node.js `>=22.0.0`).

`@arca9/collab` supports two client topologies over `sync-protocol-frame` v4:

- **Embedded local-first runtime (`@arca9/collab`, `@arca9/collab/browser`):** runs the deterministic Rust kernel compiled to WebAssembly (`collab-wasm`) for instant offline commits, incremental UTF-16 patches, local undo/redo, and relay sync (`ArcaDocumentSession`, `ArcaRelaySyncSession`, Web Worker clients).
- **WASM-free thin client (`@arca9/collab/client`):** 100% WebAssembly-free and Node-free client (`ArcaThinClient`), canonical CBOR/wire/host-command/read-query/reapply-plan codecs, `SPEC-013` Room Ticket helpers, and the Plate.js v53 bridge.

## Collaborative presence

Create one `ArcaPresenceController` per `ArcaThinClient` or
`ArcaRelaySyncSession`. Pass a profile such as
`{kind: "human", name: "Zoë", color: "#3B82F6"}`. The controller publishes
the profile automatically. Custom editors call
`setSelection({textIdHex, startScalar, endScalar}, visibleText)` with the
exact displayed text and Unicode scalar offsets. Call `setSelection(null)`
on blur. Use `subscribe` and `getSnapshot().peers` to observe participants.
Call `dispose()` before disconnect. Thin sharing requires a relay supporting
read tags 14 and 15. Profile fields are peer-supplied display data.

## Installation

### External repositories (pinned release tarballs + `npm ci`)

Build deterministic release tarballs (`[profile.wasm-release]` + `wasm-opt`) and `SHA256SUMS.txt` from a committed Arca-9 checkout:

```bash
node tools/pack_js_connectors.mjs --out-dir /tmp/arca9-tarballs --verify-install
```

Copy the `.tgz` archive into your repository (for example `vendor/`), verify its SHA-256 against `SHA256SUMS.txt`, and pin it in `package.json`:

```json
{
  "dependencies": {
    "@arca9/collab": "file:./vendor/arca9-collab-0.1.0-alpha.10.tgz"
  }
}
```

When pairing with `@arca9/react`, pin both tarballs together in your app's `dependencies`. `@arca9/react` declares `@arca9/collab` in `peerDependencies`, so external installs resolve one shared `@arca9/collab` instance with zero `file:../typescript` runtime references. Generate `package-lock.json` once (`npm install`), commit it, and run reproducible installs with:

```bash
npm ci
```

### In-repo development

```bash
npm ci --prefix connectors/typescript
npm run build --prefix connectors/typescript
npm test --prefix connectors/typescript
```

- `npm run build` compiles `collab-wasm` using `--profile wasm-release` and runs `wasm-opt -Oz` when available (set `ARCA9_REQUIRE_WASM_OPT=1` to fail closed if `wasm-opt` is missing; set `ARCA9_WASM_PROFILE=dev` for fast local iteration).
- `generated/` is a build-time intermediate only and is excluded from packed tarballs (`"files": ["dist", "README.md"]`).

## Exported Subpaths

| Subpath | Artifact | WASM-free | Node-free | Description |
|---|---|---|---|---|
| `@arca9/collab` | `dist/index.js` (Node CJS) / `dist/browser.bundle.mjs` (browser) | No | Browser condition only | Full embedded API (`ArcaRuntime`, `ArcaDocumentSession`, `ArcaRelaySyncSession`, `ArcaThinClient`, `ArcaWorkerRuntimeClient`, `ArcaBrowserWorkerClient`, and codecs). Node CJS loads `dist/collab_wasm_bg.wasm` automatically via `dist/collab_wasm_node.js`. |
| `@arca9/collab/browser` | `dist/browser.bundle.mjs` (ESM) / `dist/browser.js` (CJS) | No | **Yes** | Browser and Web Worker entrypoint exporting `initArcaBrowserBundle()`, `initArcaBrowserBundleSync()`, `initializeBrowserWasmBindings()`, embedded runtime/session/sync classes, and codecs. |
| `@arca9/collab/client` | `dist/client.bundle.mjs` (ESM) / `dist/thin_client.js` (CJS) | **Yes** | **Yes** | **100% WASM-free and Node-free** `ArcaThinClient`, canonical CBOR/wire/host-command/read-query/scope-policy/reapply-plan codecs, `SPEC-013` ticket helpers (`buildArcaWebSocketProtocols`), and Plate.js v53 bridge. |
| `@arca9/collab/wasm` | `dist/collab_wasm_bg.wasm` | — | **Yes** | Single canonical size-optimized WebAssembly binary (no duplicate `.wasm` copies inside the package). |
| `@arca9/collab/esm/*` | `dist/esm/*.mjs` | Per module (`thin_client.mjs` is WASM-free) | **Yes** | Individual browser-clean ES modules for zero-bundler setups and Web Workers (`dist/esm/collab_wasm.mjs` resolves `../collab_wasm_bg.wasm`). |

## Browser & Web Worker Bootstrap (`initArcaBrowserBundle()`)

Node.js CJS (`import ... from "@arca9/collab"` / `require("@arca9/collab")`) initializes WebAssembly synchronously at module load time.

In browsers and bundlers, initialize WASM **once** before calling `ArcaRuntime.create(...)`, `ArcaDocumentSession.create(...)`, or `fromSnapshot(...)`. Calling embedded constructors before initialization fails closed with `ArcaError("WasmNotInitialized")`:

```ts
import {
  ArcaDocumentSession,
  ArcaRelaySyncSession,
  initArcaBrowserBundle,
} from "@arca9/collab/browser";

// Default: resolves ./collab_wasm_bg.wasm relative to dist/browser.bundle.mjs
await initArcaBrowserBundle();

// Or supply an explicit URL, Response, Promise<Response>, BufferSource, or WebAssembly.Module
// (for example, a bundler asset URL imported from "@arca9/collab/wasm"):
// await initArcaBrowserBundle(wasmUrl);

const session = ArcaDocumentSession.create({
  documentIdHex,
  scopeIdHex,
  actorIdHex,
});

const sync = new ArcaRelaySyncSession({
  sessionIdHex,
  document: session,
  ticket: fetchRoomTicket,
  autoReconnect: true,
});
await sync.connect("wss://relay.example.com");
```

In Web Workers receiving pre-fetched `.wasm` bytes or a compiled `WebAssembly.Module`, initialize synchronously with `initArcaBrowserBundleSync(wasmBytesOrModule)` or use `attachBrowserWorkerHost` with `ArcaBrowserWorkerClient`.

## Deferred Hashing (`hashMode`)

`ArcaDocumentSession` defaults to `hashMode: "deferred"` (`hashMode?: "deferred" | "eager"` in `ArcaDocumentSessionOptions`) so interactive typing and batch application avoid `O(N)` full-document SHA-256 hashing on every keystroke:

- Mutations in `"deferred"` mode call the additive `*DeferredHash` WASM methods (`transactHostCommandDeferredHash`, `applyChangesDeferredHash`, `undoDeferredHash`, `redoDeferredHash`, etc.).
- `session.getSnapshot().stateHashHex` and `ArcaPatchStreamEvent.stateHashHex` are typed `string | null` and stay `null` in `"deferred"` mode (never a hidden side-effecting getter, and never mutated out-of-band by read calls).
- Call `session.stateHashHex()` whenever you need the canonical `KernelStateHash` (for diagnostics, assertions, or persistence checks); it is purely read-only with respect to `getSnapshot()` (`Object.is(before, after)` stays `true` for React `useSyncExternalStore`), caching the digest privately until the next state mutation, `replaceFromSnapshot()`, or rollback.
- `ArcaRelaySyncSession` tracks `document.getSnapshot().revision` on local edits (`localStateHashHex: string | null`) and computes `stateHashHex()` only at protocol sync boundaries (`ServerHello`, `SnapshotEnd`, `CatchUpBatch(done = true)`, and explicit resync).
- Pass `hashMode: "eager"` if your integration requires `stateHashHex` to be populated eagerly on every snapshot and patch event.

## WASM-Free Thin Client (`@arca9/collab/client`)

`@arca9/collab/client` contains zero `WebAssembly`, `collab_wasm`, `node:*`, or CommonJS `require()` references in `dist/client.bundle.mjs`, so it runs in browsers, edge runtimes, and Node without loading `.wasm`:

```ts
import {
  ArcaThinClient,
  type ArcaRoomTicketProvider,
} from "@arca9/collab/client";

const fetchRoomTicket: ArcaRoomTicketProvider = async () => {
  const res = await fetch(`/api/docs/${documentIdHex}/ticket`, {
    method: "POST",
    credentials: "include",
  });
  if (!res.ok) throw new Error(`Ticket mint failed (${res.status})`);
  return ((await res.json()) as { ticket: string }).ticket;
};

const client = new ArcaThinClient({
  documentIdHex,
  scopeIdHex,
  ticket: fetchRoomTicket,
});

await client.connect("wss://relay.example.com");
```

## Lifecycle & Memory Ownership (`free()` / `dispose()`)

- `ArcaRuntime` and `ArcaDocumentSession` own Rust allocations in WebAssembly linear memory. Always call `session.free()` (or `runtime.free()`, or use `using` via `[Symbol.dispose]()`) when permanently tearing down a document.
- `free()` is idempotent; calling operational methods after `free()` fails closed with `ArcaError("RuntimeDisposed")`.
- Disconnect relay sessions before freeing the underlying document session:

```ts
sync.dispose();
session.free();
```

- Never pass live `ArcaRuntime` or `ArcaDocumentSession` handles across `Worker.postMessage` or `structuredClone`; transfer only detached `Uint8Array` change/snapshot bytes and plain structured-cloneable values.

## Related Documentation

- [Getting Started Guide](../../docs/getting-started.md)
- [Room Ticket Authentication (`SPEC-013`)](../../docs/auth-room-tickets.md)
- [WASM Runtime & Packaging Contract (`ADR-0020`)](../../adrs/0020-wasm-runtime-and-worker-harness-contract.md)
- [`@arca9/react` README](../react/README.md)
- [Security Policy](../../SECURITY.md)
