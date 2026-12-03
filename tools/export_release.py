#!/usr/bin/env python3
"""Deterministic release repository exporter for Arca-9 (RM9).

Exports a clean release tree from a git ref (default: HEAD) or from the current
working tree (--from-working-tree), excluding every path declared in
schemas/release-export-manifest.json plus local/secret environment files,
preserving executable file modes, regenerating FILE_INDEX.txt, optionally
initializing a single squashed-commit git repository with zero remotes, and
verifying the exported tree with validate_repo.py --release-tree,
generate_native_abi.py --check, tools/oracle/verify.py --no-mutation-check,
and (when .git exists) empty-tree git diff --check.

Uses only the Python standard library. Never creates git remotes or pushes.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path
from typing import Any

sys.dont_write_bytecode = True

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import validate_repo  # noqa: E402

MANIFEST_REL = "schemas/release-export-manifest.json"
DEFAULT_COMMIT_AUTHOR_NAME = "Arca-9 Release"
DEFAULT_COMMIT_AUTHOR_EMAIL = "release@arca9.local"


def _clean_git_env(*, commit_date: str | None = None) -> dict[str, str]:
    """Return an isolated environment stripped of inherited GIT_* settings."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env["GIT_CONFIG_GLOBAL"] = os.devnull
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    env["GIT_TERMINAL_PROMPT"] = "0"
    env["LC_ALL"] = "C"
    if commit_date is not None:
        env["GIT_AUTHOR_NAME"] = DEFAULT_COMMIT_AUTHOR_NAME
        env["GIT_AUTHOR_EMAIL"] = DEFAULT_COMMIT_AUTHOR_EMAIL
        env["GIT_AUTHOR_DATE"] = commit_date
        env["GIT_COMMITTER_NAME"] = DEFAULT_COMMIT_AUTHOR_NAME
        env["GIT_COMMITTER_EMAIL"] = DEFAULT_COMMIT_AUTHOR_EMAIL
        env["GIT_COMMITTER_DATE"] = commit_date
    return env


def _run(
    args: list[str],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    text: bool = True,
) -> subprocess.CompletedProcess[Any]:
    return subprocess.run(
        args,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=text,
        check=False,
    )


def _resolve_source_repo(raw_source: Path) -> Path:
    if not raw_source.exists() or not raw_source.is_dir():
        raise RuntimeError(f"--source does not exist or is not a directory: {raw_source}")
    resolved = raw_source.resolve()
    top_proc = _run(
        ["git", "-C", str(resolved), "rev-parse", "--show-toplevel"],
        env=_clean_git_env(),
    )
    if top_proc.returncode != 0 or not top_proc.stdout.strip():
        detail = top_proc.stderr.strip()
        raise RuntimeError(f"--source is not inside a git repository: {resolved} ({detail})")
    return Path(top_proc.stdout.strip()).resolve()


def _load_manifest_from_ref(source: Path, ref: str) -> dict[str, Any]:
    git_env = _clean_git_env()
    verify_proc = _run(
        ["git", "-C", str(source), "rev-parse", "--verify", "--quiet", f"{ref}^{{tree}}"],
        env=git_env,
    )
    if verify_proc.returncode != 0:
        detail = verify_proc.stderr.strip() or f"unknown ref '{ref}'"
        raise RuntimeError(f"invalid git ref '{ref}': {detail}")

    proc = _run(["git", "-C", str(source), "show", f"{ref}:{MANIFEST_REL}"], env=git_env)
    if proc.returncode != 0:
        raise RuntimeError(
            f"failed to read {MANIFEST_REL} from ref '{ref}': {proc.stderr.strip()}"
        )
    try:
        raw_manifest = json.loads(proc.stdout)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"invalid JSON in {ref}:{MANIFEST_REL}: {exc}") from exc
    manifest, errors = validate_repo.validate_release_export_manifest_data(
        raw_manifest, f"{ref}:{MANIFEST_REL}"
    )
    if errors or manifest is None:
        raise RuntimeError(
            "invalid release export manifest:\n" + "\n".join(f"  - {e}" for e in errors)
        )
    return manifest


