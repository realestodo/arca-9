# Getting Started with Arca-9 (`v0.1.0-alpha.1`)

**Arca-9** is a deterministic, provider-agnostic, native-first collaborative
backoffice engine (`v0.1.0-alpha.1`, MIT License) paired with lightweight native
and web clients so humans and AI agents collaborate over the same canonical
document graph.

This guide walks through all four pillars of the release:

1. [What Arca-9 Is](#1-what-arca-9-is)
2. [Engine & Sync Relay (`arca9-relay`)](#2-engine--sync-relay-arca9-relay)
3. [Swift Integrator (`Arca9SwiftUI` & `Arca9Client` — macOS 26 / iOS 26)](#3-swift-integrator-arca9swiftui--arca9client--macos-26--ios-26)
4. [TypeScript & React Integrator (`@arca9/collab` & `@arca9/react`)](#4-typescript--react-integrator-arca9collab--arca9react)
5. [Declarable Extensions (`131` Custom Blocks) & AI Agents](#5-declarable-extensions-131-custom-blocks--ai-agents)
6. [Verification Commands](#6-verification-commands)

---

## 1. What Arca-9 Is

Arca-9 separates collaborative document semantics from storage and identity:

- **One deterministic kernel:** A Rust core (`runtime/`) owns strict canonical
  CBOR encoding, domain-separated SHA-256 `ChangeId` / `KernelStateHash` /
  `SnapshotBlobHash` digests, causal change DAGs, run-compressed `RText` (14
  inline marks, 4 inline atom kinds, durable gap anchors, and first-class
  comment threads), a 24-definition Plate-parity component catalog, per-session
  undo/redo, and sealed-scope lineage (`ADR-0026`).
- **Two client topologies over one wire protocol (`sync-protocol-frame` v4):**
  1. **Embedded local-first clients** (`Arca9SwiftUI` over
     `CArca9FFI.xcframework`; `@arca9/collab` and `@arca9/react` over
     `collab-wasm`): instant offline local commits, automatic delta or
     snapshot-plus-tail catch-up, and quiescent state-hash verification.
  2. **Thin clients** (`Arca9Client` in pure Swift with zero FFI;
     `@arca9/collab/client` and `@arca9/react/client` with zero WASM): speak
     directly to `arca9-relay` using commands, canonical reads, per-session
     undo/redo, and incremental `PatchPush` fan-out.
- **Provider-agnostic persistence & authentication:** Storage providers
  (`memory`, `filesystem`, `postgres`) store canonical bytes and identity
  records only. Authentication uses provider-agnostic **`SPEC-013` v1 JWT Room
  Tickets** (`EdDSA` Ed25519 or `HS256`) minted by your own backend.

### Wire-stable tokens in `0.1.0-alpha.1`

To preserve bit-for-bit canonical wire and golden-vector compatibility across
alpha releases, a small set of internal protocol, header, benchmark, and
environment identifiers intentionally keep their frozen names:

| Surface | Frozen identifier |
|---|---|
| WebSocket subprotocol | `arcanine.v4` |
| Browser ticket subprotocol prefix | `arcanine.ticket.<jwt>` |
| Optional JWT header `typ` | `"arcanine+jwt"` (or `"JWT"`) |
| Native C ABI header filename | `arcanine_ffi.h` (`arca_*` symbols) |
| Relay environment variables & stdout | `ARCANINE_DATABASE_URL`, `ARCANINE_RELAY_BIN`, `ARCANINE_TEST_DATABASE_URL`, `ARCANINE_RELAY_LISTENING` |
| Benchmark harness binaries | `arcanine-stress`, `arcanine-contract-bench` |

---

## 2. Engine & Sync Relay (`arca9-relay`)

### Prerequisites

- **Rust `1.89+`** (workspace MSRV; `Rust 1.95+` is only needed for the optional `--features yjs-bench` benchmark baseline in `collab-debugger`) with `rustfmt` and `clippy`
- **Node.js `24+`** and the `wasm-bindgen` CLI version pinned in
  `runtime/Cargo.lock` (for TypeScript / React / WASM builds)
- **Xcode `26` / macOS `26`** plus Rust targets `aarch64-apple-darwin`,
  `aarch64-apple-ios`, and `aarch64-apple-ios-sim` (for Apple builds)
- **Python `3.10+`** (standard library only for validation, XCFramework build,
  and the golden oracle)

### Build `arca9-relay`

```bash
cargo build --manifest-path runtime/Cargo.toml --locked --release \
  -p collab-ws --bin arca9-relay
```

### Quick local run (memory or filesystem)

When neither `--require-auth` nor any verification key source is supplied,
`arca9-relay` runs in unauthenticated development mode. Keep unauthenticated
relays bound to `127.0.0.1` only.

```bash
# In-memory multi-room relay on loopback:
./runtime/target/release/arca9-relay \
  --bind 127.0.0.1:8080 \
  --multi-room \
  --provider memory

# Filesystem-backed multi-room relay (persists across restarts):
./runtime/target/release/arca9-relay \
  --bind 127.0.0.1:8080 \
  --multi-room \
  --provider filesystem \
  --data-dir ./arca9-data
```

On startup, `arca9-relay` prints a readiness line to stdout:

```text
ARCANINE_RELAY_LISTENING ws://127.0.0.1:8080 mode=multi-room max_rooms=256
```

### Production multi-room PostgreSQL / Supavisor run with `SPEC-013` auth

`PostgresProvider` executes every parameterized statement via unnamed
extended-protocol `query_typed*` / `execute_typed` queries and
transaction-scoped `pg_advisory_xact_lock`, so it works out of the box with
direct PostgreSQL (port `5432`), PgBouncer, and Supabase Supavisor transaction
pooling (port `6543`).

Always pass `--require-auth` in production so `arca9-relay` fails closed (exit
code `2`) if no key source is present, and terminate TLS (`wss://`) at a
reverse proxy or ingress in front of `arca9-relay` (which speaks plain `ws://`).

```bash
export ARCANINE_DATABASE_URL="postgres://arca9_relay:***@pooler.internal:6543/arca9"

# Option A: Ed25519 keyring file with zero-downtime `kid` rotation (recommended)
./runtime/target/release/arca9-relay \
  --bind 0.0.0.0:8080 \
  --multi-room \
  --max-rooms 256 \
  --provider postgres \
  --postgres-tls verify-full \
  --postgres-ca-cert /etc/arca9/pg-ca.pem \
  --postgres-install-schema \
  --postgres-pool-size 32 \
  --blocking-permits 64 \
  --require-auth \
  --auth-keyring-file /etc/arca9/room-ticket-keyring.json \
  --auth-issuer "https://auth.example.com" \
  --auth-audience "arca9-relay" \
  --auth-clock-skew-secs 30
```

You can also load single or multiple keys from environment variables instead of
(or in addition to) `--auth-keyring-file`:

```bash
# Ed25519 public key (64-char hex or base64url 32-byte raw key) from env:
--auth-ed25519-pubkey-env ARCA9_TICKET_ED25519_PUBKEY

# HS256 shared secret (>= 32 bytes; raw UTF-8 or `base64url:<value>`) from env:
--auth-hs256-secret-env ARCA9_TICKET_HS256_SECRET
```

Key CLI defaults:

| Flag | Default | Notes |
|---|---|---|
| `--bind <ADDR>` | `127.0.0.1:0` | TCP listener address. |
| `--multi-room` / `--max-rooms <N>` | off / `256` | On-demand `(document_id, scope_id)` rooms with idle eviction. |
| `--provider` | `memory` | `memory`, `filesystem` (requires `--data-dir`), or `postgres` (requires `--database-url` or `ARCANINE_DATABASE_URL`). |
| `--postgres-tls` | `require` | `verify-full` (with `--postgres-ca-cert`), `require`, `prefer`, or `disable`. |
| `--postgres-pool-size <N>` | `8` | Connection pool size for `--provider postgres`. |
| `--blocking-permits <N>` | `64` | Shared semaphore bounding concurrent blocking commits/recoveries. |
| `--auth-clock-skew-secs <SECS>` | `30` | Allowed `exp`/`nbf` clock skew (max `3600`). |

See [`docs/auth-room-tickets.md`](auth-room-tickets.md) for the complete JWT
claims schema, keyring rotation workflow, and zero-dependency WebCrypto minting
helpers.

### Deploying via Docker (`deploy/Dockerfile.relay`)

[`deploy/Dockerfile.relay`](../deploy/Dockerfile.relay) builds a minimal,
non-root (`USER arca9`) multi-stage image optimized for Linux ARM64:

```bash
# Portable Linux ARM64 (default: `-C target-feature=+outline-atomics` + runtime ARMv8 SHA-256)
docker build --platform linux/arm64 \
  -f deploy/Dockerfile.relay \
  -t arca9-relay:0.1.0-alpha.1 .

# Controlled cloud fleet example (AWS Graviton3):
docker build --platform linux/arm64 \
  --build-arg RUSTFLAGS="-C target-cpu=neoverse-v1" \
  -f deploy/Dockerfile.relay \
  -t arca9-relay:0.1.0-alpha.1-graviton3 .

# Run with PostgreSQL + mounted keyring:
docker run --rm -p 8080:8080 \
  -e ARCANINE_DATABASE_URL="$ARCANINE_DATABASE_URL" \
  -v /etc/arca9/room-ticket-keyring.json:/etc/arca9/keyring.json:ro \
  arca9-relay:0.1.0-alpha.1 \
  --bind 0.0.0.0:8080 \
  --multi-room \
  --provider postgres \
  --postgres-tls require \
  --postgres-pool-size 32 \
  --blocking-permits 64 \
  --require-auth \
  --auth-keyring-file /etc/arca9/keyring.json
```

See [`docs/arm64-builds.md`](arm64-builds.md) for all Graviton / Ampere
`RUSTFLAGS` profiles and determinism guarantees.

---

## 3. Swift Integrator (`Arca9SwiftUI` & `Arca9Client` — macOS 26 / iOS 26)

`connectors/swiftui` (`swift-tools-version: 6.2`, `.macOS(.v26)` and
`.iOS(.v26)`) exports three SwiftPM library products:

- **`Arca9SwiftUI`** — embedded local-first runtime statically linked against
  the 3-slice `CArca9FFI.xcframework` (`macos-arm64`, `ios-arm64`,
  `ios-arm64-simulator`), with off-main-thread `ArcaDocumentActor`,
  `@Observable` `ArcaObservableDocument`, native AppKit/UIKit rich-text editing
  (`ArcaNativeTextEditor`), `ArcaRelaySyncSession`, and the 24-block SwiftUI
  library (`ArcaDocumentView`, `ArcaBlockRendererRegistry`).
- **`Arca9Client`** — pure-Swift thin client (Foundation + CryptoKit +
  Observation only, **zero `CArca9FFI` linkage**) providing `ArcaThinClient`
  and `@Observable @MainActor ArcaThinDocumentStore`.
- **`Arca9TestSupport`** — deterministic fixtures and test helpers.

### Build and verify `CArca9FFI.xcframework`

For shipping Apple builds, pass `--release` (`opt-level = 3`, `lto = "thin"`,
`codegen-units = 1`, `apple-a12` iOS/iPadOS 26 floor with ARMv8.1 LSE atomics):

```bash
python3 tools/build_apple_xcframework.py --release
python3 tools/build_apple_xcframework.py --check --check-lse
```

`--check --check-lse` verifies all three `arm64` slices (`minos 26.0`),
byte-identical `arcanine_ffi.h` headers, and ARMv8.1 LSE atomic emission with
zero LL/SC loops across workspace `collab_*` objects.

### Add `connectors/swiftui` to `Package.swift`

```swift
// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "MyApp",
    platforms: [.macOS(.v26), .iOS(.v26)],
    dependencies: [
        .package(path: "../arca9/connectors/swiftui"),
    ],
    targets: [
        .executableTarget(
            name: "MyApp",
            dependencies: [
                // Embedded local-first SwiftUI + 24-block library:
                .product(name: "Arca9SwiftUI", package: "swiftui"),
                // Or for FFI-free thin clients only, depend solely on "Arca9Client".
            ]
        ),
    ]
)
```

### Open a document, sync with `ticketProvider`, and render 24+ blocks

```swift
import Arca9Client
import Arca9SwiftUI
import SwiftUI

struct CollaborativeDocumentScreen: View {
    @State private var document: ArcaObservableDocument?
    @State private var syncSession: ArcaRelaySyncSession?

    let documentId: ArcaId
    let scopeId: ArcaId
    let actorId: ArcaId
    let sessionId: ArcaId
    let relayURL: URL
    let fetchTicket: ArcaRoomTicketProvider

    private static let registry: ArcaBlockRendererRegistry =
        ArcaBlockRendererRegistry.standard.registering(
            typeId: "app.image-annotation",
            schemaVersion: 1
        ) { context in
            VStack(alignment: .leading, spacing: 6) {
                Text(context.block.stringField("caption") ?? "Annotated image")
                    .font(.headline)
                if let filter = context.block.stringField("filter") {
                    Text("Filter: \(filter)")
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                }
                context.renderSlot("notes")
            }
            .padding(10)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 8))
        }

    var body: some View {
        Group {
            if let document {
                ScrollView {
                    ArcaDocumentView(
                        document: document,
                        registry: Self.registry,
                        isEditable: true
                    )
                }
            } else {
                ProgressView("Opening document…")
            }
        }
        .task {
            do {
                let doc = try await ArcaObservableDocument.open(
                    documentId: documentId,
                    scopeId: scopeId,
                    actorId: actorId,
                    primaryTextId: .zero
                )
                let session = ArcaRelaySyncSession(
                    sessionId: sessionId,
                    document: doc,
                    reconnectPolicy: .default,
                    ticketProvider: fetchTicket
                )
                document = doc
                syncSession = session
                try await session.connect(url: relayURL)
            } catch {
                // Surface connection or authentication error to UI.
            }
        }
        .onDisappear {
            syncSession?.disconnect()
            syncSession = nil
        }
    }
}
```

For an FFI-free thin Swift client (no `CArca9FFI.xcframework` required), use
`ArcaThinDocumentStore` from `Arca9Client`:

```swift
import Arca9Client

let thinStore = ArcaThinDocumentStore(
    documentId: documentId,
    scopeId: scopeId,
    ticketProvider: fetchTicket
)
_ = try await thinStore.connect(url: relayURL)
```

`ArcaDocumentView(thinStore: thinStore, registry: registry)` also renders a
connected `ArcaThinDocumentStore` directly when you link `Arca9SwiftUI`.

### Launch `Arca-9 Utility` (macOS 26 app)

```bash
# Build XCFramework, arca9-relay, arca9-replay, compile Liquid Glass AppIcon.icon,
# assemble dist/Arca-9 Utility.app, and launch:
./script/build_and_run.sh

# Build, launch, and verify process startup:
./script/build_and_run.sh --verify
```

---

## 4. TypeScript & React Integrator (`@arca9/collab` & `@arca9/react`)

### Build the packages

```bash
cd connectors/typescript && npm ci && npm run build
cd ../react && npm ci && npm run build
```

Entrypoints:

- `@arca9/collab` / `@arca9/collab/browser` — embedded WASM runtime,
  `ArcaDocumentSession`, `ArcaRelaySyncSession`, Web Worker clients.
- `@arca9/collab/client` — **100% WASM-free** `ArcaThinClient`, CBOR/wire/host
  command codecs, and the Plate.js v53 JSON `<->` Arca-9 bridge.
- `@arca9/react` — `ArcaReactStore`, `ArcaRuntimeProvider`, and reactive hooks
  over the embedded runtime.
- `@arca9/react/client` — **100% WASM-free** `ArcaThinReactStore`,
  `ArcaThinDocumentProvider`, and thin-client hooks.
- `@arca9/react/blocks` — **100% WASM-free** 24-block React renderer library
  (`<ArcaDocumentView />`, `ArcaBlockRendererRegistry`, `--arca-*` theme tokens,
  and `unstyled` mode).

### Embedded WASM React editor with async ticket refresher & custom `131` block

In browsers, initialize the embedded WASM runtime once before mounting any
component that calls `ArcaReactStore.create(...)` (Node CJS loads the WASM
module automatically):

```tsx
import { createRoot } from "react-dom/client";
import { initArcaBrowserBundle } from "@arca9/collab/browser";

await initArcaBrowserBundle();
createRoot(document.getElementById("root")!).render(<App />);
```

> **Lifecycle note:** `ArcaReactStore` owns a WebAssembly runtime handle. Call
> `store.free()` when permanently tearing down a document store (for example on
> route exit or workspace switch) to release WASM linear memory cleanly.

```tsx
import { useEffect, useMemo } from "react";
import {
  ArcaReactStore,
  ArcaRelaySyncSession,
  type ArcaRoomTicketProvider,
} from "@arca9/react";
import {
  ArcaBlockRendererRegistry,
  ArcaDocumentView,
  readBlockStringField,
} from "@arca9/react/blocks";

export function EmbeddedDocumentView({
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
  fetchTicket: ArcaRoomTicketProvider;
}) {
  const store = useMemo(
    () => ArcaReactStore.create({ documentIdHex, scopeIdHex, actorIdHex }),
    [documentIdHex, scopeIdHex, actorIdHex],
  );

  const registry = useMemo(
    () =>
      ArcaBlockRendererRegistry.standard.clone().register(
        "app.image-annotation",
        (context) => (
          <figure data-arca-block-type={context.block.typeId}>
            <figcaption>
              {readBlockStringField(context.block, "caption") ?? "Annotated image"}
              {" — "}
              <code>{readBlockStringField(context.block, "filter") ?? "none"}</code>
            </figcaption>
            {context.renderSlot("notes")}
          </figure>
        ),
        1,
      ),
    [],
  );

  useEffect(() => {
    const sync = new ArcaRelaySyncSession({
      sessionIdHex,
      document: store.session,
      ticket: fetchTicket,
      maxTokenRefreshAttempts: 3,
    });
    void sync.connect(relayUrl);
    return () => {
      sync.disconnect();
    };
  }, [store, sessionIdHex, relayUrl, fetchTicket]);

  return (
    <ArcaDocumentView
      store={store}
      registry={registry}
      isEditable
      theme={{ accent: "#0d9488", radius: "10px" }}
    />
  );
}
```

### WASM-free thin client & `unstyled` mode (Tailwind / custom design systems)

When shipping zero WebAssembly to the browser, use `@arca9/react/client` with
`@arca9/react/blocks`. Pass `unstyled` to suppress all inline aesthetic styles
while retaining semantic `data-arca-*` attributes for Tailwind or custom CSS, or
omit `unstyled` and override `--arca-*` CSS custom properties (`--arca-surface`,
`--arca-accent`, `--arca-border`, `--arca-font-sans`, `--arca-font-mono`, etc.):

```tsx
import { useEffect, useMemo } from "react";
import {
  ArcaThinReactStore,
  type ArcaRoomTicketProvider,
} from "@arca9/react/client";
import { ArcaDocumentView } from "@arca9/react/blocks";

export function ThinTailwindDocumentView({
  documentIdHex,
  scopeIdHex,
  relayUrl,
  fetchTicket,
}: {
  documentIdHex: string;
  scopeIdHex: string;
  relayUrl: string;
  fetchTicket: ArcaRoomTicketProvider;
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

  return (
    <ArcaDocumentView
      thinStore={thinStore}
      unstyled
      className="flex flex-col gap-3 p-6 text-slate-900 dark:text-slate-100"
    />
  );
}
```

### Launch `Arca-9 Web Utility`

After building `@arca9/collab` and `@arca9/react`, start the zero-bundler Node
ESM server:

```bash
node apps/Arca9WebUtility/server.mjs
```

Open `http://127.0.0.1:4173/` (customize with `HOST` and `PORT`, and optionally
connect to a running `arca9-relay` via `?relay=ws://127.0.0.1:8080`).

---

## 5. Declarable Extensions (`131` Custom Blocks) & AI Agents

### App-defined custom blocks via operation `131` (no Rust changes)

Applications introduce domain-specific blocks (for example non-destructive image
filters, annotation cards, or approval panels) by declaring a manifest under the
`core.generic.v1` state profile and appending it once to the scope's effective
registry via `appendRegistryDefinitions` (operation `131`):

```ts
import {
  ArcaThinClient,
  Cbor,
  attachToScopeRootStep,
  blockNeighbors,
  manifestJsonToCborValue,
  resolveDefinition,
} from "@arca9/collab/client";

const IMAGE_ANNOTATION_MANIFEST = {
  manifest_format: 1,
  type_id: "app.image-annotation",
  schema_version: 1,
  state_profile: "core.generic.v1",
  fields: {
    caption: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 256 },
    },
    filter: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 64 },
    },
  },
  slots: {
    notes: {
      allowed_definitions: [{ type_id: "core.paragraph", schema_version: 1 }],
      min: 0,
      max: null,
    },
  },
  commands: [
    { name: "create", runtime_command: "CreateComponent", atomic: true },
    { name: "attach", runtime_command: "AttachComponent", atomic: true },
    { name: "move", runtime_command: "MoveComponent", atomic: true },
    { name: "detach", runtime_command: "DetachComponent", atomic: true },
    { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
    { name: "restore", runtime_command: "RestoreComponent", atomic: true },
    { name: "set_field", runtime_command: "SetField", atomic: true },
  ],
  anchors: [],
  capabilities: ["core.container"],
  migration_policy: "explicit_only",
};

export async function addImageAnnotationBlock(client: ArcaThinClient) {
  // 1. Register the custom manifest (idempotent once present in the scope registry):
  await client.executeStep({
    kind: "appendRegistryDefinitions",
    definitions: [manifestJsonToCborValue(IMAGE_ANNOTATION_MANIFEST)],
  });

  // 2. Resolve the content-addressed definition key and instantiate + attach:
  const keys = await client.readRegistryKeys();
  const definition = resolveDefinition(keys, "app.image-annotation", 1);

  const created = await client.executeStep({
    kind: "createComponent",
    definition,
    initialFields: [
      ["caption", Cbor.text("Product hero shot")],
      ["filter", Cbor.text("contrast(1.12) saturate(1.08)")],
    ],
    references: [],
  });
  const componentIdHex = created.created.find((c) => c.kind === "component")!.idHex;

  const roots = await client.rootChildren();
  const { before, after } = blockNeighbors(roots, roots.length);
  await client.executeStep(attachToScopeRootStep(componentIdHex, before, after));
}
```

Clients that have not registered a custom UI view for `app.image-annotation@1`
automatically render it safely through `ArcaUnknownBlockFallback` (React) or
`ArcaBlockRendererRegistry.defaultFallbackRenderer` (SwiftUI), including its
nested `notes` slot.

### Headless AI agents over `@arca9/collab/client`

AI agents connect as first-class attributable actors using the WASM-free
`ArcaThinClient` and a least-privilege SPEC-013 JWT Room Ticket minted by your
backend:

- Grant `perms: ["read", "comment"]` for review/critique agents that may only
  create or reply to anchored comment threads (all document mutations are
  rejected with `Forbidden` by `arca9-relay`).
- Grant `perms: ["read", "write"]` for authoring agents that edit text or
  structured blocks alongside humans.

```ts
import { ArcaThinClient } from "@arca9/collab/client";

export async function runReviewAgent(params: {
  relayUrl: string;
  documentIdHex: string;
  scopeIdHex: string;
  fetchAgentTicket: () => Promise<string>; // minted with perms: ["read", "comment"]
}) {
  const agent = new ArcaThinClient({
    documentIdHex: params.documentIdHex,
    scopeIdHex: params.scopeIdHex,
    ticket: params.fetchAgentTicket,
  });

  await agent.connect(params.relayUrl);
  try {
    const roots = await agent.rootChildren();
    for (const blockIdHex of roots) {
      const block = await agent.readComponent(blockIdHex);
      const textField = block.fields.get("text");
      if (textField?.kind !== "ownedText") continue;

      const text = await agent.readText(textField.textIdHex);
      const todoUtf16 = text.visible.indexOf("TBD");
      if (todoUtf16 >= 0) {
        const startScalar = [...text.visible.slice(0, todoUtf16)].length;
        await agent.executeStep({
          kind: "createComment",
          textIdHex: textField.textIdHex,
          startScalar,
          endScalar: startScalar + 3,
          body: "Replace placeholder with the verified release target.",
          createdBy: "agent:review-bot",
          quotedContext: "TBD",
        });
      }
    }
  } finally {
    agent.disconnect();
  }
}
```

---

## 6. Verification Commands

Run these sequentially from the repository root (avoid concurrent Cargo, Swift,
or npm builds):

```bash
# 1. Rust formatting, clippy, and full workspace tests
cargo fmt --manifest-path runtime/Cargo.toml --all --check
cargo clippy --manifest-path runtime/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo test --manifest-path runtime/Cargo.toml --locked --workspace

# 2. Repository validation, C ABI parity, independent Python golden oracle (1,656 checks), and release export test
python3 tools/validate_repo.py
python3 tools/generate_native_abi.py --check
python3 tools/oracle/verify.py
python3 tools/test_release_export.py

# 3. Build arca9-relay and 3-slice CArca9FFI.xcframework (with LSE verification)
cargo build --manifest-path runtime/Cargo.toml --locked -p collab-ws --bin arca9-relay
export ARCANINE_RELAY_BIN="$PWD/runtime/target/debug/arca9-relay"
python3 tools/build_apple_xcframework.py
python3 tools/build_apple_xcframework.py --check --check-lse

# 4. TypeScript, React, and Arca-9 Web Utility tests
npm test --prefix connectors/typescript
npm test --prefix connectors/react
node --test apps/Arca9WebUtility/demo.test.mjs

# 5. Swift tests (FFI-free Arca9Client, full macOS package, Arca-9 Utility, and live iOS Simulator)
swift test --package-path connectors/swiftui --filter Arca9ClientTests
swift test --package-path connectors/swiftui
swift test --package-path apps/Arca9Utility
(cd connectors/swiftui && xcodebuild test -scheme Arca9SwiftUI-Package \
  -destination "platform=iOS Simulator,name=iPhone 18 Pro" -quiet)

# 6. All 6 conformance surfaces (Rust, C ABI, Rust WASM, TypeScript, React, SwiftUI)
python3 tools/run_conformance_vectors.py
```

For full CI job definitions and PostgreSQL positive-evidence testing, see
[`docs/ci.md`](ci.md).
