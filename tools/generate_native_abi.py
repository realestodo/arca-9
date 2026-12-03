#!/usr/bin/env python3
"""Deterministic generator for the ArcaNine Native C ABI header.

Reads `schemas/native-abi-v1.json` and emits (or checks with `--check`):
1. `runtime/crates/collab-ffi/include/arcanine_ffi.h`
2. `connectors/swiftui/include/arcanine_ffi.h`, the header staged into the static
   `CArca9FFI.xcframework` by `tools/build_apple_xcframework.py` (RM7a). The SwiftUI
   connector links the static library directly, so no dynamic loader is generated.

Uses only the Python standard library.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path
from typing import Any

ARRAY_TYPE_RE = re.compile(r"^(.+)\[(\d+)\]$")

MANIFEST_REL = Path("schemas/native-abi-v1.json")
CANONICAL_HEADER_REL = Path("runtime/crates/collab-ffi/include/arcanine_ffi.h")
SWIFT_HEADER_REL = Path("connectors/swiftui/include/arcanine_ffi.h")


def format_c_decl(c_type: str, name: str) -> str:
    match = ARRAY_TYPE_RE.match(c_type)
    if match:
        base_type, length = match.group(1), match.group(2)
        return f"{base_type} {name}[{length}]"
    if c_type.endswith("*"):
        return f"{c_type}{name}"
    return f"{c_type} {name}"


def emit_macro_table(rows: list[tuple[str, str]]) -> list[str]:
    if not rows:
        return []
    width = max(len(macro) for macro, _ in rows)
    return [f"#define {macro:<{width}} {expr}" for macro, expr in rows]


def struct_depends_on_pointer_width(
    struct_name: str,
    by_name: dict[str, dict[str, Any]],
    memo: dict[str, bool],
) -> bool:
    if struct_name in memo:
        return memo[struct_name]
    entry = by_name[struct_name]
    depends = False
    for field in entry["fields"]:
        c_type = field["c_type"]
        if "*" in c_type:
            depends = True
            break
        base_type = ARRAY_TYPE_RE.sub(r"\1", c_type).strip()
        if base_type in by_name and struct_depends_on_pointer_width(base_type, by_name, memo):
            depends = True
            break
    memo[struct_name] = depends
    return depends


def emit_static_asserts_for_struct(entry: dict[str, Any]) -> list[str]:
    name = entry["name"]
    size = entry["size"]
    align = entry["align"]
    lines = [
        f'ARCA_STATIC_ASSERT(sizeof({name}) == {size}u, "{name} size must be {size}");',
        f'ARCA_STATIC_ASSERT(ARCA_ALIGNOF({name}) == {align}u, "{name} align must be {align}");',
    ]
    for field in entry["fields"]:
        fname = field["name"]
        offset = field["offset"]
        lines.append(
            f'ARCA_STATIC_ASSERT(offsetof({name}, {fname}) == {offset}u, "{name}.{fname} offset");'
        )
    return lines


def render_header(manifest: dict[str, Any]) -> str:
    major = int(manifest["version"]["major"])
    minor = int(manifest["version"]["minor"])
    refs = list(manifest["normative_refs"]) + ["schemas/native-abi-v1.json"]

    lines: list[str] = [
        "/*",
        f" * ArcaNine Native C ABI v1 Header (`native-abi` {major}.{minor})",
        " *",
        " * GENERATED FILE - DO NOT EDIT MANUALLY.",
        " * Regenerate with: python3 tools/generate_native_abi.py",
        " *",
        " * Normative references:",
    ]
    for ref in refs:
        lines.append(f" * - {ref}")
    lines.extend(
        [
            " *",
            " * Compatible with C11 (`-std=c11 -Wall -Wextra -Werror -Wpedantic`) and",
            " * C++17 (`-std=c++17 -Wall -Wextra -Werror -Wpedantic`).",
            " */",
            "",
            "#ifndef ARCANINE_FFI_H",
            "#define ARCANINE_FFI_H",
            "",
            "#include <stddef.h>",
            "#include <stdint.h>",
            "",
            "#ifdef __cplusplus",
            'extern "C" {',
            "#endif",
            "",
            "/* ==========================================================================",
            " * 1. ABI Version & Artifact Constants",
            " * ========================================================================== */",
            "",
            f"#define ARCA_ABI_VERSION_MAJOR ((uint16_t){major}u)",
            f"#define ARCA_ABI_VERSION_MINOR ((uint16_t){minor}u)",
            "",
        ]
    )

    constants = manifest["constants"]
    version_rows = [
        (item["c_macro"], f"(({item['c_type']}){item['value']}u)")
        for item in constants["artifact_versions"]
    ]
    lines.extend(emit_macro_table(version_rows))
    lines.extend(
        [
            "",
            "/* ==========================================================================",
            " * 2. Status Codes (`arca_status_t`)",
            " * ========================================================================== */",
            "",
            "typedef uint32_t arca_status_t;",
            "",
        ]
    )
    status_rows = [
        (item["c_macro"], f"((arca_status_t){item['code']}u)")
        for item in manifest["status_codes"]
    ]
    lines.extend(emit_macro_table(status_rows))

    lines.extend(
        [
            "",
            "/* ==========================================================================",
            " * 3. Capability Flags & Enumeration Constants",
            " * ========================================================================== */",
            "",
        ]
    )
    cap_flags = manifest["capability_flags"]
    cap_mask_all = sum(int(item["mask"]) for item in cap_flags)
    cap_rows = [
        (item["c_macro"], f"((uint32_t)(1u << {item['bit']}))")
        for item in cap_flags
    ]
    cap_rows.append(("ARCA_CAP_ALL", f"((uint32_t)0x{cap_mask_all:08X}u)"))
    lines.extend(emit_macro_table(cap_rows))

    for group_key in (
        "mark_boundary_modes",
        "anchor_associations",
        "command_kinds",
        "batch_dispositions",
    ):
        lines.append("")
        group_rows = [
            (item["c_macro"], f"(({item['c_type']}){item['value']}u)")
            for item in constants[group_key]
        ]
        lines.extend(emit_macro_table(group_rows))

    lines.extend(
        [
            "",
            "/* ==========================================================================",
            " * 4. Structured Error Subcodes (`ArcaErrorDetail.subcode`)",
            " * ========================================================================== */",
            "",
        ]
    )
    none_sub = manifest["subcodes"]["none"]
    lines.append(
        f"#define {none_sub['c_macro']} (({none_sub['c_type']}){none_sub['value']}u)"
    )
    for group in manifest["subcodes"]["groups"]:
        lines.append("")
        lines.append(f"/* {group['header_comment']} */")
        group_rows = [
            (entry["c_macro"], f"((uint32_t){entry['value']}u)")
            for entry in group["entries"]
        ]
        lines.extend(emit_macro_table(group_rows))

    lines.extend(
        [
            "",
            "/* ==========================================================================",
            " * 5. Opaque Handles & Exact-Layout Value Structs",
            " * ========================================================================== */",
            "",
        ]
    )
    for handle in manifest["opaque_handles"]:
        lines.append(f"typedef struct {handle} {handle};")

    structs = manifest["structs"]
    for entry in structs:
        lines.append("")
        sname = entry["name"]
        lines.append(f"typedef struct {sname} {{")
        for field in entry["fields"]:
            lines.append(f"    {format_c_decl(field['c_type'], field['name'])};")
        lines.append(f"}} {sname};")

    lines.extend(
        [
            "",
            "/* ==========================================================================",
            " * 6. Compile-Time Layout Verification (64-bit Reference Targets)",
            " * ========================================================================== */",
            "",
            "#ifdef __cplusplus",
            "#define ARCA_STATIC_ASSERT(cond, msg) static_assert(cond, msg)",
            "#define ARCA_ALIGNOF(T) alignof(T)",
            "#else",
            "#define ARCA_STATIC_ASSERT(cond, msg) _Static_assert(cond, msg)",
            "#define ARCA_ALIGNOF(T) _Alignof(T)",
            "#endif",
        ]
    )

    by_struct = {entry["name"]: entry for entry in structs}
    ptr_memo: dict[str, bool] = {}
    fixed_structs = [
        entry
        for entry in structs
        if not struct_depends_on_pointer_width(entry["name"], by_struct, ptr_memo)
    ]
    ptr_structs = [
        entry
        for entry in structs
        if struct_depends_on_pointer_width(entry["name"], by_struct, ptr_memo)
    ]

    for entry in fixed_structs:
        lines.append("")
        lines.extend(emit_static_asserts_for_struct(entry))

    if ptr_structs:
        lines.append("")
        lines.append("#if UINTPTR_MAX == UINT64_MAX")
        for idx, entry in enumerate(ptr_structs):
            if idx > 0:
                lines.append("")
            lines.extend(emit_static_asserts_for_struct(entry))
        lines.append("#endif")

    lines.extend(
        [
            "",
            "/* ==========================================================================",
            " * 7. Exported C ABI v1 Functions",
            " * ========================================================================== */",
        ]
    )

    for sym in manifest["symbols"]:
        lines.append("")
        ret = sym["return_type"]
        name = sym["name"]
        params = sym["params"]
        head = f"{ret}{name}" if ret.endswith("*") else f"{ret} {name}"
        if not params:
            lines.append(f"{head}(void);")
        else:
            lines.append(f"{head}(")
            for idx, param in enumerate(params):
                comma = "," if idx + 1 < len(params) else ""
                lines.append(f"    {format_c_decl(param['c_type'], param['name'])}{comma}")
            lines.append(");")

    lines.extend(
        [
            "",
            "#ifdef __cplusplus",
            "}",
            "#endif",
            "",
            "#endif /* ARCANINE_FFI_H */",
            "",
        ]
    )
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--write",
        action="store_true",
        help="write generated files to disk (default)",
    )
    mode.add_argument(
        "--check",
        action="store_true",
        help="verify generated files match on-disk bytes without writing",
    )
    args = parser.parse_args(argv)

    root = args.root.resolve()
    manifest_path = root / MANIFEST_REL
    if not manifest_path.is_file():
        print(f"ERROR: missing manifest {MANIFEST_REL.as_posix()}", file=sys.stderr)
        return 1

    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    header_text = render_header(manifest)

    outputs = [
        (CANONICAL_HEADER_REL, header_text),
        (SWIFT_HEADER_REL, header_text),
    ]

    if args.check:
        drifted: list[str] = []
        for rel_path, expected in outputs:
            target = root / rel_path
            if not target.is_file():
                drifted.append(f"missing {rel_path.as_posix()}")
                continue
            actual = target.read_text(encoding="utf-8")
            if actual != expected:
                drifted.append(f"out of sync: {rel_path.as_posix()}")
        if drifted:
            for item in drifted:
                print(
                    f"ERROR: {item} (regenerate with `python3 tools/generate_native_abi.py`)",
                    file=sys.stderr,
                )
            return 1
        print(
            f"OK: native ABI {manifest['version']['major']}.{manifest['version']['minor']} "
            f"artifacts ({len(manifest['symbols'])} symbols, {len(manifest['structs'])} structs) match"
        )
        return 0

    for rel_path, content in outputs:
        target = root / rel_path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")

    print(
        f"Wrote {len(outputs)} native ABI {manifest['version']['major']}.{manifest['version']['minor']} "
        f"artifacts ({len(manifest['symbols'])} symbols, {len(manifest['structs'])} structs)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
