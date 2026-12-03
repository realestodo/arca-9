#!/usr/bin/env python3
"""Lightweight repository validator for the specification bundle.

This intentionally avoids external dependencies so it can run in CI before the
reference Rust workspace exists.
"""

from __future__ import annotations

import argparse
import json
import os
import posixpath
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

sys.dont_write_bytecode = True

LOCAL_LINK = re.compile(r"\[[^\]]+\]\((?!https?://|mailto:|#)([^)]+)\)")

# (canonical source, distributed copy) pairs that must stay byte-identical.
MIRRORED_FILES = [
    (
        "runtime/crates/collab-ffi/include/arcanine_ffi.h",
        "connectors/swiftui/include/arcanine_ffi.h",
    ),
    (
        "schemas/component-registry-official.json",
        "runtime/crates/collab-snapshot/schemas/component-registry-official.json",
    ),
    (
        "schemas/contract-versions.json",
        "runtime/crates/collab-snapshot/schemas/contract-versions.json",
    ),
]

EXCLUDED_DIRS = {
    ".agents",
    ".build",
    ".claude",
    ".codex",
    ".git",
    ".generated",
    ".mypy_cache",
    ".next",
    ".pytest_cache",
    ".ruff_cache",
    ".sc",
    ".venv",
    ".vite",
    "__pycache__",
    "build",
    "coverage",
    "dist",
    "generated",
    "node_modules",
    "out",
    "target",
    "temp",
    "tmp",
    "venv",
}
EXCLUDED_FILENAMES = {
    ".DS_Store",
    "FILE_INDEX.txt",
    "Thumbs.db",
    "settings.local.json",
}
EXCLUDED_SUFFIXES = {
    ".log",
    ".pyc",
    ".pyo",
    ".swp",
    ".swo",
    ".temp",
    ".tmp",
}


def is_source_file(path: Path) -> bool:
    if any(part in EXCLUDED_DIRS for part in path.parts):
        return False
    if path.name in EXCLUDED_FILENAMES:
        return False
    if path.name == ".env" or path.name.startswith(".env."):
        return False
    return path.suffix not in EXCLUDED_SUFFIXES


def iter_files(root: Path) -> list[Path]:
    files: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d not in EXCLUDED_DIRS)
        base = Path(dirpath)
        for filename in sorted(filenames):
            path = base / filename
            if path.is_file() and is_source_file(path.relative_to(root)):
                files.append(path)
    return sorted(files)


def validate_json(root: Path) -> list[str]:
    errors: list[str] = []
    for path in iter_files(root):
        if path.suffix != ".json":
            continue
        try:
            with path.open("r", encoding="utf-8") as handle:
                json.load(handle)
        except (OSError, UnicodeError, json.JSONDecodeError) as exc:
            errors.append(f"invalid JSON: {path.relative_to(root)}: {exc}")
    return errors


def validate_markdown_links(root: Path) -> list[str]:
    errors: list[str] = []
    for path in iter_files(root):
        if path.suffix != ".md":
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (OSError, UnicodeError) as exc:
            errors.append(f"cannot read Markdown: {path.relative_to(root)}: {exc}")
            continue
        for match in LOCAL_LINK.finditer(text):
            raw_target = match.group(1).split("#", 1)[0]
            if not raw_target:
                continue
            target = (path.parent / raw_target).resolve()
            if not target.exists():
                errors.append(
                    f"broken local link: {path.relative_to(root)} -> {match.group(1)}"
                )
    return errors


DEV_ONLY_REQUIRED_FILES = [
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    "llms.txt",
    "tools/sync_agent_docs.py",
]

