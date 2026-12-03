# Vision

## Problem

Modern collaborative editors often combine a browser rendering stack, a general-purpose realtime service and a JSON-shaped document model. That combination is convenient, but can make native interaction, large documents, offline work, comments, tables and extensibility feel heavier than necessary.

## Product

Build **Arca-9**, a native-first collaborative document backoffice engine supporting two client deployment topologies over one canonical protocol:

- **Rust backend + thin clients:** `arca9-relay` hosts `DocumentRuntime` rooms over durable providers (`memory`, `filesystem`, `postgres`) and exposes the `sync-protocol-frame` v4 command/read/patch/undo and sealed-lineage API (tags `14..=25`, including `ADR-0026` sealed documents and clean-genesis successors) to WASM-free TypeScript/React (`@arca9/collab/client`, `@arca9/react/client`, `@arca9/react/blocks`) and pure-Swift (`Arca9Client` for `macOS 26.0 / iOS 26.0`) clients.
- **Local-first embedded runtime bindings:** `collab-ffi` (Native C ABI v1.2, static 3-slice `CArca9FFI.xcframework`) and `collab-wasm` provide instant local commit, offline authoring, and delta or snapshot-plus-tail catch-up plus sealed-scope lineage/reapply continuation over `sync-protocol-frame` v4 (tags `1..=13` and `21..=25`) for `Arca9SwiftUI` (`macOS 26.0 / iOS 26.0`), `@arca9/collab`, and `@arca9/react`.
- A collaboration algorithm owned by the project.
- Stable text anchors and first-class replicated comments.
- A content-addressed 24-definition Plate-parity component catalog plus manifest-only app-defined block types (operation `131`) across generic, dataset, and derived-view state profiles.
- A provider SDK that connects storage and identity in a few steps.
- A binary, versioned and language-neutral protocol.
- Native renderers rather than a mandatory WebView.
- Official connectors for SwiftUI, TypeScript, React and WinUI 3 (planned).

## Goals

1. Own the document semantics and wire protocol.
2. Make persistence and identity provider-agnostic.
3. Optimize text as a specialized primitive.
4. Allow components to compose safe replicated primitives.
5. Keep durable, derived, personal and ephemeral state separate.
6. Support offline edits and arbitrary delivery order.
7. Make behavior testable through deterministic conformance vectors.
8. Treat humans and AI agents as attributable actors in the same transaction model.

## Non-goals for the first implementation

- A generic distributed database.
- Arbitrary user-defined replication algorithms.
- Pixel-identical rendering across platforms.
- Rich spreadsheet formulas and dependency graphs.
- A complete plugin marketplace.
- Simultaneous production clients for every operating system.
- Reimplementation of TLS, database drivers or platform text layout.

## Product layers

```text
Editor Surface
  Native text input, layout, accessibility, virtualization, 24-block libraries (Arca9SwiftUI / @arca9/react/blocks)

Official Connectors
  Thin clients (Arca9Client, @arca9/collab/client, @arca9/react/client)
  Embedded runtime connectors (Arca9SwiftUI, @arca9/collab, @arca9/react, WinUI 3 planned)

Embedded Bindings (optional for thin clients)
  Native C ABI v1.2 (collab-ffi / CArca9FFI.xcframework), WebAssembly (collab-wasm)

Sync Protocol (sync-protocol-frame v4)
  Replica sync, catch-up & sealed-scope lineage (tags 1..=13, 21..=25), thin-client command/read/patch/undo & lineage API (tags 14..=25)

Collaboration Backend & Runtime (arca9-relay / DocumentRuntime)
  Change graph, replicated primitives, text, 24-definition component catalog, transactions, per-session undo

Provider Kit
  Durable store (memory, filesystem, PostgreSQL with rustls TLS), provider-agnostic SPEC-013 JWT identity, blob storage
```