def _load_manifest_from_working_tree(source: Path) -> dict[str, Any]:
    manifest, errors = validate_repo.validate_release_export_manifest(source)
    if errors or manifest is None:
        raise RuntimeError(
            "invalid release export manifest:\n" + "\n".join(f"  - {e}" for e in errors)
        )
    return manifest


def _validate_output_safety(source: Path, raw_output: Path, *, force: bool) -> Path:
    """Validate --output path without modifying or deleting anything on disk."""
    if raw_output.is_symlink():
        raise RuntimeError(f"refusing to use symlink as --output path: {raw_output}")

    dest = raw_output.resolve()

    forbidden_targets: set[Path] = {
        Path("/").resolve(),
        Path.home().resolve(),
    }
    for cand in ("/tmp", "/var/tmp", "/private/tmp", "/private/var/tmp"):
        p = Path(cand)
        forbidden_targets.add(p)
        if p.exists():
            forbidden_targets.add(p.resolve())

    if dest.parent == dest or dest in forbidden_targets:
        raise RuntimeError(f"refusing to write release export to critical directory: {dest}")

    if dest == source or source in dest.parents or dest in source.parents:
        raise RuntimeError(
            f"refusing to write release export inside or overlapping source repository: "
            f"source={source}, output={dest}"
        )

    if dest.exists():
        if not dest.is_dir():
            raise RuntimeError(f"output path exists and is not a directory: {dest}")
        if any(dest.iterdir()) and not force:
            raise RuntimeError(
                f"output directory is not empty: {dest} (pass --force to replace it)"
            )

    return dest


def _prepare_output_dir(dest: Path, *, force: bool) -> None:
    if dest.exists():
        if any(dest.iterdir()):
            if not force:
                raise RuntimeError(
                    f"output directory is not empty: {dest} (pass --force to replace it)"
                )
            shutil.rmtree(dest)
    dest.mkdir(parents=True, exist_ok=True)


def _safe_dest_path(dest: Path, rel_posix: str) -> Path:
    if not rel_posix or rel_posix.startswith("/") or "\\" in rel_posix:
        raise RuntimeError(f"unsafe relative export path: {rel_posix!r}")
    parts = rel_posix.split("/")
    if any(part in ("", ".", "..") for part in parts):
        raise RuntimeError(f"unsafe relative export path: {rel_posix!r}")
    target = (dest / rel_posix).resolve()
    if not target.is_relative_to(dest):
        raise RuntimeError(f"export path escapes output directory: {rel_posix!r}")
    return target


def _plan_export_from_ref(
    source: Path,
    ref: str,
    dest: Path,
    manifest: dict[str, Any],
) -> tuple[list[tuple[str, str, str]], str]:
    git_env = _clean_git_env()
    ls_proc = _run(
        ["git", "-C", str(source), "ls-tree", "-r", "-z", "--full-tree", ref],
        env=git_env,
        text=False,
    )
    if ls_proc.returncode != 0:
        detail = ls_proc.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"git ls-tree failed for ref '{ref}': {detail}")

    required_set = set(manifest.get("required_release_files", []))
    entries: list[tuple[str, str, str]] = []
    for raw_record in ls_proc.stdout.split(b"\0"):
        if not raw_record:
            continue
        meta_bytes, path_bytes = raw_record.split(b"\t", 1)
        meta_parts = meta_bytes.decode("ascii").split(" ")
        if len(meta_parts) != 3:
            raise RuntimeError(f"unexpected git ls-tree entry: {meta_bytes!r}")
        mode, obj_type, sha = meta_parts
        rel_posix = path_bytes.decode("utf-8")
        if rel_posix == "FILE_INDEX.txt":
            continue
        if validate_repo.match_release_exclusion(rel_posix, manifest) is not None:
            continue
        if mode == "120000":
            raise RuntimeError(f"unsupported symlink in git ref '{ref}': '{rel_posix}'")
        if mode == "160000" or obj_type != "blob":
            raise RuntimeError(
                f"unsupported git tree entry (mode={mode}, type={obj_type}) in ref '{ref}': '{rel_posix}'"
            )
        if rel_posix not in required_set and not validate_repo.is_source_file(Path(rel_posix)):
            continue
        if mode not in ("100644", "100755"):
            raise RuntimeError(f"unsupported git tree mode '{mode}' for '{rel_posix}'")
        _safe_dest_path(dest, rel_posix)
        entries.append((rel_posix, mode, sha))

    entries.sort(key=lambda item: item[0])

    date_proc = _run(["git", "-C", str(source), "show", "-s", "--format=%cI", ref], env=git_env)
    commit_date = (
        date_proc.stdout.strip()
        if date_proc.returncode == 0 and date_proc.stdout.strip()
        else "2026-01-01T00:00:00Z"
    )
    return entries, commit_date


def _write_export_from_ref(
    source: Path,
    dest: Path,
    entries: list[tuple[str, str, str]],
) -> None:
    # Stream blobs lockstep (write 1 SHA + flush, then read header/payload/\n)
    # so stdin/stdout pipes can never deadlock regardless of repository size.
    cat_proc = subprocess.Popen(
        ["git", "-C", str(source), "cat-file", "--batch"],
        env=_clean_git_env(),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    assert cat_proc.stdin is not None and cat_proc.stdout is not None and cat_proc.stderr is not None
    try:
        for rel_posix, mode, sha in entries:
            cat_proc.stdin.write((sha + "\n").encode("ascii"))
            cat_proc.stdin.flush()

            header = cat_proc.stdout.readline()
            if not header:
                raise RuntimeError(
                    f"unexpected EOF from git cat-file while reading {rel_posix} ({sha})"
                )
            parts = header.decode("ascii").strip().split(" ")
            if len(parts) != 3 or parts[1] != "blob":
                raise RuntimeError(f"git cat-file failed for {rel_posix} ({sha}): {header!r}")
            size = int(parts[2])
            payload = cat_proc.stdout.read(size)
            if len(payload) != size:
                raise RuntimeError(
                    f"short read from git cat-file for {rel_posix}: expected {size}, got {len(payload)}"
                )
            trailing = cat_proc.stdout.read(1)
            if trailing != b"\n":
                raise RuntimeError(f"malformed git cat-file delimiter after {rel_posix}")

            target = _safe_dest_path(dest, rel_posix)
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(payload)
            os.chmod(target, 0o755 if mode == "100755" else 0o644)

        cat_proc.stdin.close()
        stderr_bytes = cat_proc.stderr.read()
        ret = cat_proc.wait()
        if ret != 0:
            raise RuntimeError(
                f"git cat-file --batch exited with {ret}: {stderr_bytes.decode('utf-8', errors='replace')}"
            )
    finally:
        if cat_proc.poll() is None:
            cat_proc.kill()
            cat_proc.wait()


def _plan_export_from_working_tree(
    source: Path,
    dest: Path,
    manifest: dict[str, Any],
) -> tuple[list[str], str]:
    git_env = _clean_git_env()
    ls_proc = _run(
        ["git", "-C", str(source), "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        env=git_env,
        text=False,
    )
    if ls_proc.returncode != 0:
        detail = ls_proc.stderr.decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"git ls-files failed on working tree: {detail}")

    required_set = set(manifest.get("required_release_files", []))
    rel_paths: list[str] = []
    seen: set[str] = set()
    for raw_entry in ls_proc.stdout.split(b"\0"):
        if not raw_entry:
            continue
        rel_posix = raw_entry.decode("utf-8")
        if rel_posix in seen or rel_posix == "FILE_INDEX.txt":
            continue
        seen.add(rel_posix)
        if validate_repo.match_release_exclusion(rel_posix, manifest) is not None:
            continue
        rel_path = Path(rel_posix)
        if any(part in validate_repo.EXCLUDED_DIRS for part in rel_path.parts):
            continue
        src_path = source / rel_posix
        if src_path.is_symlink():
            raise RuntimeError(f"unsupported symlink in working tree: '{rel_posix}'")
        if src_path.is_dir():
            raise RuntimeError(f"unsupported directory/submodule entry in working tree: '{rel_posix}'")
        if not src_path.is_file():
            continue
        if rel_posix not in required_set and not validate_repo.is_source_file(rel_path):
            continue
        _safe_dest_path(dest, rel_posix)
        rel_paths.append(rel_posix)

    rel_paths.sort()

    date_proc = _run(["git", "-C", str(source), "show", "-s", "--format=%cI", "HEAD"], env=git_env)
    commit_date = (
        date_proc.stdout.strip()
        if date_proc.returncode == 0 and date_proc.stdout.strip()
        else "2026-01-01T00:00:00Z"
    )
    return rel_paths, commit_date


def _write_export_from_working_tree(
    source: Path,
    dest: Path,
    rel_paths: list[str],
) -> None:
    for rel_posix in rel_paths:
        src_path = source / rel_posix
        dst_path = _safe_dest_path(dest, rel_posix)
        dst_path.parent.mkdir(parents=True, exist_ok=True)
        dst_path.write_bytes(src_path.read_bytes())
        is_exec = (stat.S_IMODE(src_path.stat().st_mode) & 0o111) != 0
        os.chmod(dst_path, 0o755 if is_exec else 0o644)


def _regenerate_release_index(dest: Path) -> None:
    proc = _run(
        [
            sys.executable,
            "-B",
            str(dest / "tools" / "validate_repo.py"),
            "--root",
            str(dest),
            "--release-tree",
            "--update-index",
        ],
        env=_clean_git_env(),
    )
    if proc.returncode != 0:
        raise RuntimeError(
            "failed to regenerate and validate release FILE_INDEX.txt:\n"
            f"{proc.stdout}{proc.stderr}"
        )


def _init_squashed_git_repo(dest: Path, version_label: str, commit_date: str) -> str:
    git_env = _clean_git_env(commit_date=commit_date)
    commands = [
        ["git", "-C", str(dest), "init", "--template=", "-b", "main"],
        ["git", "-C", str(dest), "add", "--all"],
        [
            "git",
            "-C",
            str(dest),
            "commit",
            "--no-verify",
            "--no-gpg-sign",
            "-m",
            f"Arca-9 release {version_label}",
        ],
    ]
    for cmd in commands:
        proc = _run(cmd, env=git_env)
        if proc.returncode != 0:
            raise RuntimeError(f"{' '.join(cmd)} failed:\n{proc.stdout}{proc.stderr}")

    probe_env = _clean_git_env()
    remote_proc = _run(["git", "-C", str(dest), "remote"], env=probe_env)
    if remote_proc.returncode != 0 or remote_proc.stdout.strip():
        raise RuntimeError("unexpected git remote found in freshly initialized release repo")

    count_proc = _run(["git", "-C", str(dest), "rev-list", "--count", "HEAD"], env=probe_env)
    if count_proc.returncode != 0 or count_proc.stdout.strip() != "1":
        raise RuntimeError(
            f"expected exactly 1 squashed commit in release repo, got: {count_proc.stdout.strip()}"
        )

    sha_proc = _run(["git", "-C", str(dest), "rev-parse", "HEAD"], env=probe_env)
    if sha_proc.returncode != 0:
        raise RuntimeError(f"git rev-parse HEAD failed: {sha_proc.stderr}")
    return sha_proc.stdout.strip()


def _verify_export(dest: Path) -> None:
    clean_env = _clean_git_env()
    checks = [
        (
            "validate_repo --release-tree",
            [
                sys.executable,
                "-B",
                str(dest / "tools" / "validate_repo.py"),
                "--root",
                str(dest),
                "--release-tree",
            ],
        ),
        (
            "generate_native_abi --check",
            [
                sys.executable,
                "-B",
                str(dest / "tools" / "generate_native_abi.py"),
                "--root",
                str(dest),
                "--check",
            ],
        ),
        (
            "oracle verify --no-mutation-check",
            [
                sys.executable,
                "-B",
                str(dest / "tools" / "oracle" / "verify.py"),
                "--no-mutation-check",
            ],
        ),
    ]
    for label, cmd in checks:
        proc = _run(cmd, cwd=dest, env=clean_env)
        if proc.returncode != 0:
            raise RuntimeError(
                f"verification gate '{label}' failed (exit {proc.returncode}):\n"
                f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
            )

    if (dest / ".git").exists():
        empty_proc = _run(
            ["git", "-C", str(dest), "hash-object", "-t", "tree", os.devnull],
            env=clean_env,
        )
        if empty_proc.returncode != 0 or not empty_proc.stdout.strip():
            raise RuntimeError(
                f"git hash-object failed during verification:\n{empty_proc.stderr}"
            )
        empty_tree = empty_proc.stdout.strip()
        diff_proc = _run(
            ["git", "-C", str(dest), "diff", "--check", empty_tree, "HEAD"],
            env=clean_env,
        )
        if diff_proc.returncode != 0:
            raise RuntimeError(
                f"verification gate 'git diff --check' failed (exit {diff_proc.returncode}):\n"
                f"STDOUT:\n{diff_proc.stdout}\nSTDERR:\n{diff_proc.stderr}"
            )


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Deterministically export a clean Arca-9 release tree."
    )
    parser.add_argument(
        "--source",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="source git repository root (default: current repository)",
    )
    source_mode = parser.add_mutually_exclusive_group()
    source_mode.add_argument(
        "--ref",
        default="HEAD",
        help="git ref to export cleanly via git ls-tree/cat-file (default: HEAD)",
    )
    source_mode.add_argument(
        "--from-working-tree",
        action="store_true",
        help="export tracked + non-ignored working tree files (for pre-commit verification)",
    )
    parser.add_argument(
        "--output",
        type=Path,
        required=True,
        help="destination directory for the exported release tree (must be outside --source)",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="replace an existing non-empty --output directory",
    )
    parser.add_argument(
        "--init-git",
        action="store_true",
        help="initialize a fresh single-commit squashed git repository in --output (never adds remotes)",
    )
    parser.add_argument(
        "--version",
        help="release version label used with --init-git (commit message: 'Arca-9 release <label>')",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="run validate_repo --release-tree, generate_native_abi --check, oracle verify, and git diff --check on --output",
    )
    args = parser.parse_args()

    if args.init_git and (not args.version or not args.version.strip()):
        print("ERROR: --init-git requires a non-empty --version <label>", file=sys.stderr)
        return 2
    if args.version and not args.init_git:
        print("ERROR: --version may only be used together with --init-git", file=sys.stderr)
        return 2

    try:
        # Preflight: validate source, ref/working-tree plan, manifest, and output safety
        # BEFORE creating or deleting anything at --output.
        source = _resolve_source_repo(args.source)
        dest = _validate_output_safety(source, args.output, force=args.force)

        if args.from_working_tree:
            manifest = _load_manifest_from_working_tree(source)
            rel_paths, commit_date = _plan_export_from_working_tree(source, dest, manifest)
            _prepare_output_dir(dest, force=args.force)
            _write_export_from_working_tree(source, dest, rel_paths)
            exported_count = len(rel_paths)
            mode_desc = "working-tree"
        else:
            manifest = _load_manifest_from_ref(source, args.ref)
            entries, commit_date = _plan_export_from_ref(source, args.ref, dest, manifest)
            _prepare_output_dir(dest, force=args.force)
            _write_export_from_ref(source, dest, entries)
            exported_count = len(entries)
            mode_desc = f"ref:{args.ref}"

        _regenerate_release_index(dest)

        commit_sha: str | None = None
        if args.init_git:
            commit_sha = _init_squashed_git_repo(dest, args.version.strip(), commit_date)

        if args.verify:
            _verify_export(dest)
    except RuntimeError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    summary = f"OK: exported {exported_count} files ({mode_desc}) to {dest}"
    if commit_sha:
        summary += f" (squashed commit {commit_sha[:12]}, 0 remotes)"
    if args.verify:
        summary += " [verified]"
    print(summary)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