COMMON_REQUIRED_FILES = [
    "LICENSE",
    "README.md",
    "SECURITY.md",
    "CONTRIBUTING.md",
    "CODE_OF_CONDUCT.md",
    "VISION.md",
    "REFERENCES.md",
    "IMPLEMENTATION_PLAN.md",
    "specs/002-replication-model.md",
    "specs/005-text-engine.md",
    "schemas/wire-protocol.cddl",
    "schemas/provider-manifest.schema.json",
    "schemas/release-export-manifest.json",
    "tests/conformance/vectors/replication-v1-cases.json",
    "tests/conformance/vectors/text-v1-cases.json",
    "tests/conformance/vectors/connector-digests-v1.json",
    "tools/generate_native_abi.py",
    "tools/build_apple_xcframework.py",
    "tools/export_release.py",
    "tools/test_release_export.py",
    "connectors/swiftui/include/arcanine_ffi.h",
    "connectors/swiftui/include/module.modulemap",
    "tools/oracle/verify.py",
]

MANDATORY_RELEASE_EXACT_EXCLUSIONS = {
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    "llms.txt",
    "tools/sync_agent_docs.py",
}
MANDATORY_RELEASE_PREFIX_EXCLUSIONS = {
    ".agents/",
    ".claude/",
    ".codex/",
    "briefs/",
    "docs/performance-runs/artifacts/",
}
MANDATORY_RELEASE_BASENAME_EXCLUSIONS = {
    ".DS_Store",
    "Thumbs.db",
    "settings.local.json",
}
MANDATORY_RELEASE_REQUIRED_FILES = {
    "LICENSE",
    "README.md",
    "SECURITY.md",
    "CONTRIBUTING.md",
    "CODE_OF_CONDUCT.md",
    "FILE_INDEX.txt",
    "schemas/release-export-manifest.json",
    "schemas/contract-versions.json",
    "schemas/native-abi-v1.json",
    "schemas/component-registry-official.json",
    "tools/validate_repo.py",
    "tools/generate_native_abi.py",
    "tools/oracle/verify.py",
    "tools/export_release.py",
}


def validate_license(root: Path) -> list[str]:
    license_path = root / "LICENSE"
    if not license_path.is_file():
        return ["missing required root LICENSE file"]
    try:
        text = license_path.read_text(encoding="utf-8")
    except (OSError, UnicodeError) as exc:
        return [f"cannot read LICENSE: {exc}"]
    errors: list[str] = []
    if "MIT License" not in text:
        errors.append("LICENSE must contain 'MIT License'")
    if "Francisco Ávila" not in text:
        errors.append("LICENSE must name copyright holder 'Francisco Ávila'")
    if "Permission is hereby granted, free of charge" not in text:
        errors.append("LICENSE must contain standard MIT License permission text")
    return errors


def _is_unique_nonempty_str_list(value: object) -> bool:
    if not isinstance(value, list):
        return False
    if not all(isinstance(item, str) and bool(item) and item == item.strip() for item in value):
        return False
    return len(value) == len(set(value))


def _is_valid_manifest_rel_path(item: str, *, trailing_slash: bool) -> bool:
    if not item or item != item.strip():
        return False
    if "\\" in item or item.startswith("/") or Path(item).is_absolute():
        return False
    if trailing_slash:
        if not item.endswith("/") or item == "/":
            return False
        body = item[:-1]
    else:
        if item.endswith("/"):
            return False
        body = item
    segments = body.split("/")
    return bool(segments) and all(seg not in ("", ".", "..") for seg in segments)


