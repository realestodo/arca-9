# Changelog

All notable changes to **Arca-9** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and
Arca-9 adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
during pre-release (`0.1.0-alpha.*`).

## [0.1.0-alpha.3] - 2026-12-04

Brings `Arca9Client`, `Arca9SwiftUI` (macOS 26 AppKit & iOS 26 UIKit), and
`apps/Arca9Utility` to full 1:1 editing, headless host-hook, and thin-client
resilience parity with `@arca9/collab` and `@arca9/react` (`v0.1.0-alpha.2`),
with zero changes to frozen wire, snapshot, C ABI, `CArca9FFI.xcframework`, or
golden-vector contracts.

### Added

#### Thin-Client Reconnection & JWT Refresh (`Arca9Client`, Foundation-only)
- **Automatic backoff reconnection (`ArcaThinReconnectPolicy`, `ArcaThinClient`):**
  Adds pure-Foundation `ArcaThinReconnectPolicy` (overflow-safe exponential
  backoff, `.default` / `.disabled`, injectable `sleep`, `maxAttempts`,
  `maxTokenRefreshAttempts`), automatic reconnection on unexpected drops when
  enabled, mid-session `TokenExpired` JWT refresh-reconnect using async
  `ticketProvider`, proactive `refreshAndReconnect(ticket:)`, terminal stop on
  `Forbidden` / `DocumentSealed` / static expired tickets, clean reconnect task
  cancellation on `disconnect()` / `deinit`, and `reconnectCount` /
  `isReconnecting` / `reconnectAttempt` state on `ArcaThinClient.Snapshot` and
  `ArcaThinDocumentStore`.
- **Coalesced store re-hydration (`ArcaThinDocumentStore`):** Automatically
  re-fetches canonical tree state (`refreshTree()`) after transparent reconnects
  using monotonic task-token ownership and reference-counted suppression across
  overlapping explicit `refreshAndReconnect(ticket:)` calls.
- **Zero-FFI purity preserved:** `Arca9Client` remains 100% free of `SwiftUI`,
  `AppKit`, `UIKit`, `CArca9FFI`, `arca_*` symbols, and `try?`.

#### Atomic Block Commands & Native Rich-Text Editor Parity (`Arca9SwiftUI`, macOS 26 + iOS 26)
- **Single-`ChangeBody` atomic host transactions (`ArcaDocumentActor`, `ArcaObservableDocument`, `ArcaRuntimeHandle`):**
  Exposes `runAtomicHostTransaction` wrapping frozen C ABI 1.2
  `beginTransaction` / `executeHostCommand` / `commitTransaction` so multi-step
  block edits commit as one canonical `ChangeBody` and revert in a single
  `UndoManager` step.
- **Full atomic block, rich-text, table & column commands (`ArcaBlockDataSource`, `ArcaEditorCommands`):**
  Adds `setTextMark`, `clearTextMark`, `toggleTextMark`, `insertTextInline`,
  `createBlock`, `splitBlock` (preserving tail marks and inline atoms),
  `mergeWithPreviousBlock`, `convertBlock`, `moveBlock` / `moveBlockByDelta`,
  `deleteBlock`, `indentBlock`, and table/column primitives (`addTableRow`,
  `deleteTableRow`, `addTableColumn`, `deleteTableColumn`,
  `toggleTableHeaderRow`, `addColumn`, `deleteColumn`) across both
  `ArcaEmbeddedBlockDataSource` (single `ChangeBody`) and
  `ArcaThinBlockDataSource` (shared `undoGroup`).
- **Plate/Notion keyboard ergonomics & headless host hooks across AppKit + UIKit (`ArcaNativeTextEditor`, `ArcaUIKitTextEditor`, `ArcaEditorController`, `ArcaDocumentView`):**
  Adds `Return` block split, `Shift+Return` soft newline (`core.code-block`
  aware), `Backspace` at offset `0` (outdent / clear list / convert heading /
  merge with previous block), `Tab` / `Shift+Tab` indent/outdent,
  `Option+ArrowUp/Down` block reorder, cross-block Arrow navigation,
  `Cmd+B/I/U/E/Shift+S` formatting shortcuts with collapsed-caret
  `pendingMarks`, Markdown shortcuts (`# `..`###### `, `- `, `1. `, `[] `,
  `> `, `---`), rich HTML paste + URL-over-selection auto-link + file paste,
  and headless hooks (`onSelectionChange`, `onSlashTrigger`, `onMentionTrigger`,
  `onPasteFiles`, `onPasteUrl`, `onBeforeBlockDelete`), while keeping
  standalone single-text editors backward-compatible.
