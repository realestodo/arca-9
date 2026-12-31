# Continuous Integration

Arca-9's GitHub Actions workflow is `.github/workflows/ci.yml`. It is split
into independent leaves so one failure preserves diagnostics from every other
active boundary. The stable `Required CI` job requires `changes` and `quality`
to succeed and every other leaf to succeed or be skipped by path and tier
gating.

## Execution tiers

The workflow separates routine development checks from full release
verification to control private-repository runner usage (macOS runners bill at
10x minutes on private repositories):

1. **Routine pushes (`main`) and pull requests (Linux-only, path-filtered):**
   - `Detect changed domains` (`changes`) classifies changed files via `git diff`.
   - `Repository quality` (`quality`) always validates the repository index,
     headers, committed-range whitespace, and clean checkout; it runs `rustfmt`,
     Clippy, the golden oracle, component manifest checks, and release-export
     tests whenever runtime, ABI, schema, conformance, tool, or workflow files
     change.
   - `Rust` runs a single cached `ubuntu-24.04` + `stable` leg when runtime
     files change.
   - `TypeScript and React connectors` (including `wasm-opt` release WASM build
     and JS tarball packing) runs when connector, web-utility, runtime, schema,
     conformance, or WASM build files change.
   - `PostgreSQL provider integration` runs when `collab-provider`,
     `collab-relay`, `collab-debugger`, or workspace Cargo files change.
   - `Dependency security and license audit` runs when Cargo or npm lockfiles
     or `runtime/deny.toml` change.
   - Documentation, brief, and native app edits execute only
     `changes`, lightweight `quality`, and `Required CI`.
   - Automatic pushes and pull requests invoke zero macOS runners.
2. **Release tags (`v*`) and manual `workflow_dispatch`:**
   - Any `v*` tag or `workflow_dispatch` with `full_matrix: true` runs the
     complete verification matrix: all 6 Rust legs (`ubuntu-24.04`,
     `ubuntu-24.04-arm`, `macos-15` x `stable`, `1.95.0`), `Cross-architecture
     identity`, `WebAssembly MSRV 1.95.0`, `TypeScript and React connectors`,
     `SwiftUI connector and cross-connector conformance` (`macos-26` + iOS
     Simulator + 6-surface conformance), `PostgreSQL provider integration`,
     `Dependency security and license audit`, and advisory `x86_64 macOS
     (Rosetta 2)`.
   - `workflow_dispatch` with `run_swiftui: true` and `full_matrix: false` runs
     `changes`, lightweight `quality`, `SwiftUI connector and cross-connector
     conformance`, and `Required CI`.
   - `workflow_dispatch` with both inputs `false` runs the complete Linux CI
     tier (`quality`, `rust` stable on `ubuntu-24.04`, `connectors`, `postgres`,
     and `security-audit`).

## Workflow jobs

