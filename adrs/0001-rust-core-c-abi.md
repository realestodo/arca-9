# ADR-0001: Rust Core with C ABI and WASM

Status: Accepted

Amended in part by: ADR-0019 (Native C ABI v1.2, 58 exports, 13 structs) and ADR-0020 (WebAssembly dual-target and Worker runtime contract, v1.2 parity).

## Decision

Implement the collaboration runtime in Rust. Expose native bindings through a minimal C-compatible ABI and web bindings through WebAssembly.

## Rationale

- deterministic ownership and memory safety;
- one shared implementation of replication semantics;
- practical native and web portability;
- suitable tooling for fuzzing and binary codecs.

## Consequences

Platform-specific renderers remain native. The ABI must avoid exposing Rust layouts or borrowed internal memory.