- **Upgraded `Arca-9 Utility.app` Studio & Cross-Platform Verification:** Wires
  the live formatting bar, `/` slash popover, `@` mention popover, block lock /
  move / delete, and table/column controls in `apps/Arca9Utility`
  (`BlockLibraryStore`, `BlockLibraryStudioView`), verified on macOS 26
  (`Arca9SwiftUITests`, `Arca9ClientTests`, `Arca9UtilityTests`, live
  `Arca-9 Utility.app`) and live iOS 26 Simulator (`iPhone 18 Pro` UIKit
  `xcodebuild test`).

### Changed
- Bumped workspace crates, npm packages (`@arca9/collab`, `@arca9/react`), and
  macOS utility metadata from `0.1.0-alpha.2` to `0.1.0-alpha.3`.

## [0.1.0-alpha.2] - 2026-12-04

Adds a headless Plate/Notion-class `contenteditable` rich-text editor in
`@arca9/react/blocks` (replacing `<textarea>` editing), atomic single-transaction
block editing commands, and automatic reconnection with JWT Room Ticket refresh
in `ArcaThinClient` / `ArcaThinReactStore`, with zero changes to frozen wire,
snapshot, C ABI, or golden-vector contracts.

### Added

#### Headless Rich-Text Editor (`@arca9/react/blocks`)
- **True `contenteditable` rich-text editing (`ArcaRichTextEditor`, `rich_text_dom.ts`):**
  Replaces `<textarea>` inside `ArcaBlockTextEditor` with a canonical
  `contenteditable="true"` surface preserving all 14 official marks, 4 inline
  void atoms (`core.mention`, `core.date`, `core.inline-equation`,
  `core.footnote-reference` as atomic `contentEditable="false"` 1-scalar tokens),
  surrogate-pair/emoji scalar mapping, IME composition safety (Spanish dead keys
  and CJK), and concurrent remote caret remapping.
- **Formatting shortcuts & collapsed-caret pending marks:** `Cmd/Ctrl+B` (bold),
  `I` (italic), `U` (underline), `E`/`` ` `` (code), `Shift+S`/`Shift+X`
  (strikethrough), `Z` / `Shift+Z` (undo/redo), plus `pendingMarks` applied on
  subsequent typing when the caret is collapsed.
- **Atomic block editing primitives on `ArcaBlockDataSource` (`data_source_ops.ts`, `editor_commands.ts`):**
  `setTextMark`, `clearTextMark`, `toggleTextMark`, `insertTextInline`,
  `createBlock`, `splitBlock` (`Enter`, preserving tail marks & inline atoms),
  `mergeWithPreviousBlock` (`Backspace` at offset `0`, outdenting/clearing
  lists/converting headings/merging blocks), `convertBlock`, `moveBlock` /
  `moveBlockByDelta` (`Alt+ArrowUp/Down`), `deleteBlock`, `indentBlock`
  (`Tab` / `Shift+Tab`), Markdown shortcuts (`# `..`###### `, `- `, `1. `,
  `[] `, `> `, `---`), cross-block Arrow navigation, and table/column editing
  (`addTableRow`, `deleteTableRow`, `addTableColumn`, `deleteTableColumn`,
  `toggleTableHeaderRow`, `addColumn`, `deleteColumn`). Executes as a single
  canonical `ChangeBody` and single undo step on embedded `ArcaReactStore` via
  `executeHostCommand(txHandle, command)` and via shared `undoGroup` on
  `ArcaThinReactStore`.
- **Headless host UI hooks (`editor_controller.ts`):** `onSelectionChange`
  (active marks, link href, `boundingRect`), `onSlashTrigger` (`/`),
  `onMentionTrigger` (`@`), `onPasteFiles`, `onPasteUrl`, rich HTML + URL-on-selection
  auto-link paste handling, and `onBeforeBlockDelete` block-locking guard.
- **Upgraded `Arca-9 Web Utility` & Playwright E2E suite:** Reference floating
  toolbar, `/` slash menu, `@` mention picker, and block/table controls in
  `apps/Arca9WebUtility/app.mjs`, verified by 10 live headless Chromium
  Playwright E2E flows in `apps/Arca9WebUtility/editor.playwright.mjs` with
  bit-for-bit two-replica WASM `stateHash` convergence.