def validate_release_export_manifest_data(
    manifest: object,
    label: str = "schemas/release-export-manifest.json",
) -> tuple[dict[str, Any] | None, list[str]]:
    errors: list[str] = []
    if not isinstance(manifest, dict):
        return None, [f"{label}: top-level value must be a JSON object"]

    expected_keys = {
        "schema_version",
        "history_mode",
        "license",
        "excluded_exact_paths",
        "excluded_path_prefixes",
        "excluded_basenames",
        "required_release_files",
        "notes",
    }
    if set(manifest.keys()) != expected_keys:
        errors.append(
            f"{label}: top-level keys must match exact set {sorted(expected_keys)}"
        )

    schema_version = manifest.get("schema_version")
    if type(schema_version) is not int or schema_version != 1:
        errors.append(f"{label}: schema_version must be integer 1")

    if manifest.get("history_mode") != "squashed-commit-per-release":
        errors.append(
            f"{label}: history_mode must be 'squashed-commit-per-release'"
        )

    lic = manifest.get("license")
    expected_lic = {
        "spdx": "MIT",
        "file": "LICENSE",
        "copyright_holder": "Francisco Ávila",
    }
    if not isinstance(lic, dict) or lic != expected_lic:
        errors.append(f"{label}: license must be {expected_lic}")

    exact = manifest.get("excluded_exact_paths")
    if not _is_unique_nonempty_str_list(exact):
        errors.append(
            f"{label}: excluded_exact_paths must be a list of unique trimmed non-empty strings"
        )
    else:
        bad_exact = [item for item in exact if not _is_valid_manifest_rel_path(item, trailing_slash=False)]
        if bad_exact:
            errors.append(
                f"{label}: excluded_exact_paths contains invalid relative paths: {bad_exact}"
            )
        missing_exact = sorted(MANDATORY_RELEASE_EXACT_EXCLUSIONS - set(exact))
        if missing_exact:
            errors.append(
                f"{label}: excluded_exact_paths missing required entries: {missing_exact}"
            )

    prefixes = manifest.get("excluded_path_prefixes")
    if not _is_unique_nonempty_str_list(prefixes):
        errors.append(
            f"{label}: excluded_path_prefixes must be a list of unique trimmed non-empty strings"
        )
    else:
        bad_prefixes = [item for item in prefixes if not _is_valid_manifest_rel_path(item, trailing_slash=True)]
        if bad_prefixes:
            errors.append(
                f"{label}: excluded_path_prefixes contains invalid prefixes: {bad_prefixes}"
            )
        missing_prefixes = sorted(MANDATORY_RELEASE_PREFIX_EXCLUSIONS - set(prefixes))
        if missing_prefixes:
            errors.append(
                f"{label}: excluded_path_prefixes missing required entries: {missing_prefixes}"
            )

    basenames = manifest.get("excluded_basenames")
    if not _is_unique_nonempty_str_list(basenames):
        errors.append(
            f"{label}: excluded_basenames must be a list of unique trimmed non-empty strings"
        )
    else:
        bad_basenames = [
            item for item in basenames if "/" in item or "\\" in item or item in (".", "..")
        ]
        if bad_basenames:
            errors.append(
                f"{label}: excluded_basenames contains invalid basenames: {bad_basenames}"
            )
        missing_basenames = sorted(MANDATORY_RELEASE_BASENAME_EXCLUSIONS - set(basenames))
        if missing_basenames:
            errors.append(
                f"{label}: excluded_basenames missing required entries: {missing_basenames}"
            )

    required_files = manifest.get("required_release_files")
    if not _is_unique_nonempty_str_list(required_files):
        errors.append(
            f"{label}: required_release_files must be a list of unique trimmed non-empty strings"
        )
    else:
        bad_req = [item for item in required_files if not _is_valid_manifest_rel_path(item, trailing_slash=False)]
        if bad_req:
            errors.append(
                f"{label}: required_release_files contains invalid relative paths: {bad_req}"
            )
        missing_req = sorted(MANDATORY_RELEASE_REQUIRED_FILES - set(required_files))
        if missing_req:
            errors.append(
                f"{label}: required_release_files missing required entries: {missing_req}"
            )

    notes = manifest.get("notes")
    if not isinstance(notes, str) or not notes.strip():
        errors.append(f"{label}: notes must be a non-empty string")

    return (manifest if not errors else None), errors


def validate_release_export_manifest(root: Path) -> tuple[dict[str, Any] | None, list[str]]:
    manifest_rel = Path("schemas/release-export-manifest.json")
    manifest_path = root / manifest_rel
    if not manifest_path.is_file():
        return None, [f"missing required file: {manifest_rel.as_posix()}"]
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        return None, [f"{manifest_rel.as_posix()}: invalid JSON: {exc}"]
    return validate_release_export_manifest_data(manifest, manifest_rel.as_posix())


NESTED_EXCLUDED_DIR_SEGMENTS = {
    ".agents",
    ".claude",
    ".codex",
}


