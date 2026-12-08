#!/usr/bin/env python3
"""Cross-language conformance vector runner entry gate (F1 + RM6 + RM8).

Drives the abstract text vectors (`tests/conformance/vectors/text-v1-cases.json`),
abstract replication vectors (`tests/conformance/vectors/replication-v1-cases.json`),
binary goldens (`tests/conformance/vectors/binary-v1-goldens.json`), all 54 items
of `tests/conformance/vectors/block-kernel-v4-goldens.json` (16 snapshot cases,
22 snapshot rejections, 7 changes, and 9 sync frames), and all multi-actor
families and their delivery permutations from
`tests/conformance/vectors/catalog-parity-v1-goldens.json` sequentially across all 6 surfaces:
  1. Rust reference (`collab-conformance`)
  2. Native C ABI (`collab-ffi` + C11/C++17 consumer)
  3. Rust WASM bindings (`collab-wasm`)
  4. WASM / TypeScript (`connectors/typescript`: Node CJS, Browser ESM, Web Worker)
  5. React (`connectors/react`: `ArcaReactStore`)
  6. SwiftUI (`connectors/swiftui`, when present on macOS)

Asserts that every surface emits the exact same 29-vector `ConnectorVectorDigest`
manifest (`id`, `kind`, `visibleText`, `stateHashHex`), that each surface equals
the frozen pin `tests/conformance/vectors/connector-digests-v1.json` by value, and
that every surface verifies `tests/conformance/vectors/block-kernel-v4-goldens.json`
and `tests/conformance/vectors/catalog-parity-v1-goldens.json`.
The pins are read here and never written.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

DIGEST_PREFIX = "ARCANINE_CONNECTOR_DIGESTS_JSON="
EXPECTED_VECTOR_COUNT = 29
PIN_RELATIVE_PATH = Path("tests/conformance/vectors/connector-digests-v1.json")
PIN_FIELDS = {"id", "kind", "visibleText", "stateHashHex"}


def load_pin(root: Path) -> list[dict[str, Any]]:
    """Read the frozen connector digest pin and validate its shape."""

    pin_path = root / PIN_RELATIVE_PATH
    try:
        pin = json.loads(pin_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise SystemExit(f"[FAIL] cannot read connector digest pin {PIN_RELATIVE_PATH}: {exc}")
    if not isinstance(pin, dict):
        raise SystemExit(f"[FAIL] {PIN_RELATIVE_PATH} must be a JSON object")
    digests = pin.get("digests")
    if pin.get("format_version") != 1 or not isinstance(digests, list):
        raise SystemExit(f"[FAIL] {PIN_RELATIVE_PATH} must hold format_version 1 and a digests array")
    if len(digests) != EXPECTED_VECTOR_COUNT:
        raise SystemExit(
            f"[FAIL] {PIN_RELATIVE_PATH} holds {len(digests)} digests; expected {EXPECTED_VECTOR_COUNT}"
        )
    for entry in digests:
        if not isinstance(entry, dict) or set(entry) != PIN_FIELDS:
            raise SystemExit(f"[FAIL] {PIN_RELATIVE_PATH} entries must have exactly {sorted(PIN_FIELDS)}")
    return digests


def build_env(root: Path) -> dict[str, str]:
    env = dict(os.environ)
    env["ARCANINE_PRINT_CONNECTOR_DIGESTS"] = "1"
    env.setdefault("CARGO_INCREMENTAL", "0")
    env.setdefault("CARGO_PROFILE_DEV_DEBUG", "0")
    debug_dir = root / "runtime" / "target" / "debug"
    env.pop("ARCANINE_FFI_LIB_PATH", None)
    env.setdefault("ARCA9_RELAY_BIN", str(debug_dir / "arca9-relay"))
    env.setdefault("ARCANINE_RELAY_BIN", str(debug_dir / "arca9-relay"))

    home = Path.home()
    toolchain = env.get("RUST_TOOLCHAIN", "1.95.0-aarch64-apple-darwin")
    toolchain_bin = home / ".rustup" / "toolchains" / toolchain / "bin"
    cargo_bin = home / ".cargo" / "bin"
    path_entries: list[str] = []
    if toolchain_bin.is_dir():
        path_entries.append(str(toolchain_bin))
    if cargo_bin.is_dir():
        path_entries.append(str(cargo_bin))
    if env.get("PATH"):
        path_entries.append(env["PATH"])
    env["PATH"] = os.pathsep.join(path_entries)
    return env


def run_step(
    label: str,
    cmd: list[str],
    cwd: Path,
    env: dict[str, str],
    expect_digests: bool = True,
    required_substrings: tuple[str, ...] = (),
) -> list[dict[str, Any]]:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        sys.stderr.write(f"[FAIL] {label} exited with code {proc.returncode}:\n")
        sys.stderr.write(proc.stdout)
        raise SystemExit(proc.returncode)

    for marker in required_substrings:
        if marker not in proc.stdout:
            sys.stderr.write(
                f"[FAIL] {label} did not contain required verification marker {marker!r}:\n"
            )
            sys.stderr.write(proc.stdout)
            raise SystemExit(1)

    if not expect_digests:
        return []

    for line in proc.stdout.splitlines():
        if line.startswith(DIGEST_PREFIX):
            payload = line[len(DIGEST_PREFIX) :].strip()
            digests = json.loads(payload)
            if not isinstance(digests, list) or len(digests) != EXPECTED_VECTOR_COUNT:
                raise SystemExit(
                    f"[FAIL] {label} emitted {len(digests) if isinstance(digests, list) else 'non-list'} "
                    f"digests; expected {EXPECTED_VECTOR_COUNT}"
                )
            return digests

    sys.stderr.write(f"[FAIL] {label} did not emit {DIGEST_PREFIX} line.\n")
    sys.stderr.write(proc.stdout)
    raise SystemExit(1)


def compare_digests(
    reference_label: str,
    reference: list[dict[str, Any]],
    candidate_label: str,
    candidate: list[dict[str, Any]],
) -> None:
    if reference != candidate:
        sys.stderr.write(
            f"[FAIL] Conformance digest mismatch between {reference_label} and {candidate_label}:\n"
        )
        for idx, (ref_item, cand_item) in enumerate(zip(reference, candidate)):
            if ref_item != cand_item:
                sys.stderr.write(
                    f"  vector[{idx}]:\n"
                    f"    {reference_label}: {json.dumps(ref_item, ensure_ascii=False)}\n"
                    f"    {candidate_label}: {json.dumps(cand_item, ensure_ascii=False)}\n"
                )
        raise SystemExit(1)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--print-json",
        action="store_true",
        help="Print the canonical 29-vector digest JSON array on success.",
    )
    args = parser.parse_args()

    root = Path(__file__).resolve().parents[1]
    env = build_env(root)
    pinned = load_pin(root)
    catalog_family_count = len(json.loads(
        (root / "tests/conformance/vectors/catalog-parity-v1-goldens.json").read_text()
    )["families"])

    surfaces_verified: list[str] = []

    # 1. Rust reference (`collab-conformance`)
    rust_digests = run_step(
        "rust:collab-conformance",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-conformance",
            "f1_connector_conformance_vector_runner_produces_canonical_digests",
            "--",
            "--nocapture",
        ],
        root,
        env,
    )
    compare_digests(
        str(PIN_RELATIVE_PATH),
        pinned,
        "rust:collab-conformance",
        rust_digests,
    )
    run_step(
        "rust:collab-conformance:block-kernel-v4-goldens",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-conformance",
            "--lib",
            "kernel_literal_",
        ],
        root,
        env,
        expect_digests=False,
        required_substrings=("3 passed; 0 failed",),
    )
    run_step(
        "rust:collab-conformance:catalog-parity-v1-goldens",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-conformance",
            "--lib",
            "catalog_parity_v1_goldens_converge_under_every_permutation",
        ],
        root,
        env,
        expect_digests=False,
        required_substrings=("1 passed; 0 failed",),
    )
    surfaces_verified.append("rust:collab-conformance")

    # 2. C ABI (`collab-ffi` + C11/C++17 consumer)
    c_abi_digests = run_step(
        "c-abi:collab-ffi",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-ffi",
            "f1_c_abi_drives_abstract_text_and_replication_vectors_with_identical_hashes",
            "--",
            "--nocapture",
        ],
        root,
        env,
    )
    compare_digests(
        "rust:collab-conformance",
        rust_digests,
        "c-abi:collab-ffi",
        c_abi_digests,
    )
    compare_digests(str(PIN_RELATIVE_PATH), pinned, "c-abi:collab-ffi", c_abi_digests)
    run_step(
        "c-abi:collab-ffi:block-kernel-v4-goldens",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-ffi",
            "--lib",
            "block_kernel_v4_goldens_c_abi_verifies_all_54_items",
        ],
        root,
        env,
        expect_digests=False,
        required_substrings=("1 passed; 0 failed",),
    )
    run_step(
        "c-abi:collab-ffi:catalog-parity-v1-goldens",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-ffi",
            "--lib",
            "catalog_parity_v1_goldens_c_abi_converges_all_49_families",
        ],
        root,
        env,
        expect_digests=False,
        required_substrings=("1 passed; 0 failed",),
    )
    run_step(
        "c-abi:c11-cpp17-consumer",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-ffi",
            "--test",
            "c_consumer",
        ],
        root,
        env,
        expect_digests=False,
        required_substrings=("2 passed; 0 failed",),
    )
    surfaces_verified.append("c-abi:collab-ffi+c11/c++17")

    # 3. Rust WASM bindings (`collab-wasm`)
    wasm_rust_digests = run_step(
        "rust-wasm:collab-wasm",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-wasm",
            "f1_wasm_drives_abstract_text_and_replication_vectors_with_identical_hashes",
            "--",
            "--nocapture",
        ],
        root,
        env,
    )
    compare_digests(
        "rust:collab-conformance",
        rust_digests,
        "rust-wasm:collab-wasm",
        wasm_rust_digests,
    )
    compare_digests(str(PIN_RELATIVE_PATH), pinned, "rust-wasm:collab-wasm", wasm_rust_digests)
    run_step(
        "rust-wasm:collab-wasm:block-kernel-v4-goldens",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-wasm",
            "--lib",
            "block_kernel_v4_goldens_wasm_verifies_all_54_items",
        ],
        root,
        env,
        expect_digests=False,
        required_substrings=("1 passed; 0 failed",),
    )
    run_step(
        "rust-wasm:collab-wasm:catalog-parity-v1-goldens",
        [
            "cargo",
            "test",
            "--manifest-path",
            "runtime/Cargo.toml",
            "-p",
            "collab-wasm",
            "--lib",
            "catalog_parity_v1_goldens_wasm_converges_all_49_families",
        ],
        root,
        env,
        expect_digests=False,
        required_substrings=("1 passed; 0 failed",),
    )
    surfaces_verified.append("rust-wasm:collab-wasm")

    # 4. WASM / TypeScript (`connectors/typescript`: Node CJS, Browser ESM, Web Worker)
    ts_digests = run_step(
        "wasm-ts:connectors/typescript",
        [
            "npm",
            "--prefix",
            "connectors/typescript",
            "test",
        ],
        root,
        env,
        required_substrings=(
            "RM6d: block-kernel-v4-goldens.json verifies all 54 items across Node ArcaRuntime, Browser ESM bundle, Web Worker client, and wire frames",
            f"RM8c: catalog-parity-v1-goldens.json converges all {catalog_family_count} families across Node ArcaRuntime, Browser ESM bundle, and Web Worker client",
            "RM8c: plate_bridge preserves high-precision canonical decimals, scientific notation, classic/indent lists, table M1-M3 merge/split, and Irrumpe 24-construct parity",
        ),
    )
    compare_digests(
        "rust:collab-conformance",
        rust_digests,
        "wasm-ts:connectors/typescript",
        ts_digests,
    )
    compare_digests(str(PIN_RELATIVE_PATH), pinned, "wasm-ts:connectors/typescript", ts_digests)
    surfaces_verified.append("wasm-ts:node-cjs+browser-esm+web-worker")

    # 5. React (`connectors/react`)
    react_pkg = root / "connectors" / "react" / "package.json"
    if react_pkg.is_file():
        react_digests = run_step(
            "react:connectors/react",
            [
                "npm",
                "--prefix",
                "connectors/react",
                "test",
            ],
            root,
            env,
            required_substrings=(
                "RM6d: block-kernel-v4-goldens.json verifies all 54 items across ArcaReactStore and wire frames",
                f"RM8c: catalog-parity-v1-goldens.json converges all {catalog_family_count} families across ArcaReactStore",
            ),
        )
        compare_digests(
            "rust:collab-conformance",
            rust_digests,
            "react:connectors/react",
            react_digests,
        )
        compare_digests(str(PIN_RELATIVE_PATH), pinned, "react:connectors/react", react_digests)
        surfaces_verified.append("react:connectors/react")

    # 6. SwiftUI (`connectors/swiftui`), when Package.swift is present on macOS
    swift_pkg = root / "connectors" / "swiftui" / "Package.swift"
    if swift_pkg.is_file() and sys.platform == "darwin":
        run_step(
            "swiftui:xcframework-check",
            [sys.executable, "tools/build_apple_xcframework.py", "--check"],
            root,
            env,
            expect_digests=False,
            required_substrings=("3 verified static-library slices",),
        )
        swift_digests = run_step(
            "swiftui:connectors/swiftui",
            [
                "swift",
                "test",
                "--package-path",
                "connectors/swiftui",
                "--filter",
                "F1ConformanceVectorRunnerTests",
            ],
            root,
            env,
        )
        compare_digests(
            "rust:collab-conformance",
            rust_digests,
            "swiftui:connectors/swiftui",
            swift_digests,
        )
        compare_digests(str(PIN_RELATIVE_PATH), pinned, "swiftui:connectors/swiftui", swift_digests)
        run_step(
            "swiftui:connectors/swiftui:block-kernel-v4-goldens",
            [
                "swift",
                "test",
                "--package-path",
                "connectors/swiftui",
                "--filter",
                "ArcaSwiftUIConnectorTests/testBlockKernelV4GoldensVerifiesAll54ItemsAcrossSwiftConnector",
            ],
            root,
            env,
            expect_digests=False,
            required_substrings=("Executed 1 test, with 0 failures",),
        )
        run_step(
            "swiftui:connectors/swiftui:catalog-parity-v1-goldens-client",
            [
                "swift",
                "test",
                "--package-path",
                "connectors/swiftui",
                "--filter",
                "ArcaThinClientTests/testCatalogParityV1GoldensReadViewsDecodeWithoutFFI",
            ],
            root,
            env,
            expect_digests=False,
            required_substrings=("Executed 1 test, with 0 failures",),
        )
        # Verify pure-Swift Arca9Client object files contain zero `arca_` C ABI symbols.
        swift_build = root / "connectors" / "swiftui" / ".build"
        client_objs = sorted(
            {
                *swift_build.rglob("Arca9Client.o"),
                *swift_build.rglob("Arca9Client.build/*.swift.o"),
                *swift_build.rglob("Arca9Client-t.build/Objects-normal/*/*.o"),
            }
        )
        if not client_objs:
            raise SystemExit(
                "[FAIL] swiftui:Arca9Client-zero-ffi: no Arca9Client object files found under connectors/swiftui/.build"
            )
        for obj in client_objs:
            nm_proc = subprocess.run(
                ["nm", "-u", str(obj)],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                check=False,
            )
            if nm_proc.returncode != 0:
                raise SystemExit(f"[FAIL] nm -u failed on {obj}: {nm_proc.stderr}")
            ffi_syms = [
                line.strip()
                for line in nm_proc.stdout.splitlines()
                if "_arca_" in line or line.strip().startswith("arca_")
            ]
            if ffi_syms:
                raise SystemExit(
                    f"[FAIL] Arca9Client object {obj} references C ABI symbols: {ffi_syms}"
                )
        run_step(
            "swiftui:connectors/swiftui:catalog-parity-v1-goldens-embedded",
            [
                "swift",
                "test",
                "--package-path",
                "connectors/swiftui",
                "--filter",
                "ArcaSwiftUIConnectorTests/testCatalogParityV1GoldensConvergeAll49Families",
            ],
            root,
            env,
            expect_digests=False,
            required_substrings=("Executed 1 test, with 0 failures",),
        )
        surfaces_verified.append("swiftui:connectors/swiftui")

    if args.print_json:
        print(json.dumps(rust_digests, indent=2, ensure_ascii=False))
    else:
        print(
            f"conformance vector runner ok: {len(rust_digests)} F1 digests + 54 block-kernel-v4-goldens items "
            f"+ {catalog_family_count} catalog-parity-v1-goldens families "
            f"verified across {', '.join(surfaces_verified)}; every surface equals {PIN_RELATIVE_PATH.as_posix()} by value"
        )

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
