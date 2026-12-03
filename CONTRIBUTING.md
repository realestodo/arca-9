# Contributing to Arca-9

Thank you for your interest in contributing to **Arca-9**.

## Architecture Principles

Before making changes, read [`README.md`](README.md), [`VISION.md`](VISION.md), and the relevant specification under [`specs/`](specs/) and decision record under [`adrs/`](adrs/). Key invariants:

- **Single canonical contract (`ADR-0021`):** deterministic CBOR, domain-separated SHA-256 hashing, and conformance vectors are part of the wire contract, not implementation details.
- **Provider isolation (`SPEC-009`):** storage providers persist opaque canonical changes, snapshots, and lineage records; they never interpret text/component operations or decode snapshot CBOR.
- **Engine isolation:** `collab-text` must not depend on networking, database drivers, or UI frameworks.
- **Thin-client purity:** `Arca9Client` remains free of SwiftUI/AppKit/UIKit/C FFI, and `@arca9/collab/client`, `@arca9/react/client`, and `@arca9/react/blocks` remain free of WASM and `node:*` imports.
- **No placeholders or silent workarounds:** report missing requirements or incompatibilities rather than adding fake compatibility layers.

## Development Workflow

1. Write code, documentation, comments, test names, and commit messages in English.
2. Add a reproducing test for any bugfix or new invariant before implementing the fix.
3. Run the verification suite locally before opening a pull request:

```bash
# Rust workspace formatting, linting, and tests
cargo fmt --manifest-path runtime/Cargo.toml --all --check
cargo clippy --manifest-path runtime/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo test --manifest-path runtime/Cargo.toml --locked --workspace

# Repository, schema, index, and oracle verification
python3 tools/validate_repo.py
python3 tools/oracle/verify.py

# Connectors (Node.js >= 22)
(cd connectors/typescript && npm test)
(cd connectors/react && npm test)
```

If you add, delete, or rename tracked files, update `FILE_INDEX.txt`:

```bash
python3 tools/validate_repo.py --update-index
```

If you modify `runtime/crates/collab-ffi` or any Rust core crate linked into the Apple XCFramework on macOS, rebuild and verify the XCFramework:

```bash
python3 tools/build_apple_xcframework.py --check --check-lse
swift test --package-path connectors/swiftui
```

See [`docs/ci.md`](docs/ci.md) for the complete list of CI gates.

## Pull Requests

- Keep pull requests focused and atomic.
- Explain **why** the change is needed and cite the relevant `SPEC-*` / `ADR-*` when touching protocol or runtime semantics.
- Confirm all applicable validation commands passed in your PR description.

## Code of Conduct

Participation in this project is governed by our [Code of Conduct](CODE_OF_CONDUCT.md).

## License

By contributing to Arca-9, you agree that your contributions will be licensed under the [MIT License](LICENSE).