def match_release_exclusion(rel_posix: str, manifest: dict[str, Any]) -> str | None:
    raw = rel_posix.replace("\\", "/")
    if not raw:
        return None
    if raw.startswith("/"):
        return f"unsafe absolute path '{rel_posix}'"
    norm = posixpath.normpath(raw)
    if norm == ".":
        return None
    if norm == ".." or norm.startswith("../") or norm.startswith("/"):
        return f"unsafe path traversal '{rel_posix}'"

    norm_lower = norm.lower()
    exact_map = {item.lower(): item for item in manifest["excluded_exact_paths"]}
    if norm_lower in exact_map:
        return f"excluded exact path '{exact_map[norm_lower]}'"

    for prefix in manifest["excluded_path_prefixes"]:
        prefix_lower = prefix.lower()
        bare_lower = prefix_lower.rstrip("/")
        if norm_lower == bare_lower or norm_lower.startswith(prefix_lower):
            return f"excluded path prefix '{prefix}'"

    parts = norm.split("/")
    for seg in parts:
        if seg.lower() in NESTED_EXCLUDED_DIR_SEGMENTS:
            return f"excluded nested directory segment '{seg}'"

    name = parts[-1]
    name_lower = name.lower()
    basename_map = {item.lower(): item for item in manifest["excluded_basenames"]}
    if name_lower in basename_map:
        return f"excluded basename '{basename_map[name_lower]}'"
    if name_lower == ".env" or name_lower.startswith(".env."):
        return f"excluded local environment file '{name}'"
    return None


RELEASE_WALK_SKIP_DIRS = {
    ".git",
    ".build",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
}


def _clean_git_env() -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env["GIT_CONFIG_GLOBAL"] = os.devnull
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    env["GIT_TERMINAL_PROMPT"] = "0"
    env["LC_ALL"] = "C"
    return env


RELEASE_CONTENT_LEAK_TOKENS = (
    "/Users/",
    "/.codex/",
    "/.claude/",
    "MacBookPro18,2",
    "1Password",
    "arqc-sales",
    "framer-project-",
)
RELEASE_CONTENT_SCAN_SKIP_PATHS = {
    "tools/validate_repo.py",
    "tools/test_release_export.py",
}
RELEASE_CONTENT_BINARY_SUFFIXES = {
    ".a",
    ".car",
    ".gz",
    ".icns",
    ".ico",
    ".jpg",
    ".jpeg",
    ".o",
    ".pdf",
    ".png",
    ".wasm",
    ".zip",
}


