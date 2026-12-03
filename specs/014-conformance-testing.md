# SPEC-014: Conformance and Testing

Status: Accepted
Depends on: all runtime specs

## Test layers

### Abstract semantic vectors

Before binary encoding exists, reviewable JSON vectors freeze command-level behavior. Initial files:

- `tests/conformance/vectors/replication-v1-cases.json`
- `tests/conformance/vectors/text-v1-cases.json`

These MUST be translated into runtime commands and executed under every listed delivery order.

### Binary golden vectors

Each stable primitive and protocol feature has immutable byte fixtures containing:

- starting snapshots;
- commands;
- generated canonical changes;
- delivery permutations;
- expected canonical hashes;
- expected visible state;
- expected anchor resolutions;
- expected patches where patch shape is normative.

Expected bytes and hashes MUST NOT be regenerated automatically during ordinary tests.

### Property testing

Randomized tests generate concurrent sessions and arbitrary delivery orders. Required invariant:

```text
same accepted change set => same canonical state
```

Additional RText properties:

- accepted insert runs are present exactly once;
- deleted atoms are not visible;
- concurrent run payloads remain contiguous unless a causal edit targets their interior;
- anchor resolution is equal across replicas;
- physical segment coalescing does not alter canonical state.

### Intention tests

Convergence alone is insufficient. Tests MUST cover:

- non-interleaved concurrent words;
- mark boundary behavior;
- delete/insert edge cases;
- comment survival;
- concurrent list and component moves once their algorithms are accepted;
- delete versus update policies;
- undo preserving remote work.

Cross-container text split/merge MUST NOT be marked conforming until its separate specification is accepted.

### Provider tests

See `tests/conformance/provider.md`.

### Binding tests

Rust, C ABI and WASM bindings MUST consume the same vectors. Canonical change bytes, state bytes and hashes MUST match where specified.

Current binding coverage: `runtime/crates/collab-ffi` implements the
[ADR-0019](../adrs/0019-native-c-abi-v1-contract.md) Native C ABI v1 (`1.2`,
`58` exports, `13` structs) contract and verifies it through Rust
layout/concurrency/poisoning suites plus real C11 and C++17 consumer binaries
compiled under AddressSanitizer and UndefinedBehaviorSanitizer.
`runtime/crates/collab-wasm` and `connectors/typescript` implement the
[ADR-0020](../adrs/0020-wasm-runtime-and-worker-harness-contract.md) WebAssembly
execution contract (v1.2 parity), generating both `--target nodejs` (CommonJS)
and `--target web` (browser and Web Worker ES module) packages and testing them
across Node main-thread, browser ESM (`initSync` and HTTP streaming `Response`
`WebAssembly.instantiateStreaming`), and isolated Web Worker (`postMessage` +
zero-copy `ArrayBuffer` `transferList` plus browser-clean
`ArcaBrowserWorkerClient`) harnesses. `connectors/react` executes DOM-backed
React tests over both thin and embedded TypeScript/WASM topologies, and
`connectors/swiftui` verifies both FFI-free `ArcaNineClient` and statically
linked `ArcaNineSwiftUI` (`CArcaNineFFI.xcframework`, `macOS 26.0 / iOS 26.0`).
`python3 tools/run_conformance_vectors.py` drives all three vector suites — the
`29` F1 digests (`connector-digests-v1.json`), all `54` `block-kernel-v4` items
(`block-kernel-v4-goldens.json`), and all `49` `catalog-parity-v1` multi-actor
families (`618` `N!` delivery permutations in `catalog-parity-v1-goldens.json`)
— across all six surfaces (`collab-conformance`, `collab-ffi` + C11/C++17
consumer, `collab-wasm`, `connectors/typescript`, `connectors/react`, and
`connectors/swiftui`), asserting bit-for-bit equality of visible text, UTF-16
patch projections, anchor resolutions, canonical reads, and `KernelStateHash`
digests alongside the independent Python oracle (`tools/oracle/verify.py`).

### Crash tests

Failure injection points:

- before append;
- after append before acknowledgement;
- during fan-out;
- during snapshot write;
- after snapshot write before CAS;
- during compaction;
- during relay restart;
- after actor counter reservation but before local commit.

SPEC-016 additionally requires the authoring boundary to inject failure before
counter reservation and after live local installation. The matrix proves that
rejected work consumes no counter, reserved work replays exactly after restart,
and already-installed work replays idempotently.

### Headless stress harness

`arcanine-stress` is a deterministic performance and validation harness over
the Rust reference implementation. It MUST drive the same runtime, snapshot,
relay and provider APIs used by production paths; it MUST NOT reimplement merge
semantics or generate decorative benchmark output disconnected from validated
state.

