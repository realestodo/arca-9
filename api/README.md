# API Notes

The `.idl` files are implementation-neutral API sketches. They do not define
canonical bytes, native ABI layouts, or compatibility versions.

ADR-0012 defines the contract authority model: accepted specifications own
semantics, aligned per-version machine schemas own byte grammar, immutable
goldens pin literal compatibility cases, and Rust is the reference
implementation. A disagreement between those artifacts blocks release; no
artifact silently wins by being edited last.

Canonical bytes live in the CDDL and the literal goldens. Before the first
release each artifact has exactly one current version and the Block Kernel is
the only document model (ADR-0021); these IDLs describe only that contract.

The encoding discipline is deterministic CBOR, described by ADR-0009.
Change bodies, canonical state, snapshots, protocol frames, patch lists,
standalone anchor blobs, and the native ABI have independent version axes;
crate and package versions do not substitute for them.

`schemas/contract-versions.json` is the machine-readable registry for exact
write/read sets, lifecycle, exposure, capabilities, cross-artifact
dependencies, operation/frame tags, and hash domains. The required Rust
conformance suite checks that registry against the CDDL, the literal goldens,
and reference implementation.

Every byte-consuming API uses an explicit bounded canonical-CBOR profile before
materialization. Limit failures preserve the stable limit kind plus `actual`
and `maximum`; allocation reservation failures remain distinct. Already encoded
canonical fragments cross internal cache boundaries only through the opaque
`CanonicalFragment` type, never as unchecked raw bytes.

## Binding rules

Generated or handwritten bindings MUST preserve:

- exact integer widths;
- opaque fixed-width IDs;
- UTF-8 validation;
- owned output buffers across the C ABI;
- structured errors rather than sentinel integers;
- document-executor serialization;
- immutable snapshot handles;
- semantic commands rather than direct causal operations.

Boundary encodings for patch lists, anchor blobs, and transaction handles are
fixed by ADR-0011, while [ADR-0019](../adrs/0019-native-c-abi-v1-contract.md)
(`ABI0`, Amendment 1) freezes the **Native C ABI v1.3** (`native-abi` `1.3`, `79` exports)
contract: exact-width scalar and
fixed-byte types (`ArcaId16`, `ArcaHash32`, `uint64_t` lengths/indices/counts,
`uint32_t` `arca_status_t` inputs/outputs, and `uint8_t` booleans), structured
`ArcaErrorDetail` diagnostics, move-only `ArcaByteBuffer` with opaque
`ArcaBufferOwner` and pointer-based idempotent `*_free`, non-blocking handle
serialization (`ARCA_STATUS_HANDLE_BUSY`), panic poisoning
(`ARCA_STATUS_HANDLE_POISONED`), and `ArcaAbiVersion` / `ArcaAbiCapabilities`
negotiation. Patches and anchors cross both official boundaries as deterministic
CBOR (ADR-0009) so the same frozen golden bytes gate the conformance, C ABI, and
WASM layers. ADR-0012 names the direct patch array `patch-format-v1` and requires
its version beside every result that contains those bytes. `runtime/crates/collab-ffi`
implements `native-abi` `1.3` (`79` exports) with the checked-in C11/C++17
header (`runtime/crates/collab-ffi/include/arcanine_ffi.h`), symbol/layout
manifest (`schemas/native-abi-v1.json`), and C11/C++17 consumer tests.

## Official connectors

The official connector set MUST include SwiftUI, TypeScript, React and WinUI 3.

Connectors are projections over the runtime API. They MUST preserve the same
semantic-command boundary as the base bindings and MUST NOT expose low-level
replicated operations as ordinary application APIs.

Expected connector bases:

- SwiftUI consumes the native C ABI and exposes Swift-native state, command and
  event surfaces.
- TypeScript consumes the WASM binding and exposes typed command, snapshot,
  patch and event APIs.
- React builds on the TypeScript connector and provides hooks and renderer
  adapters without changing runtime behavior.
- WinUI 3 consumes the native C ABI and exposes dispatcher-safe Windows UI
  integration.

Each connector MUST identify which shared conformance vectors it can consume.
Adding a connector package without executable conformance coverage is out of
scope.

Current native base: `runtime/crates/collab-ffi` implements the
[ADR-0019](../adrs/0019-native-c-abi-v1-contract.md) Native C ABI v1.3
(`native-abi` `1.3`, `79` exports) using exact-width scalars, fixed-byte
wrappers, move-only owned buffers, non-blocking per-handle serialization, panic
poisoning, and C11/C++17 consumer verification. `connectors/swiftui` consumes
that ABI via the static `CArcaNineFFI.xcframework` and passes all three shared
conformance vector suites (`29` F1 digests, `54` `block-kernel-v4` items, and
`49` `catalog-parity-v1` families); the WinUI 3 connector remains blocked on a
Windows build/test environment.

Current web base: `runtime/crates/collab-wasm` exposes the WebAssembly binding
using canonical hex IDs, semantic commands, transactions, anchors, incremental
UTF-16 patch streams, table/chart projections, canonical update application,
snapshots and visible text reads. Per [ADR-0020](../adrs/0020-wasm-runtime-and-worker-harness-contract.md)
(`WASM0`), `tools/build_wasm_node_package.sh` emits both `--target nodejs`
(`connectors/typescript/generated/`) and `--target web`
(`connectors/typescript/generated/web/`), and `connectors/typescript` verifies
the generated bindings across Node CJS, browser ESM (`initSync`, streaming
`Response`, and `dist/browser.bundle.mjs`), isolated Web Worker
(`postMessage` / `transferList`), and `ArcaRelaySyncSession` WebSocket sync
environments. `connectors/react` builds on that TypeScript connector with
`ArcaReactStore`, `ArcaProvider`, reactive hooks, renderer helpers (`ArcaText`,
`ArcaCollaborativeEditor`, `ArcaTableView`), and conformance coverage across all
three shared vector suites (`29` F1 digests, `54` `block-kernel-v4` items, and
`49` `catalog-parity-v1` families).

## Public versus diagnostic identity

Public application APIs expose document, component, text, comment and anchor identities.

Actor clocks, operation IDs, atom IDs and dependency graphs SHOULD remain opaque in normal editor APIs. They MAY be exposed through protocol inspectors, history tools and conformance interfaces.

## Async mapping

The core mutation API is logically synchronous on a document executor: a valid local command commits immediately without network acknowledgement.

Bindings MAY represent executor submission as async when thread hopping is required. Network durability and sync acknowledgements use separate async streams and MUST NOT delay local commit.