| Job | Trigger | Contract |
|---|---|---|
| Detect changed domains | Always | Classifies changed paths and selects the execution tier and Rust matrix JSON for downstream jobs |
| Repository quality | Always (Rust/oracle steps on runtime changes) | Repository validation (`tools/validate_repo.py`, including `tools/generate_native_abi.py --check` verifying the `87`-symbol, `17`-struct `native-abi` `1.3` contract and byte-identical mirrored files such as the SwiftUI connector's copy of `arcanine_ffi.h`), committed-range whitespace checking, and a clean checkout; plus stable Rust formatting, Clippy, the independent golden oracle `tools/oracle/verify.py`, offline component registry validation, and `tools/test_release_export.py` when runtime/schema/tool files change |
| Dependency security and license audit | Lockfile/`deny.toml` changes, `v*` tags, or manual dispatch | `cargo-deny` license/ban/source check, `cargo-audit` advisory check, and `npm audit --audit-level=high` for `@arca9/collab` and `@arca9/react` using cached audit binaries |
| Rust matrix | Runtime changes (1 cached Ubuntu `stable` leg); full 6-leg matrix on `v*` tags or `full_matrix=true` | Locked workspace tests and doctests; on full runs spans Rust `1.95.0` and `stable` across Ubuntu 24.04 (`x86_64`), Ubuntu 24.04 ARM (`aarch64`), and macOS 15 (`aarch64`) and captures live build/verification identity records (`canonical-hashes.txt` and `runner-build-identity.txt`) |
| Cross-architecture identity | `v*` tags or `full_matrix=true` | Downloads every Rust leg's identity artifact, verifies non-empty per-runner `runner-build-identity.txt` records, and fails on any byte difference in `canonical-hashes.txt` across the three architectures and two toolchains |
| x86_64 macOS (advisory) | `v*` tags or `full_matrix=true` | Workspace tests built for `x86_64-apple-darwin` and executed under Rosetta 2 on `macos-15`; advisory check excluded from `Required CI` |
| WebAssembly MSRV 1.95.0 | `v*` tags or `full_matrix=true` | Locked `collab-wasm` release build with `wasm-opt` for `wasm32-unknown-unknown` on pinned Rust `1.95.0` (`stable` WASM with `wasm-opt` is built and verified inside `connectors`) |
| TypeScript and React connectors | JS/runtime/WASM changes, `v*` tags, or manual dispatch | Node.js 24, lockfile installs for `@arca9/collab` and `@arca9/react`, cached `wasm-bindgen` CLI matching `runtime/Cargo.lock`, `wasm-opt` release WASM build, locked `arca9-relay` build exported as `ARCANINE_RELAY_BIN`, dual generated `wasm-bindgen` targets (`--target nodejs` and `--target web`), Node/browser-ESM/Web-Worker tests in `connectors/typescript`, DOM-backed React + 24-block library tests in `connectors/react`, packed tarball install verification, and the `apps/Arca9WebUtility` suite |
| SwiftUI connector and cross-connector conformance | `v*` tags or manual dispatch (`full_matrix=true` or `run_swiftui=true`) | `macos-26` with Xcode 26 / macOS 26 / iOS 26 SDKs for `swift-tools-version: 6.2`, Apple Rust targets (`aarch64-apple-ios`, `aarch64-apple-ios-sim`), a verified 3-slice static `CArca9FFI.xcframework` built and checked via `python3 tools/build_apple_xcframework.py` and `--check --check-lse` (`macos-arm64`, `ios-arm64`, and `ios-arm64-simulator` slices, verifying all `.o` archive members at `minos <= 26.0`, every `collab_*` workspace `.o` member at exact `minos 26.0`, and ARMv8.1 LSE atomics across all 3 `arm64` slices), locked `arca9-relay`, `Arca9ClientTests` with `nm -u` verifying zero `arca_` C ABI symbols in `Arca9Client`, full `swift test` for `connectors/swiftui` and `apps/Arca9Utility`, live iOS Simulator execution via `xcodebuild test -scheme Arca9SwiftUI-Package`, `tools/run_conformance_vectors.py` across all 6 surfaces covering `29` F1 digests, `54` `block-kernel-v4` items, and `51` `catalog-parity-v1` families (`648` permutations), and live Node/Swift presence interop via `tools/test_presence_interop.mjs` |
| PostgreSQL provider integration | Provider/relay/debugger/Cargo changes, `v*` tags, or manual dispatch | Fresh PostgreSQL 17 service (`?sslmode=disable` for the disposable unencrypted loopback container), explicit provider and relay database tests, and an `arca9-replay` run verifying the PostgreSQL execution path |

Every Rust job resolves `cargo`, `rustc`, and `rustdoc` from the selected rustup
toolchain explicitly. This prevents a host-provided compiler or documentation
tool from being mixed into an MSRV result.

The WebAssembly builder (`tools/build_wasm_node_package.sh`) applies the same
rule through `RUST_TOOLCHAIN`: one rustup toolchain supplies Cargo, Rustc,
Rustdoc, and the wasm32 target, and emits both `--target nodejs`
(`connectors/typescript/generated/`) and `--target web`
(`connectors/typescript/generated/web/`).

The PostgreSQL leaf is positive-evidence based. The existing database tests are
allowed to skip when `ARCANINE_TEST_DATABASE_URL` is absent for normal local
development, so CI sets a literal disposable service URL, runs the tests by
their exact names, requires positive one-test pass evidence for both, and
requires the replay to print `postgres provider hash:`. This leaf proves the
current PostgreSQL integration path; it does not claim the
full crash, disconnection, concurrency, retry, and tenant-isolation suite still
required by `tests/conformance/provider.md`.

## Failure evidence and caching

Each leaf writes command output outside the checkout under `/tmp/ci-artifacts/`
with shell pipeline failure propagation enabled. Failed jobs upload those logs
for 14 days, while full-matrix `identity-*` artifacts stay retained for 30 days.
The PostgreSQL leaf also captures its service-container log. Workflow
permissions are read-only, checkout credentials are unpersisted, action
revisions are pinned to immutable 40-character commit hashes, Cargo/npm/CLI tool
caches are restored via pinned `actions/cache`, and superseded runs on any ref
(including `main` and pull requests) are automatically cancelled via
`concurrency.cancel-in-progress: true`.

The formal H1-H11 performance campaigns do not run inside ordinary CI or on the
owner's interactive machine. They require a campaign-specific resource manifest,
fresh owner approval, and an explicitly approved disposable runner under the
fresh-release, cooldown, power-state, checkpoint, and no-concurrent-work protocol
in `docs/performance.md`. The runner's compute and storage must be separate from
the interactive workstation; replacing it with unapproved shared-runner timings
would produce misleading release evidence.

## Local equivalents

Run the normal repository gates from the repository root:

```bash
cargo fmt --manifest-path runtime/Cargo.toml --all --check
cargo test --manifest-path runtime/Cargo.toml --locked --workspace
cargo clippy --manifest-path runtime/Cargo.toml --locked --workspace --all-targets -- -D warnings
python3 tools/validate_repo.py
python3 tools/generate_native_abi.py --check
python3 tools/oracle/verify.py
python3 tools/test_release_export.py
git diff --check
```

In an exported release tree (created with `tools/export_release.py` per
`schemas/release-export-manifest.json`), `AGENTS.md` and the private
agent/brief paths are excluded and CI runs
`python3 tools/validate_repo.py --release-tree` instead.

`tools/oracle/verify.py` needs no installed packages. It exits non-zero on any
failed item, any vector file that is neither verified nor listed as deferred
(the directory is walked recursively), any family whose item count differs from
its pinned count, any grammar tag table that differs from
`schemas/contract-versions.json`, any hash domain that no verified item
exercises, and any mutation the family's own check does not detect (every item
of each byte-level family is mutated: pinned bytes at a deterministic spread of
offsets, hash fields at every nibble, and rejection expectations relabelled).
Its report separates golden items, abstract items, shape checks, self-probes,
and fuzz seeds, and lists the deferred and superseded items with their owning
sub-slice. `--json <path>` writes the same report as JSON evidence.