The minimum stress scenarios are:

- text: multiple actors committing many insertions, followed by visible text and
  final state hash validation;
- snapshot: large document snapshot encode/decode/hash round-trip validation;
- relay: canonical changes submitted through `RelayRoom` backed by the memory
  provider, followed by durable fan-out convergence validation.

Stress output SHOULD include total changes or operations, elapsed milliseconds,
operations per second, commit/apply latency p50/p95/p99, snapshot bytes and the
final canonical state hash. Seeded runs must be reproducible so regressions can
be compared across machines and build profiles.

### Contract benchmark harness

`arcanine-contract-bench` is a separate deterministic benchmark for measuring
the cost of runtime contracts that are outside a raw text CRDT comparison. It
MUST NOT replace the `arcanine-stress` text baseline. It SHOULD exercise mixed
semantic commands, transaction rollback, comment anchor movement,
dataset/table/chart projection updates, canonical snapshot restore, and replay
convergence across multiple delivery orders.

Contract benchmark output SHOULD include committed semantic operations, remote
apply deliveries, accepted and pending changes, rejected rollback probes,
replay permutation count and latency, snapshot bytes, projection sizes, moved
comment ranges, and the final canonical state hash.

## Fuzzing inputs

- malformed or non-canonical CBOR;
- oversized counts;
- invalid UTF-8;
- cyclic dependencies;
- duplicate actor clocks;
- actor sequence gaps;
- origins absent from causal prepare versions;
- overlapping or out-of-range atom intervals;
- invalid component schemas;
- compressed bombs;
- deep component nesting;
- anchors into compacted ranges;
- actor forks discovered after provisional application.

Until a libFuzzer toolchain is part of required CI, raw adversarial seeds MUST
also run under ordinary stable-Rust tests. Reviewable tracked seeds use hex and
are materialized into raw bytes before execution; fuzz targets must mutate the
raw bytes, not the ASCII hex representation. The codec seed runner asserts that
decoding never panics and that successful canonical decoding re-encodes
byte-identically. Separate artifact-level regressions MUST prove that failed
change, snapshot, provider, runtime, and relay admission leaves durable and
in-memory state unchanged.

## Release gate

No primitive is stable until it has:

- normative merge semantics;
- abstract semantic vectors;
- binary golden vectors;
- property tests;
- canonical serialization;
- snapshot and compaction tests;
- at least one independent binding consuming the reference vectors.

## D1 causal dataset matrix

The independent batch oracle materializes datasets, causal cell candidates,
TableView, and ChartView without calling the production register reducer. It
exhausts 6 permutations for the three-change base/concurrent shape, 24 for the
four-change non-transitive causal/concurrent shape, and 120 for the five-change
causal merge/write shape. It also runs 100 deterministic seed-42 traces of 32
concurrent writes. Every runtime delivery order MUST match the oracle candidate
set, visible projections, and canonical state hash.

Snapshot tests cover full replay versus a snapshot plus an offline tail,
dependency reuse, exact 256/257 direct dependency bounds, exact 64 MiB/64
MiB-plus-one snapshot bounds, global operation identity reuse, and
metadata/wrapper/nested epoch mismatch.

## Block Kernel contract gates

K0's offline catalog gate validates the exact manifest schemas, source-file
checksums, exact field/ownership/anchor/capability contracts, command bindings,
exact type/version reference and slot targets, append-only history, frozen
format-schema retention, resource ceilings and explicit migration declarations.
Embedded schema references are rejected, including local fragments. It uses the
standard Draft 2020-12 validator plus domain checks and negative cases; it does
not prove runtime behavior.

K1 must add abstract/binary vectors for the exact disjoint partition of resources
between explicit root bindings and component field bindings, legal scope-root
text adoption, invalid/strong-local references, truthful capability results,
registry-valid renderer-unknown round-trips and unregistered schema rejection.
K2 adds literal golden vectors (`block-kernel-v4-goldens.json`) and exhaustive
delivery permutation and cycle-resolution oracles for `RMoveList` and `RTree` attach,
move, detach, tombstone-wins and restore semantics across root and named
component slots, plus compaction/tail replay and session recovery parity.
Executable component schema migration needs separate concurrent-edit, atomicity
and resource proofs before any edge is advertised as available.

Every binary golden pins the single current contract (ADR-0021): change-body 2,
canonical-state 4, snapshot-blob 4, sync-protocol-frame 4 and text-anchor 1,
with the Block Kernel as the only document model. No golden exists only to
prove a transition or a removed format, and a pre-release contract change
regenerates the affected goldens and verifies them independently of the Rust
implementation.
