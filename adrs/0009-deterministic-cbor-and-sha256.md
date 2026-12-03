# ADR-0009: Deterministic CBOR and SHA-256 Domain-Separated IDs

Status: Accepted
Date: 2026-06-25

## Context

Change IDs, golden vectors and state hashes must agree across Rust, C, Swift, Kotlin, JavaScript and future bindings. A schema-driven format should be compact, evolvable and independently implementable.

## Decision

Use a constrained deterministic CBOR profile based on RFC 8949 Section 4.2 and describe structures in CDDL.

The profile requires:

- definite-length arrays, maps, byte strings and text strings;
- shortest integer encodings;
- deterministic map-key ordering by encoded key bytes;
- no floating-point values in core or hashed component state;
- no duplicate map keys;
- valid UTF-8 text strings;
- rejection of non-canonical equivalents.

Use SHA-256 with explicit ASCII domain separators for change and canonical-state identifiers.

## Consequences

- One logical change has one accepted byte representation.
- Providers can treat payloads as opaque bytes.
- Component decimals require integer coefficient/scale or another canonical representation.
- Encoders and decoders need strict canonical validation, not permissive round-tripping.
- JSON remains available for manifests and debugging, but is not the hashed wire representation.

## Reference

RFC 8949: https://www.rfc-editor.org/rfc/rfc8949
