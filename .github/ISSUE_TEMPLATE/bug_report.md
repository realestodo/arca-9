---
name: Bug report
about: Report a correctness, crash, convergence, or packaging bug in Arca-9
title: "[bug]: "
labels: bug
---

## Summary

Describe the bug clearly and concisely.

## Affected Component

- [ ] Rust core (`collab-codec`, `collab-types`, `collab-history`, `collab-text`, `collab-snapshot`, `collab-runtime`)
- [ ] Storage provider (`MemoryProvider`, `FileSystemProvider`, `PostgresProvider`)
- [ ] Relay / WebSocket (`collab-relay`, `collab-ws`, `arca9-relay`)
- [ ] FFI / WASM (`collab-ffi`, `collab-wasm`)
- [ ] TypeScript / React (`@arca9/collab`, `@arca9/react`)
- [ ] SwiftUI / Swift (`Arca9SwiftUI`, `Arca9Client`)
- [ ] Tooling / Docs / Packaging

## Reproduction Steps

1. ...
2. ...
3. ...

## Expected Behavior

What should happen (cite the relevant `SPEC-*` or `ADR-*` if applicable).

## Actual Behavior

Include error messages, panics, mismatched hashes, or failing test output.

## Environment

- Arca-9 version / commit:
- OS & architecture:
- Rust / Node / Swift version:
