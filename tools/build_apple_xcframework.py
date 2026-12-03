#!/usr/bin/env python3
"""Builds and verifies the static `CArca9FFI.xcframework` for the SwiftUI connector (RM7a).

The SwiftUI connector links `collab-ffi` as a static library through a SwiftPM
`.binaryTarget` instead of loading `libcollab_ffi.dylib` at run time. This script:

1. builds `collab-ffi` (`cargo build --locked -p collab-ffi --lib`) sequentially for
   `aarch64-apple-darwin` (`MACOSX_DEPLOYMENT_TARGET=26.0`), `aarch64-apple-ios`
   (`IPHONEOS_DEPLOYMENT_TARGET=26.0`, `-C target-cpu=apple-a12` unless overridden via
   `RUSTFLAGS`), and `aarch64-apple-ios-sim` (`IPHONEOS_DEPLOYMENT_TARGET=26.0`), with
   the `dev` profile and `CARGO_PROFILE_DEV_DEBUG=0` by default or the `release` profile
   with `--release`;
2. stages `connectors/swiftui/include/{arcanine_ffi.h,module.modulemap}` as the headers of
   every slice and runs `xcodebuild -create-xcframework`;
3. replaces `connectors/swiftui/build/CArca9FFI.xcframework` atomically; and
4. verifies the result (also available alone with `--check`, plus optional `--check-lse`
   to verify ARMv8.1 LSE atomics across workspace `collab_*` objects): the `Info.plist`
   lists exactly the `macos-arm64`, `ios-arm64`, and `ios-arm64-simulator` library
   slices, every slice carries headers byte-identical to `connectors/swiftui/include`,
   and `otool -l` / `vtool -show-build` report the expected platform with `minos 26.0`
   for every object of the workspace `collab_*` crates in each `libcollab_ffi.a` and no
   object with a deployment target above 26.0.

Uses only the Python standard library. macOS with Xcode and the three Rust targets is required.
"""

from __future__ import annotations

import argparse
import os
import plistlib
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUNTIME_MANIFEST = ROOT / "runtime" / "Cargo.toml"
TARGET_DIR = ROOT / "runtime" / "target"
INCLUDE_DIR = ROOT / "connectors" / "swiftui" / "include"
HEADER_NAMES = ("arcanine_ffi.h", "module.modulemap")
BUILD_DIR = ROOT / "connectors" / "swiftui" / "build"
OUTPUT = BUILD_DIR / "CArca9FFI.xcframework"
LIBRARY_NAME = "libcollab_ffi.a"
DEPLOYMENT_TARGET = "26.0"
DEFAULT_RUST_TOOLCHAIN = "1.95.0"
# Universal iOS 26 / iPadOS 26 hardware floor: iPadOS 26 still supports A12 iPads
# (iPad 8th gen, iPad Air 3, iPad mini 5, iPad Pro 2018), whereas rustc defaults
# `aarch64-apple-ios` to `apple-a7` (missing ARMv8.1 LSE atomics, crc, and rcpc).
# Targeting `apple-a12` matches `aarch64-apple-ios-sim` while remaining safe across
# all iOS 26 and iPadOS 26 devices.
IOS_DEVICE_TARGET_CPU = "apple-a12"
TARGET_CPU_DEFAULTS: dict[str, str] = {
    "aarch64-apple-ios": IOS_DEVICE_TARGET_CPU,
}
# The members of `libcollab_ffi.a` compiled from the workspace `collab-*` crates (`collab_ffi`
# and its workspace dependencies). Prebuilt rustup standard-library and third-party dependency
# members may carry older minimum deployment targets (<= DEPLOYMENT_TARGET), whereas every
# workspace crate object must carry the exact target `DEPLOYMENT_TARGET`.
CRATE_MEMBER = re.compile(r"^collab_ffi\..+\.o$")
WORKSPACE_MEMBER = re.compile(r"^collab_[a-z0-9_]+[.-].+\.o$")
OTOOL_MEMBER_HEADER = re.compile(r"^.*\(([^()]+\.o)\):$")
LSE_ATOMIC_INSTRUCTION = re.compile(
    r"^[0-9a-fA-F]+\t(?:cas(?:p)?(?:a|l|al)?[bh]?|swp(?:a|l|al)?[bh]?|"
    r"(?:ld|st)(?:add|clr|eor|set|smax|smin|umax|umin)(?:a|l|al)?[bh]?)\b"
)
LLSC_ATOMIC_INSTRUCTION = re.compile(
    r"^[0-9a-fA-F]+\t(?:(?:ldaxr|stlxr|ldxr|stxr)[bh]?|ldaxp|stlxp|ldxp|stxp)\b"
)
OTOOL_PLATFORM_CODES = {
    "1": "MACOS",
    "2": "IOS",
    "7": "IOSSIMULATOR",
    "MACOS": "MACOS",
    "IOS": "IOS",
    "IOSSIMULATOR": "IOSSIMULATOR",
}
OTOOL_VERSION_MIN_PLATFORMS = {
    "LC_VERSION_MIN_MACOSX": "MACOS",
    "LC_VERSION_MIN_IPHONEOS": "IOS",
}


def rust_toolchain() -> str:
    return (
        os.environ.get("RUSTUP_TOOLCHAIN")
        or os.environ.get("RUST_TOOLCHAIN")
        or DEFAULT_RUST_TOOLCHAIN
    )


@dataclass(frozen=True)
class Slice:
    triple: str
    deployment_env: str
    identifier: str
    platform: str
    variant: str | None
    vtool_platform: str


SLICES = (
    Slice("aarch64-apple-darwin", "MACOSX_DEPLOYMENT_TARGET", "macos-arm64", "macos", None, "MACOS"),
    Slice("aarch64-apple-ios", "IPHONEOS_DEPLOYMENT_TARGET", "ios-arm64", "ios", None, "IOS"),
    Slice(
        "aarch64-apple-ios-sim",
        "IPHONEOS_DEPLOYMENT_TARGET",
        "ios-arm64-simulator",
        "ios",
        "simulator",
        "IOSSIMULATOR",
    ),
)


class BuildError(RuntimeError):
    pass


def run(cmd: list[str], env: dict[str, str] | None = None, capture: bool = False) -> str:
    printable = " ".join(cmd)
    print(f"+ {printable}", flush=True)
    proc = subprocess.run(
        cmd,
        cwd=str(ROOT),
        env=env,
        text=True,
        stdout=subprocess.PIPE if capture else None,
        stderr=subprocess.STDOUT if capture else None,
        check=False,
    )
    if proc.returncode != 0:
        detail = proc.stdout if capture and proc.stdout else ""
        raise BuildError(f"command failed with exit code {proc.returncode}: {printable}\n{detail}")
    return proc.stdout or ""


def require_rust_targets() -> None:
    toolchain = rust_toolchain()
    installed = run(
        ["rustup", "target", "list", "--installed", "--toolchain", toolchain],
        capture=True,
    ).split()
    missing = [s.triple for s in SLICES if s.triple not in installed]
    if missing:
        raise BuildError(
            f"Rust {toolchain} is missing the targets {', '.join(missing)}; install them with "
            f"`rustup target add --toolchain {toolchain} {' '.join(missing)}`"
        )


def _is_target_cpu_codegen_arg(arg: str) -> bool:
    name, sep, _value = arg.partition("=")
    return bool(sep) and name.replace("_", "-") == "target-cpu"


def _has_explicit_target_cpu_tokens(tokens: list[str]) -> bool:
    for index, token in enumerate(tokens):
        if token.startswith("-C") and len(token) > 2:
            if _is_target_cpu_codegen_arg(token[2:]):
                return True
        elif token.startswith("--codegen="):
            if _is_target_cpu_codegen_arg(token[len("--codegen=") :]):
                return True
        elif token in ("-C", "--codegen") and index + 1 < len(tokens):
            if _is_target_cpu_codegen_arg(tokens[index + 1]):
                return True
    return False


def _has_explicit_target_cpu(rustflags: str) -> bool:
    try:
        tokens = shlex.split(rustflags)
    except ValueError:
        tokens = rustflags.split()
    return _has_explicit_target_cpu_tokens(tokens)


def rustflags_for_target(target_triple: str, existing_rustflags: str = "") -> str:
    """Returns effective `RUSTFLAGS` for `target_triple`, preserving caller flags."""

    default_cpu = TARGET_CPU_DEFAULTS.get(target_triple)
    if default_cpu is None or _has_explicit_target_cpu(existing_rustflags):
        return existing_rustflags
    flag = f"-C target-cpu={default_cpu}"
    stripped = existing_rustflags.strip()
    return f"{stripped} {flag}" if stripped else flag