Run the connector gates and cross-language conformance vector runner (`F1`)
after installing the `wasm-bindgen` CLI version shown in `runtime/Cargo.lock`.
The live relay tests need a built `arca9-relay`, and the SwiftUI package
consumes the static 3-slice `connectors/swiftui/build/CArca9FFI.xcframework`
built by `tools/build_apple_xcframework.py` (no `dlopen` loader or
`ARCANINE_FFI_LIB_PATH` env var; see [`docs/arm64-builds.md`](arm64-builds.md)
for the `apple-a12` iOS/iPadOS 26 target floor, `--release` shipping builds,
and Linux ARM64 server `RUSTFLAGS`):

```bash
python3 tools/build_apple_xcframework.py
python3 tools/build_apple_xcframework.py --check --check-lse
cargo build --manifest-path runtime/Cargo.toml --locked -p collab-ws --bin arca9-relay
export ARCANINE_RELAY_BIN="$PWD/runtime/target/debug/arca9-relay"
swift test --package-path connectors/swiftui --filter Arca9ClientTests
npm ci --prefix connectors/typescript
npm ci --prefix connectors/react
npm test --prefix connectors/typescript
npm test --prefix connectors/react
node --test apps/Arca9WebUtility/demo.test.mjs
swift test --package-path connectors/swiftui
swift test --package-path apps/Arca9Utility
(cd connectors/swiftui && xcodebuild test -scheme Arca9SwiftUI-Package -destination "platform=iOS Simulator,name=iPhone 18 Pro" -quiet)
python3 tools/run_conformance_vectors.py
node --test tools/test_presence_interop.mjs
```