#### Thin-Client Reconnection & Embedded Host Transactions (`@arca9/collab`, `@arca9/react`)
- **Automatic backoff reconnection & JWT ticket refresh (`ArcaThinClient`, `ArcaThinReactStore`):**
  Adds `autoReconnect`, `reconnectBaseDelayMs`, `reconnectMaxDelayMs`,
  `maxReconnectAttempts`, `maxTokenRefreshAttempts`, injectable `retryScheduler`,
  `reconnectCount` / `isReconnecting` / `reconnectAttempt` snapshot state,
  automatic mid-session `TokenExpired` refresh-reconnect with function ticket
  providers, proactive `refreshAndReconnect()`, clean timer cancellation on
  `disconnect()`/`dispose()`, and automatic `ArcaThinBlockDataSource` re-hydration
  on reconnect.
- **Embedded multi-step host transactions:** Exposes `executeHostCommand(txHandle, command)`
  on `ArcaDocumentSession` and `ArcaReactStore` wrapping the existing frozen
  WASM runtime entrypoint.
- **Thin-client & blocks purity preserved:** `@arca9/collab/client`,
  `@arca9/react/client`, and `@arca9/react/blocks` remain 100% free of WASM and
  `node:*` imports.

### Changed
- Bumped workspace crates, npm packages (`@arca9/collab`, `@arca9/react`), and
  macOS utility metadata from `0.1.0-alpha.1` to `0.1.0-alpha.2`.

## [0.1.0-alpha.1] - 2026-12-01

First public alpha release of **Arca-9**: a deterministic, provider-agnostic,
native-first collaborative backoffice engine with official Rust, Swift (macOS 26
/ iOS 26), TypeScript, and React integrators for human, multi-user, and AI agent
collaboration.

### Added

#### Core Rust Runtime & Canonical Contracts (`0.1.0-alpha.1`)
- **Deterministic replication kernel (`runtime/`):** 15 workspace crates at
  `0.1.0-alpha.1` implementing strict deterministic CBOR (`collab-codec`),
  domain-separated SHA-256 `ChangeId` / `KernelStateHash` / `SnapshotBlobHash`
  (`collab-types`), causal change DAGs and version summaries (`collab-history`),
  run-compressed FugueMax-equivalent `RText` with 14 inline marks, 4 inline atom
  kinds (`core.mention`, `core.date`, `core.inline-equation`,
  `core.footnote-reference`), durable gap anchors, and first-class replicated
  comment threads (`collab-text`, `collab-runtime`).
- **24-definition Plate-parity component kernel & manifest-only extensibility:**
  Content-addressed official component registry
  (`schemas/component-registry-official.json`, `ADR-0023`) covering 24 official
  block definitions across `core.generic.v1`, `core.dataset.v3`, and
  `core.derived-view.v1`, plus dynamic app-defined custom block registration via
  operation `131` (`AppendRegistryDefinitions`, `ADR-0022`) with zero Rust core
  or schema changes.
- **Sealed scopes, clean-genesis lineage & anchor-safe reapplication (`ADR-0026`):**
  Scope sealing (`SealRequest`), predecessor/successor lineage inspection
  (`LineageRequest` / `ScopeLineage`), and deterministic
  `successor-reapply-plan` compilation and execution (`PlanReapplyRequest` /
  `PlanReapplyResponse`).
- **Per-session undo/redo & R0 projection patch batches:** Isolated per-session
  undo/redo stacks (`undo`, `redo`, `closeUndoGroup`) and revisioned projection
  patch batches across Native C ABI v1.2 (`58` exports, `13` structs, `5`
  capability flags) and WebAssembly (`collab-wasm`).
- **Durable storage providers (`collab-provider`):** `MemoryProvider`,
  `FileSystemProvider` (with single-owner `.arca9-provider.lock` advisory
  locking and atomic `BATCH_BEGIN`/`BATCH_COMMIT` framing in `accepted.log`),
  and feature-gated `PostgresProvider` (default-on `postgres` feature, with
  `rustls` TLS `verify-full` / `require` / `prefer` / `disable` modes and
  configurable snapshot retention).
- **Primary server and replay binaries:** `arca9-relay` (`collab-ws`) and
  `arca9-replay` (`collab-debugger`).