def validate_release_tree_exclusions(root: Path, manifest: dict[str, Any]) -> list[str]:
    errors: list[str] = []

    # 1. Full filesystem tree scan (never hiding .claude/.agents/.codex/briefs/etc., rejecting all symlinks)
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        rel_dir = Path(dirpath).relative_to(root)
        kept_dirnames: list[str] = []
        for dirname in sorted(dirnames):
            full_path = os.path.join(dirpath, dirname)
            rel_posix = (rel_dir / dirname).as_posix()
            if os.path.islink(full_path):
                errors.append(f"release-tree symlink: {rel_posix}")
                continue
            if dirname in RELEASE_WALK_SKIP_DIRS:
                continue
            reason = match_release_exclusion(rel_posix, manifest)
            if reason is not None:
                errors.append(f"release-tree filesystem leak: {rel_posix} ({reason})")
                continue
            kept_dirnames.append(dirname)
        dirnames[:] = kept_dirnames
        for filename in sorted(filenames):
            full_path = os.path.join(dirpath, filename)
            rel_posix = (rel_dir / filename).as_posix()
            if os.path.islink(full_path):
                errors.append(f"release-tree symlink: {rel_posix}")
                continue
            reason = match_release_exclusion(rel_posix, manifest)
            if reason is not None:
                errors.append(f"release-tree filesystem leak: {rel_posix} ({reason})")
                continue
            if (
                rel_posix not in RELEASE_CONTENT_SCAN_SKIP_PATHS
                and Path(filename).suffix.lower() not in RELEASE_CONTENT_BINARY_SUFFIXES
            ):
                try:
                    raw_bytes = Path(full_path).read_bytes()
                except OSError:
                    raw_bytes = b""
                if b"\x00" not in raw_bytes[:8192]:
                    text = raw_bytes.decode("utf-8", errors="ignore")
                    for token in RELEASE_CONTENT_LEAK_TOKENS:
                        if token in text:
                            errors.append(
                                f"release-tree content leak: {rel_posix} contains forbidden private token {token!r}"
                            )

    # 2. FILE_INDEX.txt scan
    index_path = root / "FILE_INDEX.txt"
    if index_path.is_file():
        for line in index_path.read_text(encoding="utf-8").splitlines():
            entry = line.strip()
            if not entry:
                continue
            reason = match_release_exclusion(entry, manifest)
            if reason is not None:
                errors.append(f"release-tree FILE_INDEX.txt leak: {entry} ({reason})")

    # 3. Git tracked files and complete commit history scan (when .git is present)
    if (root / ".git").exists() and not (root / ".git").is_symlink():
        git_env = _clean_git_env()
        ls_proc = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z"],
            env=git_env,
            capture_output=True,
            check=False,
        )
        if ls_proc.returncode != 0:
            detail = ls_proc.stderr.decode("utf-8", errors="replace").strip()
            errors.append(f"release-tree git ls-files failed: {detail}")
        else:
            for raw_entry in ls_proc.stdout.split(b"\0"):
                if not raw_entry:
                    continue
                entry = raw_entry.decode("utf-8", errors="surrogateescape")
                reason = match_release_exclusion(entry, manifest)
                if reason is not None:
                    errors.append(f"release-tree git ls-files leak: {entry} ({reason})")

        head_proc = subprocess.run(
            ["git", "-C", str(root), "rev-parse", "--verify", "--quiet", "HEAD"],
            env=git_env,
            capture_output=True,
            check=False,
        )
        has_head = head_proc.returncode == 0
        refs_proc = subprocess.run(
            ["git", "-C", str(root), "for-each-ref", "--count=1"],
            env=git_env,
            capture_output=True,
            check=False,
        )
        has_refs = refs_proc.returncode == 0 and bool(refs_proc.stdout.strip())

        if has_head or has_refs:
            log_cmd = ["git", "-C", str(root), "log", "-m", "--all"]
            if has_head:
                log_cmd.append("HEAD")
            log_cmd.extend(["--name-only", "-z", "--pretty=format:"])
            log_proc = subprocess.run(
                log_cmd,
                env=git_env,
                capture_output=True,
                check=False,
            )
            if log_proc.returncode != 0:
                detail = log_proc.stderr.decode("utf-8", errors="replace").strip()
                errors.append(f"release-tree git log failed: {detail}")
            else:
                seen_history_leaks: set[str] = set()
                for raw_entry in log_proc.stdout.split(b"\0"):
                    cleaned = raw_entry.strip(b"\r\n")
                    if not cleaned:
                        continue
                    entry = cleaned.decode("utf-8", errors="surrogateescape")
                    if entry in seen_history_leaks:
                        continue
                    reason = match_release_exclusion(entry, manifest)
                    if reason is not None:
                        seen_history_leaks.add(entry)
                        errors.append(f"release-tree git history leak: {entry} ({reason})")

    return errors


def validate_required_files(
    root: Path,
    *,
    release_tree: bool = False,
    manifest: dict[str, Any] | None = None,
) -> list[str]:
    required: list[str] = list(COMMON_REQUIRED_FILES)
    if release_tree:
        if manifest is not None:
            for item in manifest.get("required_release_files", []):
                if item not in required:
                    required.append(item)
    else:
        required = DEV_ONLY_REQUIRED_FILES + required
    return [f"missing required file: {item}" for item in required if not (root / item).is_file()]


def _is_exact_unique_str_list(value: object, expected: set[str]) -> bool:
    if not isinstance(value, list) or not all(isinstance(item, str) for item in value):
        return False
    return len(value) == len(set(value)) and set(value) == expected