def build_slice(slice_: Slice, release: bool) -> Path:
    env = dict(os.environ)
    env[slice_.deployment_env] = DEPLOYMENT_TARGET
    env.setdefault("CARGO_INCREMENTAL", "0")
    default_cpu = TARGET_CPU_DEFAULTS.get(slice_.triple)
    target_env_key = f"CARGO_TARGET_{slice_.triple.upper().replace('-', '_')}_RUSTFLAGS"
    if env.get("CARGO_ENCODED_RUSTFLAGS"):
        encoded_tokens = env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f")
        if default_cpu is not None and not _has_explicit_target_cpu_tokens(encoded_tokens):
            env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(
                [*encoded_tokens, "-C", f"target-cpu={default_cpu}"]
            )
    elif env.get("RUSTFLAGS", "").strip():
        env["RUSTFLAGS"] = rustflags_for_target(slice_.triple, env["RUSTFLAGS"])
    elif env.get(target_env_key, "").strip():
        env[target_env_key] = rustflags_for_target(slice_.triple, env[target_env_key])
    else:
        rustflags = rustflags_for_target(slice_.triple, "")
        if rustflags:
            env["RUSTFLAGS"] = rustflags
    cmd = [
        "cargo",
        "build",
        "--manifest-path",
        str(RUNTIME_MANIFEST),
        "--locked",
        "-p",
        "collab-ffi",
        "--lib",
        "--target",
        slice_.triple,
    ]
    if release:
        cmd.append("--release")
    else:
        env["CARGO_PROFILE_DEV_DEBUG"] = "0"
    run(cmd, env=env)
    library = TARGET_DIR / slice_.triple / ("release" if release else "debug") / LIBRARY_NAME
    if not library.is_file():
        raise BuildError(f"cargo did not produce {library}")
    return library


def stage_headers(staging: Path) -> Path:
    headers = staging / "Headers"
    headers.mkdir(parents=True)
    for name in HEADER_NAMES:
        source = INCLUDE_DIR / name
        if not source.is_file():
            raise BuildError(f"missing {source.relative_to(ROOT)}")
        shutil.copyfile(source, headers / name)
    return headers


def create_xcframework(libraries: dict[str, Path], *, check_lse: bool = False) -> None:
    BUILD_DIR.mkdir(parents=True, exist_ok=True)
    staging = BUILD_DIR / f".xcframework-staging-{os.getpid()}"
    pending = BUILD_DIR / f".CArca9FFI-{os.getpid()}.xcframework"
    retired = BUILD_DIR / f".CArca9FFI-retired-{os.getpid()}.xcframework"
    for path in (staging, pending, retired):
        shutil.rmtree(path, ignore_errors=True)
    try:
        headers = stage_headers(staging)
        cmd = ["xcodebuild", "-create-xcframework"]
        for slice_ in SLICES:
            cmd += ["-library", str(libraries[slice_.triple]), "-headers", str(headers)]
        cmd += ["-output", str(pending)]
        run(cmd, capture=True)
        verify(pending, check_lse=check_lse)
        if OUTPUT.exists():
            OUTPUT.rename(retired)
        pending.rename(OUTPUT)
    finally:
        shutil.rmtree(staging, ignore_errors=True)
        shutil.rmtree(pending, ignore_errors=True)
        shutil.rmtree(retired, ignore_errors=True)


def parse_vtool_object(output: str) -> tuple[str | None, str | None]:
    """Returns `(platform, minos)` from `vtool -show-build <object.o>`."""

    platform: str | None = None
    minos: str | None = None
    for raw in output.splitlines():
        line = raw.strip()
        if line.startswith("platform "):
            platform = line.split(None, 1)[1]
        elif line.startswith("minos "):
            minos = line.split(None, 1)[1]
    return platform, minos


def version_tuple(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in text.split("."))


def parse_otool_archive(output: str) -> dict[str, tuple[str | None, str | None]]:
    """Returns `{member.o: (platform, minos)}` for every object in `otool -l <archive.a>`."""

    members: dict[str, tuple[str | None, str | None]] = {}
    current_member: str | None = None
    current_cmd: str | None = None
    cur_platform: str | None = None
    cur_minos: str | None = None

    def flush_member() -> None:
        if current_member is not None:
            members[current_member] = (cur_platform, cur_minos)

    for raw in output.splitlines():
        header_match = OTOOL_MEMBER_HEADER.match(raw)
        if header_match:
            flush_member()
            current_member = header_match.group(1)
            current_cmd = None
            cur_platform = None
            cur_minos = None
            continue
        if current_member is None:
            continue
        line = raw.strip()
        if line.startswith("cmd "):
            current_cmd = line.split(None, 1)[1]
            if current_cmd in OTOOL_VERSION_MIN_PLATFORMS and cur_platform is None:
                cur_platform = OTOOL_VERSION_MIN_PLATFORMS[current_cmd]
        elif current_cmd == "LC_BUILD_VERSION":
            if line.startswith("platform "):
                raw_plat = line.split(None, 1)[1].strip().upper()
                cur_platform = OTOOL_PLATFORM_CODES.get(raw_plat, raw_plat)
            elif line.startswith("minos "):
                cur_minos = line.split(None, 1)[1].strip()
        elif current_cmd in OTOOL_VERSION_MIN_PLATFORMS:
            if line.startswith("version ") and cur_minos is None:
                cur_minos = line.split(None, 1)[1].strip()
    flush_member()
    return members