#### ARM64 Hardware Acceleration & Multicore Relay Scaling
- **Hardware SHA-256 (`sha2 0.11`):** Runtime-dispatched ARMv8 SHA-256
  (`aarch64_sha2` via `cpufeatures`) with bit-for-bit cross-architecture hash
  identity across `x86_64` Linux, `aarch64` Linux, `aarch64` macOS/iOS,
  `wasm32-unknown-unknown`, and the independent Python golden oracle
  (`1,656/1,656` checks).
- **Apple `apple-a12` LSE codegen (`CArca9FFI.xcframework`):** 3-slice static
  XCFramework (`macos-arm64`, `ios-arm64`, `ios-arm64-simulator` at `minos 26.0`)
  targeting `apple-a12` on `aarch64-apple-ios`, verified via
  `tools/build_apple_xcframework.py --check --check-lse` (`162` LSE atomics, `0`
  LL/SC retry loops in workspace `collab_*` objects).
- **Codec and text fast paths:** Optimized deterministic CBOR encoding/decoding
  and `RText` UTF-8/UTF-16/scalar indexing while preserving frozen canonical
  hashes.
- **Multicore `arca9-relay` & PostgreSQL pooler compatibility:** Single-process
  `--multi-room` hosting (`MultiRoomWebSocketRelay`) with configurable
  `--max-rooms` (default `256`), `--blocking-permits` (default `64`), and
  `--postgres-pool-size` (default `8`). `PostgresProvider` executes all
  parameterized SQL via unnamed extended-protocol `query_typed*` /
  `execute_typed` calls and transaction-scoped `pg_advisory_xact_lock`, making
  it compatible out of the box with direct PostgreSQL, PgBouncer, and
  transaction-mode connection poolers such as Supavisor (port `6543`).
- **ARM64 Linux container image:** Multi-stage `deploy/Dockerfile.relay` with
  non-root `arca9` runtime user, fail-closed `--multi-room --require-auth`
  default, and configurable `RUSTFLAGS` for portable ARM64 (`+outline-atomics`)
  and Graviton/Ampere server fleets.

#### SPEC-013 v1 Agnostic Room Ticket Authentication & Authorization
- **Provider-agnostic JWT Room Tickets:** Compact `EdDSA` (Ed25519) and `HS256`
  verification in `collab-ws` / `arca9-relay` with JSON keyring `kid` rotation
  (`--auth-keyring-file`), environment-variable key loading
  (`--auth-ed25519-pubkey-env`, `--auth-hs256-secret-env`), inline Ed25519
  public keys (`--auth-ed25519-pubkey`), `--auth-issuer`, `--auth-audience`,
  `--auth-clock-skew-secs`, and fail-closed `--require-auth`.
- **Dual WebSocket upgrade carriers:** `Authorization: Bearer <jwt>` +
  `Sec-WebSocket-Protocol: arcanine.v4` for native/server clients, and
  `Sec-WebSocket-Protocol: arcanine.v4, arcanine.ticket.<jwt>` for browsers
  (echoing only `arcanine.v4` on HTTP `101`).
- **Pre-room-materialization tenant isolation & per-frame authorization:**
  Verifies `(document_id, scope_id)` and `read` permission before loading any
  room; enforces `read`, `write`, comment-only `comment`, same-document `seal`,
  and `presence` permissions per frame; proactively evicts active sessions on
  mid-session ticket expiry (`Nack("TokenExpired")` + `Close`).

#### Swift Integrator (`macOS 26.0` / `iOS 26.0`, `swift-tools-version: 6.2`)
- **`Arca9Client` (FFI-free pure Swift):** Foundation + CryptoKit + Observation
  thin client (`ArcaThinClient`, `@Observable @MainActor ArcaThinDocumentStore`,
  `ArcaWireFrame`, `ArcaHostCommandCodec`, `ArcaReadCodec`,
  `ArcaReapplyPlanCodec`, `ArcaRoomTicket`) verified with zero `CArca9FFI` or
  `arca_*` C ABI symbol references.
- **`Arca9SwiftUI` (embedded local-first + 24-block SwiftUI library):** Links
  statically against `CArca9FFI.xcframework` with off-main-thread
  `ArcaEngineExecutor` / `ArcaDocumentActor`, `@MainActor @Observable`
  `ArcaObservableDocument` with per-block `ArcaBlockProjection` isolation,
  AppKit/UIKit `ArcaNativeTextEditor` (all 14 marks, 4 inline atom kinds,
  comment threads, native `UndoManager`), `ArcaRelaySyncSession` with automatic
  catch-up and async `ticketProvider` refresh, and `ArcaDocumentView` +
  extensible `ArcaBlockRendererRegistry` rendering all 24 official blocks plus
  custom `131` blocks.