The last command uses the built Swift tests and TypeScript distribution.
It starts a loopback memory relay, checks that Node and Swift share a Unicode
selection, edits the text before that range and verifies explicit departure.
It provides the URL for the otherwise opt-in Swift interop test.

The CI workflow resolves an available iPhone simulator UDID dynamically via
`xcrun simctl list devices available --json` and falls back to
`xcodebuild build-for-testing -scheme Arca9SwiftUI-Package -destination 'generic/platform=iOS Simulator'`
only when no simulator runtime is installed. `tools/run_conformance_vectors.py`
verifies all three vector suites (`29` F1 digests, `54` `block-kernel-v4` items,
and `51` `catalog-parity-v1` multi-actor families / `648` permutations) across
all six surfaces.

The SwiftUI SPEC-005 section 17 editor benchmark stays skipped unless
`ARCANINE_RUN_F3_EDITOR_BENCH=1` is set after an approved resource manifest.

A library and a header of two ABI or layout generations fail on first use
instead of corrupting memory (ADR-0019 section 6): the Swift connector verifies
both `arca_abi_check_version(1, 3)` and `arca_abi_layout` against the compiled
header on first use, and the TypeScript connector compares the `abiLayout()`
record of the generated WebAssembly package with the expected WASM ABI
`1.2` layout. Both errors name the two versions/layouts and say how to rebuild
(`python3 tools/build_apple_xcframework.py`, `npm run build:wasm`); after a
header layout change, delete the ignored `.build` directories of
`connectors/swiftui` and `apps/Arca9Utility` if a stale Clang module cache
still holds the old header.

To execute PostgreSQL locally, point `ARCANINE_TEST_DATABASE_URL` at an isolated
database where the configured user can create tables and indexes, then run the
provider test, relay test, and one `arca9-replay` process serially as encoded
by the workflow.

## MSRV policy

The default workspace MSRV is Rust `1.89` (driven by `std::fs::File::try_lock`
in `collab-provider`). The optional `yjs-bench` feature in `collab-debugger`
pulls in `yrs` (which requires Rust `1.95+` for match-arm `if let` guards) and
is excluded from default workspace builds. `cddl-cat`, a `collab-conformance`
dev-dependency, declares Rust `1.81` and stays below the workspace floor by
design. Routine CI tests the workspace on current `stable`, while `v*` release
tags and `workflow_dispatch` with `full_matrix=true` test both pinned Rust
`1.95.0` and current `stable`.

## Offline component contract gate

The quality job also validates the Block Kernel component registry with pinned
Draft 2020-12 tooling in an isolated Python environment. The registry is the
single file `schemas/component-registry-official.json` (ADR-0022 rule R-a). The
validator checks the grammar of every official definition, the per-profile shape
of rule R-f step 8 for the three state profiles, the exact key set, and the
references that must stay inside the set. The retained-definition check against a
Git baseline is suspended by ADR-0021 decision 7, so the validator takes no
baseline argument. It also rejects a retired epoch-1 registry file, component
examples that were not folded into the registry, and a registry epoch in the
catalog. Raw source checksums are file-integrity pins, not kernel hashes. The
SHA-256 of the official file is pinned in `schemas/contract-versions.json`, and
the Rust build fails on a mismatch.

Local equivalent (no Rust build or network service is required after installing
the tooling dependencies):

```bash
python3 -m venv /tmp/arca9-component-validation
/tmp/arca9-component-validation/bin/python -m pip install -r tools/requirements-validation.txt
/tmp/arca9-component-validation/bin/python tools/validate_component_manifests.py
/tmp/arca9-component-validation/bin/python tools/test_component_manifests.py
```

The validator reports that the retained-definition check is suspended. The gate
proves offline contract consistency only, not K1 runtime support or executable
migrations.

The retired epoch-1 seed file and the registry epoch are gone (ADR-0022 decision 6).
Rust builds the official registry from `schemas/component-registry-official.json`
alone, and the build reads no catalog input for it. Native conformance
consumes the frozen state, snapshot-blob and registry hashes, frame bytes and
typed rejections of the single current contract (ADR-0021). The native C ABI,
the WebAssembly binding and every connector open only that contract.