def validate_archive_members(
    library_label: str,
    ar_objects: list[str],
    parsed: dict[str, tuple[str | None, str | None]],
    slice_: Slice,
) -> tuple[int, int]:
    """Validates every `.o` member in a slice against deployment target and platform rules."""

    if not ar_objects:
        raise BuildError(f"ar archive {library_label} contains no .o object members")
    crate_members = [m for m in ar_objects if CRATE_MEMBER.match(m)]
    if not crate_members:
        raise BuildError(f"ar archive {library_label} contains no collab_ffi.*.o objects")

    max_target = version_tuple(DEPLOYMENT_TARGET)
    errors: list[str] = []
    workspace_count = 0

    for member in ar_objects:
        if member not in parsed:
            errors.append(f"{member}: missing from otool -l output")
            continue
        platform, minos = parsed[member]
        if platform != slice_.vtool_platform:
            errors.append(f"{member}: platform {platform!r}, expected {slice_.vtool_platform!r}")
        if minos is None:
            errors.append(f"{member}: missing LC_BUILD_VERSION/LC_VERSION_MIN minos")
            continue
        try:
            minos_tuple = version_tuple(minos)
        except ValueError:
            errors.append(f"{member}: unparseable minos {minos!r}")
            continue
        if minos_tuple > max_target:
            errors.append(
                f"{member}: minos {minos!r} exceeds maximum deployment target {DEPLOYMENT_TARGET!r}"
            )
        if WORKSPACE_MEMBER.match(member):
            workspace_count += 1
            if minos != DEPLOYMENT_TARGET:
                errors.append(
                    f"{member}: workspace crate minos {minos!r}, expected {DEPLOYMENT_TARGET!r}"
                )

    if errors:
        preview = "\n  ".join(errors[:20])
        suffix = f"\n  ... and {len(errors) - 20} more" if len(errors) > 20 else ""
        raise BuildError(f"{library_label} fails the deployment check:\n  {preview}{suffix}")
    return len(ar_objects), workspace_count


