# SPEC-001: System Architecture

Status: Accepted
Depends on: SPEC-000

## Runtime boundaries

```text
┌───────────────────────────────────────────────────────────────┐
│ Host application                                              │
│ native editor, component renderers, commands, accessibility   │
└──────────────────────────┬────────────────────────────────────┘
                           │ SDK / official connector
┌──────────────────────────▼────────────────────────────────────┐
│ Document Runtime                                              │
│ snapshot | transactions | replication | anchors | patches     │
└──────────────────────────┬────────────────────────────────────┘
                           │ protocol frames
┌──────────────────────────▼────────────────────────────────────┐
│ Sync Relay                                                    │
│ authz | validation | append | ack | fan-out | compaction       │
└──────────────────────────┬────────────────────────────────────┘
                           │ provider interfaces
┌──────────────────────────▼────────────────────────────────────┐
│ Durable / Identity / Blob providers                           │
└───────────────────────────────────────────────────────────────┘
```

Official connectors sit between host applications and the document runtime.
They adapt platform language, threading and rendering conventions to the shared
runtime contract. They MUST NOT own merge behavior, wire semantics, canonical
hashing, anchors, comments or component semantics.

The required official connector families are:

- SwiftUI;
- TypeScript;
- React;
- WinUI 3.

React MUST build on the TypeScript runtime or client surface unless a future brief
explicitly records a different architecture.

### Supported client topologies

Two client topologies are supported over `sync-protocol-frame` v4 (`collab-ws` / `RelayRoom`):

1. **Backend API + thin clients (`sync-protocol-frame` v4 tags `14..=25`):** `ArcaNineClient` (pure Swift on `macOS 26.0 / iOS 26.0`), `@arcanine/collab/client`, and `@arcanine/react/client` connect directly to `RelayRoom` / `collab-ws` without embedding `collab-wasm` or `libcollab_ffi`. The room owns `DocumentRuntime` execution, room-assigned `ActorId`s, isolated per-session undo/redo stacks, canonical `ReadRequest` / `ReadResponse` views, `CommandRequest` / `CommandResponse` commits, `ADR-0026` sealed-document/lineage/reapply-plan frames (`21..=25`), and incremental `PatchPush` fan-out.
2. **Embedded-runtime connectors (`sync-protocol-frame` v4 tags `1..=13` and `21..=25`):** `ArcaNineSwiftUI` (`macOS 26.0 / iOS 26.0`, statically linked against `CArcaNineFFI.xcframework` over Native C ABI v1.2), `@arcanine/collab`, and `@arcanine/react` (consuming `collab-wasm` v1.2) run a local `DocumentRuntime` replica for offline-capable local commits, exchanging changes, automatic delta or snapshot-plus-tail catch-up frames (tags `3, 4, 6, 7`), and sealed-scope lineage/reapply frames (`21..=25`) with `RelayRoom`. WinUI 3 targets the same Native C ABI v1.2 boundary.

## Core modules

```text
runtime/
  identity
  change_graph
  transaction
  primitives
  text
  anchors
  comments
  components
  scopes
  snapshot
  codec
  patches
```

## Threading model

A document instance MUST have a single logical mutation executor. Callers MAY submit commands from any thread, but mutations MUST be serialized. Snapshots MUST be immutable and safe for concurrent readers.

Recommended execution domains:

- UI thread: native input and applying renderer patches.
- Document executor: commands, merge and patch generation.
- I/O executor: persistence and network.
- Background workers: snapshotting, compaction and indexing.

## Data flow

### Local edit

1. Host submits a command batch.
2. Runtime validates it against component schema.
3. Runtime lowers commands into replicated operations.
4. Runtime commits a change and updates local state.
5. Runtime emits patches and an outbound change frame.
6. Relay persists before acknowledging durability.
7. Relay fans out to peers.

### Remote edit

1. Runtime receives a frame.
2. Codec validates envelope and limits.
3. Change graph deduplicates and records dependencies.
4. Ready changes are applied deterministically.
5. Runtime updates anchors and component projections.
6. Runtime emits patches.

## Failure domains

- Renderer failure MUST NOT corrupt durable state.
- Provider outage MUST allow continued local edits within configured storage limits.
- Relay restart MUST recover from durable store without changing document semantics.
- Duplicate and reordered frames MUST be harmless.

## Extension boundaries

The first extension mechanism is declarative component composition from official replicated primitives. Custom replication code is out of scope until deterministic sandboxing is specified.