- **`Arca-9 Utility` (`apps/Arca9Utility`):** Native macOS 26 utility app
  (`Arca-9 Utility.app`, bundle ID `dev.arca9.utility`) featuring the Liquid
  Glass `AppIcon.icon`, deterministic `arca9-replay` cockpit, and live
  two-replica collaborative editor studio built via `./script/build_and_run.sh`.

#### TypeScript & React Integrators (`@arca9/collab`, `@arca9/react`)
- **`@arca9/collab` (`0.1.0-alpha.1`):** Dual-topology TypeScript SDK offering
  embedded WASM local-first sync (`@arca9/collab`, `@arca9/collab/browser`, Web
  Worker clients) and WASM-free thin-client access (`@arca9/collab/client`,
  including `ArcaThinClient`, CBOR/wire/host-command codecs, and the Plate.js
  v53 JSON `<->` Arca-9 bridge).
- **`@arca9/react` (`0.1.0-alpha.1`):** `ArcaReactStore` + hooks (`@arca9/react`),
  WASM-free `ArcaThinReactStore` + hooks (`@arca9/react/client`), and the
  WASM-free 24-block React library (`@arca9/react/blocks`) with
  `<ArcaDocumentView />`, per-block `React.memo` / `useSyncExternalStore`
  isolation, `ArcaBlockRendererRegistry`, `--arca-*` CSS custom property
  theming, and zero-inline-style `unstyled` mode for Tailwind or custom design
  systems.
- **`Arca-9 Web Utility` (`apps/Arca9WebUtility`):** Zero-bundler Node ESM web
  utility showcasing all 24 official blocks, custom `131` blocks, light/dark
  theme switching, live relay sync, and derived PNG favicon (`node
  apps/Arca9WebUtility/server.mjs`).

#### Documentation & Verification
- Complete developer guide in [`docs/getting-started.md`](docs/getting-started.md),
  updated [`README.md`](README.md), [`VISION.md`](VISION.md),
  [`docs/auth-room-tickets.md`](docs/auth-room-tickets.md),
  [`docs/arm64-builds.md`](docs/arm64-builds.md), and [`docs/ci.md`](docs/ci.md).
- Verified across all 6 conformance surfaces (Rust, C ABI, Rust WASM,
  TypeScript, React, SwiftUI) against all 3 conformance suites (`29` F1 digests,
  `54` `block-kernel-v4` items, `49` `catalog-parity-v1` multi-actor families /
  `618` permutations), plus `1,656/1,656` independent Python oracle checks and
  live iOS Simulator execution.

### Known Alpha Limitations

- **WinUI 3 connector:** Planned as an off-critical-path official connector and
  not included in `0.1.0-alpha.1`.
- **React inline text editing:** `<ArcaDocumentView isEditable />` in
  `@arca9/react/blocks` currently edits inline text via `<textarea>` while read
  rendering (`ArcaRichTextView`) renders all 14 official inline marks and all 4
  inline atom kinds. Full native rich-text editing is implemented in
  `Arca9SwiftUI` (`ArcaNativeTextEditor`).
- **TLS termination:** `arca9-relay` speaks plain `ws://` and expects TLS
  (`wss://`) termination at a reverse proxy, load balancer, or ingress
  controller in production.
- **Single-node relay:** `arca9-relay` supports single-room and single-process
  `--multi-room` deployments; distributed multi-node writer leases remain future
  work.
- **Frozen wire & internal identifiers:** To preserve canonical wire and golden
  vector compatibility throughout the `0.1.0-alpha.*` series, the following
  internal tokens intentionally retain their v1/v4 identifiers: WebSocket
  subprotocol `arcanine.v4`, browser ticket subprotocol prefix
  `arcanine.ticket.`, optional JWT header `typ` `"arcanine+jwt"`, C ABI header
  filename `arcanine_ffi.h`, benchmark harnesses (`arcanine-stress`,
  `arcanine-contract-bench`), and relay environment variables
  (`ARCANINE_DATABASE_URL`, `ARCANINE_RELAY_BIN`, `ARCANINE_TEST_DATABASE_URL`,
  and stdout readiness prefix `ARCANINE_RELAY_LISTENING`).