def verify_library(library: Path, slice_: Slice) -> tuple[int, int]:
    members_output = run(["ar", "t", str(library)], capture=True)
    ar_objects = [
        line.strip()
        for line in members_output.splitlines()
        if line.strip().endswith(".o")
    ]
    otool_output = run(["otool", "-l", str(library)], capture=True)
    parsed = parse_otool_archive(otool_output)
    total_objects, workspace_objects = validate_archive_members(
        str(library), ar_objects, parsed, slice_
    )

    # Cross-check `otool -l` against `vtool -show-build` on the first `collab_ffi` member.
    spot_member = next(m for m in ar_objects if CRATE_MEMBER.match(m))
    with tempfile.TemporaryDirectory(prefix="arcanine-vtool-") as tmp_dir:
        proc = subprocess.run(
            ["ar", "x", str(library), spot_member],
            cwd=tmp_dir,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        if proc.returncode != 0:
            raise BuildError(f"ar x failed for {library} ({spot_member}): {proc.stdout}")
        vtool_out = subprocess.run(
            ["vtool", "-show-build", str(Path(tmp_dir) / spot_member)],
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        if vtool_out.returncode != 0:
            raise BuildError(f"{spot_member}: vtool failed: {vtool_out.stdout.strip()}")
        v_platform, v_minos = parse_vtool_object(vtool_out.stdout)
        if (v_platform, v_minos) != parsed[spot_member]:
            raise BuildError(
                f"{spot_member}: vtool {(v_platform, v_minos)!r} disagrees with "
                f"otool {parsed[spot_member]!r}"
            )

    return total_objects, workspace_objects


def count_workspace_atomic_instructions(otool_disassembly: str) -> tuple[int, int]:
    """Counts `(lse_count, llsc_count)` atomic instructions across workspace `collab_*` objects."""

    in_workspace = False
    lse_count = 0
    llsc_count = 0
    for raw in otool_disassembly.splitlines():
        header_match = OTOOL_MEMBER_HEADER.match(raw)
        if header_match:
            in_workspace = bool(WORKSPACE_MEMBER.match(header_match.group(1)))
            continue
        if not in_workspace:
            continue
        if LSE_ATOMIC_INSTRUCTION.search(raw):
            lse_count += 1
        elif LLSC_ATOMIC_INSTRUCTION.search(raw):
            llsc_count += 1
    return lse_count, llsc_count


def verify_workspace_lse(library: Path, slice_: Slice) -> tuple[int, int]:
    disasm = run(["otool", "-tV", str(library)], capture=True)
    lse_count, llsc_count = count_workspace_atomic_instructions(disasm)
    if lse_count == 0 or llsc_count > 0:
        raise BuildError(
            f"{slice_.identifier} ({library}) failed workspace LSE atomic check: "
            f"found {lse_count} LSE and {llsc_count} LL/SC instructions across collab_* objects"
        )
    return lse_count, llsc_count


def verify(xcframework: Path = OUTPUT, *, check_lse: bool = False) -> None:
    if not xcframework.is_dir():
        raise BuildError(
            f"missing {xcframework.relative_to(ROOT)}; build it with `python3 tools/build_apple_xcframework.py`"
        )
    info_path = xcframework / "Info.plist"
    with info_path.open("rb") as handle:
        info = plistlib.load(handle)
    libraries = {entry["LibraryIdentifier"]: entry for entry in info.get("AvailableLibraries", [])}
    expected = {slice_.identifier for slice_ in SLICES}
    if set(libraries) != expected:
        raise BuildError(f"{info_path} lists slices {sorted(libraries)}, expected {sorted(expected)}")
    for slice_ in SLICES:
        entry = libraries[slice_.identifier]
        if entry.get("LibraryPath") != LIBRARY_NAME:
            raise BuildError(f"{slice_.identifier}: LibraryPath {entry.get('LibraryPath')!r}")
        if entry.get("SupportedPlatform") != slice_.platform:
            raise BuildError(f"{slice_.identifier}: SupportedPlatform {entry.get('SupportedPlatform')!r}")
        if entry.get("SupportedPlatformVariant") != slice_.variant:
            raise BuildError(
                f"{slice_.identifier}: SupportedPlatformVariant {entry.get('SupportedPlatformVariant')!r}"
            )
        if entry.get("SupportedArchitectures") != ["arm64"]:
            raise BuildError(f"{slice_.identifier}: architectures {entry.get('SupportedArchitectures')!r}")
        slice_dir = xcframework / slice_.identifier
        headers_dir = slice_dir / entry.get("HeadersPath", "Headers")
        for name in HEADER_NAMES:
            staged = headers_dir / name
            if not staged.is_file() or staged.read_bytes() != (INCLUDE_DIR / name).read_bytes():
                raise BuildError(
                    f"{staged.relative_to(ROOT) if staged.exists() else staged} differs from "
                    f"connectors/swiftui/include/{name}"
                )
        library_path = slice_dir / LIBRARY_NAME
        total_objects, workspace_objects = verify_library(library_path, slice_)
        lse_summary = ""
        if check_lse:
            lse_count, llsc_count = verify_workspace_lse(library_path, slice_)
            lse_summary = f"; workspace atomics: {lse_count} LSE, {llsc_count} LL/SC"
        print(
            f"OK: {slice_.identifier}: {total_objects} archive objects ({workspace_objects} workspace "
            f"collab_* at minos {DEPLOYMENT_TARGET}, all <= {DEPLOYMENT_TARGET}, "
            f"{slice_.vtool_platform}); headers match connectors/swiftui/include{lse_summary}"
        )
    print(f"OK: {xcframework.relative_to(ROOT)} carries {len(SLICES)} verified static-library slices")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--release", action="store_true", help="build with the release profile")
    mode.add_argument("--check", action="store_true", help="verify the existing XCFramework only")
    parser.add_argument(
        "--check-lse",
        action="store_true",
        help="also verify workspace collab_* objects emit ARMv8.1 LSE atomics without LL/SC loops",
    )
    args = parser.parse_args(argv)
    if sys.platform != "darwin":
        print("ERROR: the Apple XCFramework requires macOS with Xcode", file=sys.stderr)
        return 1
    try:
        if args.check:
            verify(check_lse=args.check_lse)
            return 0
        require_rust_targets()
        libraries = {slice_.triple: build_slice(slice_, args.release) for slice_ in SLICES}
        create_xcframework(libraries, check_lse=args.check_lse)
    except BuildError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