def validate_provider_manifest_schema(root: Path) -> list[str]:
    """Structural JSON Schema check for schemas/provider-manifest.schema.json (RP8)."""
    schema_rel = Path("schemas/provider-manifest.schema.json")
    schema_path = root / schema_rel
    if not schema_path.is_file():
        return []
    try:
        schema = json.loads(schema_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return []

    errors: list[str] = []
    if not isinstance(schema, dict):
        return [f"{schema_rel.as_posix()}: top-level schema must be a JSON object"]
    if schema.get("$schema") != "https://json-schema.org/draft/2020-12/schema":
        errors.append(f"{schema_rel.as_posix()}: expected Draft 2020-12 $schema URI")
    if schema.get("type") != "object" or schema.get("additionalProperties") is not False:
        errors.append(f"{schema_rel.as_posix()}: root must be a closed object schema")
    if not _is_exact_unique_str_list(
        schema.get("required"), {"provider_id", "version", "capabilities"}
    ):
        errors.append(
            f"{schema_rel.as_posix()}: required keys must be unique list of provider_id, version, capabilities"
        )
    props = schema.get("properties")
    if not isinstance(props, dict):
        errors.append(f"{schema_rel.as_posix()}: missing properties object")
        return errors
    expected_root_props = {
        "provider_id",
        "version",
        "capabilities",
        "configuration_schema",
        "migration_bundle",
        "conformance_version",
    }
    if set(props.keys()) != expected_root_props:
        errors.append(
            f"{schema_rel.as_posix()}: root properties must match exact key set {sorted(expected_root_props)}"
        )
    for key, expected_type in (
        ("provider_id", "string"),
        ("version", "string"),
        ("configuration_schema", "object"),
        ("migration_bundle", "string"),
        ("conformance_version", "string"),
    ):
        prop = props.get(key)
        if not isinstance(prop, dict) or prop.get("type") != expected_type:
            errors.append(f"{schema_rel.as_posix()}: property '{key}' must have type '{expected_type}'")
    caps = props.get("capabilities")
    if (
        not isinstance(caps, dict)
        or caps.get("type") != "object"
        or caps.get("additionalProperties") is not False
        or not _is_exact_unique_str_list(
            caps.get("required"), {"atomic_append", "idempotent_append", "snapshot_cas"}
        )
        or not isinstance(caps.get("properties"), dict)
    ):
        errors.append(f"{schema_rel.as_posix()}: invalid capabilities subschema")
    else:
        cap_props = caps["properties"]
        expected_cap_props = {
            "atomic_append",
            "idempotent_append",
            "snapshot_cas",
            "identity",
            "blob_storage",
            "change_notifications",
        }
        if set(cap_props.keys()) != expected_cap_props:
            errors.append(
                f"{schema_rel.as_posix()}: capabilities.properties must match exact key set {sorted(expected_cap_props)}"
            )
        for req_cap in ("atomic_append", "idempotent_append", "snapshot_cas"):
            v = cap_props.get(req_cap)
            if not (isinstance(v, dict) and list(v.keys()) == ["const"] and v["const"] is True):
                errors.append(
                    f"{schema_rel.as_posix()}: capabilities.{req_cap} must be {{'const': true}}"
                )
        for opt_cap in ("identity", "blob_storage", "change_notifications"):
            v = cap_props.get(opt_cap)
            if not (isinstance(v, dict) and list(v.keys()) == ["type"] and v["type"] == "boolean"):
                errors.append(
                    f"{schema_rel.as_posix()}: capabilities.{opt_cap} must be {{'type': 'boolean'}}"
                )
    return errors


# RM7a (SW3): the SwiftUI connector links the static CArca9FFI.xcframework. The dlopen loader,
# its generated symbol table, and the C source target that held them must never come back.
FORBIDDEN_PATHS = [
    "connectors/swiftui/Sources/CArcaNineFFI",
    "connectors/swiftui/Sources/CArca9FFI",
]
FORBIDDEN_FILENAMES = {"loader.c", "arca_loader_generated.inc"}


def validate_forbidden_files(root: Path) -> list[str]:
    errors = [
        f"forbidden path exists: {item} (the connector links CArca9FFI.xcframework)"
        for item in FORBIDDEN_PATHS
        if (root / item).exists()
    ]
    for path in iter_files(root):
        if path.name in FORBIDDEN_FILENAMES:
            errors.append(
                f"forbidden file exists: {path.relative_to(root).as_posix()} "
                "(the dlopen loader was removed in RM7a)"
            )
    return errors


def validate_generated_native_abi(root: Path) -> list[str]:
    generator = root / "tools" / "generate_native_abi.py"
    if not generator.is_file():
        return ["missing native ABI generator: tools/generate_native_abi.py"]
    proc = subprocess.run(
        [sys.executable, "-B", str(generator), "--check", "--root", str(root)],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip()
        return [f"native ABI artifacts out of sync: {detail}"]
    return []


def validate_mirrored_files(root: Path) -> list[str]:
    errors: list[str] = []
    for source, mirror in MIRRORED_FILES:
        source_path = root / source
        mirror_path = root / mirror
        if not source_path.is_file() or not mirror_path.is_file():
            missing = source if not source_path.is_file() else mirror
            errors.append(f"missing mirrored file: {missing}")
            continue
        if source_path.read_bytes() != mirror_path.read_bytes():
            errors.append(f"mirrored file is out of sync: {mirror} differs from {source}")
    return errors


def extract_agent_sync_block(path: Path) -> str:
    text = path.read_text(encoding="utf-8")
    begin_marker = "<!-- BEGIN:agent-sync -->"
    end_marker = "<!-- END:agent-sync -->"
    begin = text.find(begin_marker)
    end = text.find(end_marker)
    if begin == -1 or end == -1 or end < begin:
        raise ValueError("missing or invalid agent-sync markers")
    return text[begin : end + len(end_marker)].rstrip() + "\n"


def validate_agent_doc_sync(root: Path) -> list[str]:
    peers = ["llms.txt", "AGENTS.md", "GEMINI.md", "CLAUDE.md"]
    errors: list[str] = []
    expected: str | None = None
    expected_name = peers[0]

    for name in peers:
        path = root / name
        if not path.is_file():
            errors.append(f"missing agent instruction peer: {name}")
            continue
        try:
            block = extract_agent_sync_block(path)
        except (OSError, UnicodeError, ValueError) as exc:
            errors.append(f"invalid agent instruction peer: {name}: {exc}")
            continue
        if expected is None:
            expected = block
            expected_name = name
        elif block != expected:
            errors.append(f"agent instruction peer is out of sync: {name} differs from {expected_name}")

    return errors


def write_index(root: Path) -> None:
    paths = [path.relative_to(root).as_posix() for path in iter_files(root)]
    (root / "FILE_INDEX.txt").write_text("\n".join(paths) + "\n", encoding="utf-8")


ORACLE_PACKAGE = "collab-text-oracle"
# Normal dependencies the oracle crate may have (RM4.2 item 2). Nothing else.
ORACLE_NORMAL_DEPENDENCIES = {"collab-codec", "collab-text", "collab-types"}
ORACLE_SOURCE_FORBIDDEN_TOKENS = ("RunCompressedTextState", "run_compressed", "ProductionTextState")


def validate_oracle_reachability(root: Path) -> list[str]:
    """RM4.2 items 2 and 3: the dev-only text oracle must stay out of every build path.

    One metadata read, with no registry access (``cargo metadata --no-deps`` lists the
    dependencies each workspace package declares, with its kind, target, and optional
    flag, whether or not a feature enables it). Checks: (1) no workspace package other
    than the oracle declares any dependency on it, in any kind, for any target, optional
    or not, so collab-text cannot reach it and nothing has it as a dependent, dev edges
    included; (2) the oracle's normal dependencies are the fixed set above, and it has no
    dev or build dependencies; (3) its library source (src/) does not reference the
    production run-compressed model. The differential tests in tests/ do reference it,
    by design, so the source rule covers src/ only.
    """
    errors: list[str] = []
    manifest = root / "runtime" / "Cargo.toml"
    try:
        metadata = subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--manifest-path", str(manifest)],
            capture_output=True,
            text=True,
            check=False,
        )
    except FileNotFoundError:
        return ["cargo is not available; the oracle reachability check cannot run"]
    if metadata.returncode != 0:
        return [f"oracle reachability: metadata failed: {metadata.stderr.strip()[:300]}"]

    packages = json.loads(metadata.stdout)["packages"]
    for package in packages:
        if package["name"] == ORACLE_PACKAGE:
            continue
        for dependency in package["dependencies"]:
            if dependency["name"] != ORACLE_PACKAGE:
                continue
            kind = dependency.get("kind") or "normal"
            target = dependency.get("target") or "all targets"
            optional = ", optional" if dependency.get("optional") else ""
            errors.append(
                f"oracle reachability: {package['name']} declares a {kind} dependency on "
                f"{ORACLE_PACKAGE} ({target}{optional})"
            )

    oracle = [package for package in packages if package["name"] == ORACLE_PACKAGE]
    if len(oracle) != 1:
        errors.append(f"oracle reachability: expected one {ORACLE_PACKAGE} package in the workspace")
        return errors
    kinds: dict[str, set[str]] = {}
    for dependency in oracle[0]["dependencies"]:
        kinds.setdefault(dependency.get("kind") or "normal", set()).add(dependency["name"])
    if kinds.get("normal", set()) != ORACLE_NORMAL_DEPENDENCIES:
        errors.append(
            f"oracle reachability: {ORACLE_PACKAGE} normal dependencies are "
            f"{sorted(kinds.get('normal', set()))}, expected {sorted(ORACLE_NORMAL_DEPENDENCIES)}"
        )
    if kinds.get("dev") or kinds.get("build"):
        errors.append(f"oracle reachability: {ORACLE_PACKAGE} must not declare dev or build dependencies")

    source_root = root / "runtime" / "crates" / ORACLE_PACKAGE / "src"
    for path in sorted(source_root.rglob("*.rs")):
        # Comments may name the production model; only code can share its logic.
        code = "\n".join(
            line for line in path.read_text(encoding="utf-8").splitlines() if not line.lstrip().startswith("//")
        )
        for token in ORACLE_SOURCE_FORBIDDEN_TOKENS:
            if token in code:
                errors.append(
                    f"oracle reachability: {path.relative_to(root).as_posix()} references {token}; "
                    "the oracle library must not share production text logic"
                )
    return errors


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root",
    )
    parser.add_argument("--update-index", action="store_true")
    parser.add_argument(
        "--release-tree",
        action="store_true",
        help="validate an exported release repository tree against schemas/release-export-manifest.json",
    )
    args = parser.parse_args()

    root = args.root.resolve()
    if args.update_index:
        write_index(root)

    errors: list[str] = []
    errors.extend(validate_license(root))
    manifest, manifest_errors = validate_release_export_manifest(root)
    errors.extend(manifest_errors)
    errors.extend(validate_required_files(root, release_tree=args.release_tree, manifest=manifest))
    errors.extend(validate_forbidden_files(root))
    errors.extend(validate_json(root))
    errors.extend(validate_provider_manifest_schema(root))
    errors.extend(validate_markdown_links(root))
    if args.release_tree:
        if manifest is not None:
            errors.extend(validate_release_tree_exclusions(root, manifest))
    else:
        errors.extend(validate_agent_doc_sync(root))
    errors.extend(validate_mirrored_files(root))
    errors.extend(validate_generated_native_abi(root))
    errors.extend(validate_oracle_reachability(root))

    index_path = root / "FILE_INDEX.txt"
    actual = [path.relative_to(root).as_posix() for path in iter_files(root)]
    if not index_path.is_file():
        errors.append("missing FILE_INDEX.txt; run tools/validate_repo.py --update-index")
    else:
        indexed = index_path.read_text(encoding="utf-8").splitlines()
        if indexed != actual:
            errors.append("FILE_INDEX.txt is stale; run tools/validate_repo.py --update-index")

    if errors:
        for error in errors:
            print(f"ERROR: {error}", file=sys.stderr)
        return 1

    mode_label = "release tree" if args.release_tree else "repository"
    print(f"OK: {len(actual)} files indexed ({mode_label}); JSON and local Markdown links valid")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
