#!/usr/bin/env python3
"""End-to-end tests for RM9 deterministic release repository export and gating.

Uses only the Python standard library so it can run in any local or CI checkout.
"""

from __future__ import annotations

import copy
import hashlib
import json
import os
import posixpath
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True

REPO_ROOT = Path(__file__).resolve().parents[1]
TOOLS_DIR = REPO_ROOT / "tools"
EXPORT_SCRIPT = TOOLS_DIR / "export_release.py"
VALIDATE_SCRIPT = TOOLS_DIR / "validate_repo.py"

if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import validate_repo  # noqa: E402

EXCLUDED_EXACT_LOWER = {
    "agents.md",
    "claude.md",
    "gemini.md",
    "llms.txt",
    "tools/sync_agent_docs.py",
}
EXCLUDED_PREFIXES_LOWER = (
    ".agents/",
    ".claude/",
    ".codex/",
    "briefs/",
    "docs/performance-runs/artifacts/",
)
EXCLUDED_BARE_DIRS_LOWER = {
    ".agents",
    ".claude",
    ".codex",
    "briefs",
    "docs/performance-runs/artifacts",
}
NESTED_EXCLUDED_SEGMENTS_LOWER = {".agents", ".claude", ".codex"}
EXCLUDED_BASENAMES_LOWER = {
    ".ds_store",
    "thumbs.db",
    "settings.local.json",
}

SKIP_COPY_DIRS = {
    ".build",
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


def clean_git_env(
    *,
    commit_date: str | None = "2026-11-30T00:00:00Z",
    extra: dict[str, str] | None = None,
) -> dict[str, str]:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env["GIT_CONFIG_GLOBAL"] = os.devnull
    env["GIT_CONFIG_NOSYSTEM"] = "1"
    env["GIT_TERMINAL_PROMPT"] = "0"
    env["LC_ALL"] = "C"
    if commit_date is not None:
        env["GIT_AUTHOR_NAME"] = "Arca-9 Test"
        env["GIT_AUTHOR_EMAIL"] = "test@arca9.local"
        env["GIT_AUTHOR_DATE"] = commit_date
        env["GIT_COMMITTER_NAME"] = "Arca-9 Test"
        env["GIT_COMMITTER_EMAIL"] = "test@arca9.local"
        env["GIT_COMMITTER_DATE"] = commit_date
    if extra:
        env.update(extra)
    return env


def run_cmd(
    args: list[str],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        args,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def is_excluded_path(rel_posix: str) -> bool:
    raw = rel_posix.replace("\\", "/")
    if not raw:
        return False
    if raw.startswith("/"):
        return True
    norm = posixpath.normpath(raw)
    if norm == ".":
        return False
    if norm == ".." or norm.startswith("../"):
        return True
    lower = norm.lower()
    if lower in EXCLUDED_EXACT_LOWER or lower in EXCLUDED_BARE_DIRS_LOWER:
        return True
    if any(lower.startswith(prefix) for prefix in EXCLUDED_PREFIXES_LOWER):
        return True
    parts = lower.split("/")
    if any(part in NESTED_EXCLUDED_SEGMENTS_LOWER for part in parts):
        return True
    name = parts[-1]
    if name in EXCLUDED_BASENAMES_LOWER or name == ".env" or name.startswith(".env."):
        return True
    return False


def walk_non_git_paths(root: Path) -> list[str]:
    found: list[str] = []
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames[:] = sorted(d for d in dirnames if d != ".git")
        rel_dir = Path(dirpath).relative_to(root)
        for d in dirnames:
            found.append((rel_dir / d).as_posix())
        for f in sorted(filenames):
            found.append((rel_dir / f).as_posix())
    return found


def file_tree_hashes(root: Path) -> dict[str, tuple[str, int]]:
    result: dict[str, tuple[str, int]] = {}
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        dirnames[:] = sorted(d for d in dirnames if d != ".git")
        rel_dir = Path(dirpath).relative_to(root)
        for f in sorted(filenames):
            p = Path(dirpath) / f
            rel = (rel_dir / f).as_posix()
            digest = hashlib.sha256(p.read_bytes()).hexdigest()
            mode = stat.S_IMODE(p.stat().st_mode)
            result[rel] = (digest, mode)
    return result


def build_temp_git_source(dest: Path) -> None:
    """Create a disposable git source repo containing working-tree files plus excluded fixtures."""
    ls_proc = run_cmd(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=REPO_ROOT,
        env=clean_git_env(commit_date=None),
    )
    if ls_proc.returncode != 0:
        raise RuntimeError(f"git ls-files failed: {ls_proc.stderr}")

    raw_paths = [entry for entry in ls_proc.stdout.split("\0") if entry]
    for rel in raw_paths:
        src = REPO_ROOT / rel
        if not src.is_file() or src.is_symlink():
            continue
        rel_path = Path(rel)
        if any(part in SKIP_COPY_DIRS for part in rel_path.parts):
            continue
        dst = dest / rel_path
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)

    synthetic_excluded = {
        ".claude/leak.md": "# private claude fixture\n",
        ".codex/leak.toml": "private = true\n",
        ".agents/leak.md": "# private agents fixture\n",
        "briefs/leak.md": "# private brief fixture\n",
        "docs/performance-runs/artifacts/synthetic-raw.tar.gz": "synthetic raw archive fixture\n",
        "AGENTS.md": "<!-- BEGIN:agent-sync -->\n# fixture\n<!-- END:agent-sync -->\n",
        "CLAUDE.md": "<!-- BEGIN:agent-sync -->\n# fixture\n<!-- END:agent-sync -->\n",
        "GEMINI.md": "<!-- BEGIN:agent-sync -->\n# fixture\n<!-- END:agent-sync -->\n",
        "llms.txt": "<!-- BEGIN:agent-sync -->\n# fixture\n<!-- END:agent-sync -->\n",
        "tools/sync_agent_docs.py": "#!/usr/bin/env python3\n",
        ".env": "SECRET_KEY=do_not_export\n",
        ".env.local": "LOCAL_SECRET=do_not_export\n",
        "nested/settings.local.json": '{"local": true}\n',
    }
    for rel, content in synthetic_excluded.items():
        target = dest / rel
        if not target.exists():
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content, encoding="utf-8")

    git_env = clean_git_env()
    for cmd in (
        ["git", "init", "--template=", "-b", "main"],
        ["git", "add", "--all", "--force"],
        ["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "fixture commit"],
    ):
        proc = run_cmd(cmd, cwd=dest, env=git_env)
        if proc.returncode != 0:
            raise RuntimeError(f"{cmd} failed: {proc.stdout}\n{proc.stderr}")

    # Leave an untracked file to prove --ref exports never leak untracked files.
    (dest / "untracked_build_artifact.txt").write_text("must never be exported\n", encoding="utf-8")


class ReleaseExportE2ETests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory(prefix="arcanine-rm9-test-")
        cls.addClassCleanup(cls._tmp.cleanup)
        cls.tmp_root = Path(cls._tmp.name)
        cls.git_source = cls.tmp_root / "source-repo"
        cls.git_source.mkdir()
        build_temp_git_source(cls.git_source)

    def _assert_clean_release_repo(self, export_dir: Path, version_label: str) -> None:
        git_env = clean_git_env(commit_date=None)

        # 1. Zero excluded paths in filesystem walk (ignoring only .git)
        fs_paths = walk_non_git_paths(export_dir)
        fs_leaks = [p for p in fs_paths if is_excluded_path(p)]
        self.assertEqual(fs_leaks, [], f"excluded paths leaked into filesystem: {fs_leaks}")

        # 2. Zero excluded paths in FILE_INDEX.txt
        index_path = export_dir / "FILE_INDEX.txt"
        self.assertTrue(index_path.is_file(), "FILE_INDEX.txt missing from release export")
        index_entries = index_path.read_text(encoding="utf-8").splitlines()
        index_leaks = [p for p in index_entries if is_excluded_path(p)]
        self.assertEqual(index_leaks, [], f"excluded paths leaked into FILE_INDEX.txt: {index_leaks}")

        # 3. Zero excluded paths in git ls-files (-z immune to core.quotePath)
        ls_proc = run_cmd(["git", "ls-files", "-z"], cwd=export_dir, env=git_env)
        self.assertEqual(ls_proc.returncode, 0, ls_proc.stderr)
        tracked = [entry for entry in ls_proc.stdout.split("\0") if entry]
        tracked_leaks = [p for p in tracked if is_excluded_path(p)]
        self.assertEqual(tracked_leaks, [], f"excluded paths leaked into git ls-files: {tracked_leaks}")

        # 4. Zero excluded paths in git log history (-m --all HEAD -z)
        log_proc = run_cmd(
            ["git", "log", "-m", "--all", "HEAD", "--name-only", "-z", "--pretty=format:"],
            cwd=export_dir,
            env=git_env,
        )
        self.assertEqual(log_proc.returncode, 0, log_proc.stderr)
        history_paths = [
            entry.strip("\r\n") for entry in log_proc.stdout.split("\0") if entry.strip("\r\n")
        ]
        history_leaks = [p for p in history_paths if is_excluded_path(p)]
        self.assertEqual(history_leaks, [], f"excluded paths leaked into git history: {history_leaks}")

        # 5. Root MIT LICENSE with copyright holder
        license_path = export_dir / "LICENSE"
        self.assertTrue(license_path.is_file(), "LICENSE missing from release export")
        license_text = license_path.read_text(encoding="utf-8")
        self.assertIn("MIT License", license_text)
        self.assertIn("Francisco Ávila", license_text)

        # 6. Single clean squashed commit, expected message, zero remotes, clean status
        count_proc = run_cmd(["git", "rev-list", "--count", "HEAD"], cwd=export_dir, env=git_env)
        self.assertEqual(count_proc.returncode, 0, count_proc.stderr)
        self.assertEqual(count_proc.stdout.strip(), "1")

        msg_proc = run_cmd(["git", "log", "-1", "--pretty=format:%s"], cwd=export_dir, env=git_env)
        self.assertEqual(msg_proc.returncode, 0, msg_proc.stderr)
        self.assertEqual(msg_proc.stdout.strip(), f"Arca-9 release {version_label}")

        remote_proc = run_cmd(["git", "remote"], cwd=export_dir, env=git_env)
        self.assertEqual(remote_proc.returncode, 0, remote_proc.stderr)
        self.assertEqual(remote_proc.stdout.strip(), "")

        status_proc = run_cmd(["git", "status", "--porcelain"], cwd=export_dir, env=git_env)
        self.assertEqual(status_proc.returncode, 0, status_proc.stderr)
        self.assertEqual(status_proc.stdout.strip(), "")

        # 7. B1: 1-commit squashed release repo passes CI empty-tree git diff --check
        empty_tree_proc = run_cmd(
            ["git", "hash-object", "-t", "tree", os.devnull],
            cwd=export_dir,
            env=git_env,
        )
        self.assertEqual(empty_tree_proc.returncode, 0, empty_tree_proc.stderr)
        empty_tree = empty_tree_proc.stdout.strip()
        diff_check_proc = run_cmd(
            ["git", "diff", "--check", empty_tree, "HEAD"],
            cwd=export_dir,
            env=git_env,
        )
        self.assertEqual(
            diff_check_proc.returncode,
            0,
            f"1-commit release repo failed git diff --check:\nSTDOUT:\n{diff_check_proc.stdout}\nSTDERR:\n{diff_check_proc.stderr}",
        )
        self.assertEqual(diff_check_proc.stdout.strip(), "")

        # 8. Executable bit preserved on scripts
        for exe_rel in ("tools/export_release.py", "script/build_and_run.sh"):
            exe_path = export_dir / exe_rel
            self.assertTrue(exe_path.is_file(), f"missing expected executable: {exe_rel}")
            mode = stat.S_IMODE(exe_path.stat().st_mode)
            self.assertNotEqual(mode & 0o111, 0, f"executable bit lost on {exe_rel} (mode={oct(mode)})")

    def test_01_export_from_working_tree_verified(self) -> None:
        export_dir = self.tmp_root / "export-working-tree"
        proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(REPO_ROOT),
                "--from-working-tree",
                "--output",
                str(export_dir),
                "--init-git",
                "--version",
                "0.1.0-preview",
                "--verify",
            ]
        )
        self.assertEqual(
            proc.returncode,
            0,
            f"export --from-working-tree failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}",
        )
        self._assert_clean_release_repo(export_dir, "0.1.0-preview")

    def test_02_export_from_git_ref_strips_excluded_and_untracked(self) -> None:
        export_dir = self.tmp_root / "export-git-ref"
        proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(export_dir),
                "--init-git",
                "--version",
                "0.1.0-preview",
                "--verify",
            ]
        )
        self.assertEqual(
            proc.returncode,
            0,
            f"export --ref HEAD failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}",
        )
        self._assert_clean_release_repo(export_dir, "0.1.0-preview")
        self.assertFalse(
            (export_dir / "untracked_build_artifact.txt").exists(),
            "untracked file leaked into --ref export",
        )

        # Safety guard: refuse overwriting non-empty output without --force
        refuse_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(export_dir),
            ]
        )
        self.assertNotEqual(refuse_proc.returncode, 0, "expected refusal to overwrite non-empty output")

        # Safety guard: refuse writing inside source repo
        inside_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(self.git_source / "nested-export"),
            ]
        )
        self.assertNotEqual(inside_proc.returncode, 0, "expected refusal to write inside source repo")

        # Safety guard: --init-git requires --version
        no_ver_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(self.tmp_root / "export-no-version"),
                "--init-git",
            ]
        )
        self.assertNotEqual(no_ver_proc.returncode, 0, "expected --init-git without --version to fail")

        # --force allows replacing an existing directory
        force_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(export_dir),
                "--force",
                "--init-git",
                "--version",
                "0.1.0-preview",
                "--verify",
            ]
        )
        self.assertEqual(
            force_proc.returncode,
            0,
            f"--force re-export failed:\nSTDOUT:\n{force_proc.stdout}\nSTDERR:\n{force_proc.stderr}",
        )

    def test_03_release_tree_validator_rejects_injected_leaks(self) -> None:
        base_export = self.tmp_root / "export-leak-check"
        proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(base_export),
                "--init-git",
                "--version",
                "0.1.0-preview",
                "--verify",
            ]
        )
        self.assertEqual(proc.returncode, 0, proc.stderr)

        leak_cases = [
            ".claude/leak.md",
            ".codex/leak.toml",
            ".agents/leak.md",
            "briefs/leak.md",
            "AGENTS.md",
            "CLAUDE.md",
            "GEMINI.md",
            "llms.txt",
            "tools/sync_agent_docs.py",
            "settings.local.json",
            "docs/settings.local.json",
            ".env",
            ".env.local",
            # B2: nested excluded dirs and case variants
            "sub/.claude/x.md",
            "sub/.codex/x.toml",
            "sub/.agents/x.md",
            "Agents.md",
            "BRIEFS/x.md",
            ".ENV",
            ".Env.local",
            "Settings.Local.json",
            "sub/.Claude/x.md",
        ]

        for leak_rel in leak_cases:
            with self.subTest(leak=leak_rel):
                leak_path = base_export / leak_rel
                created_dir: Path | None = None
                if not leak_path.parent.exists():
                    cursor = leak_path.parent
                    while not cursor.parent.exists():
                        cursor = cursor.parent
                    created_dir = cursor
                    leak_path.parent.mkdir(parents=True, exist_ok=True)
                try:
                    leak_path.write_text("leaked\n", encoding="utf-8")
                    check = run_cmd(
                        [
                            sys.executable,
                            "-B",
                            str(base_export / "tools" / "validate_repo.py"),
                            "--root",
                            str(base_export),
                            "--release-tree",
                        ]
                    )
                    self.assertEqual(
                        check.returncode,
                        1,
                        f"validate_repo --release-tree failed to reject leak {leak_rel}:\n{check.stdout}\n{check.stderr}",
                    )
                    self.assertIn(
                        "release-tree filesystem leak",
                        check.stderr,
                        f"expected non-vacuous filesystem leak error for {leak_rel}, got:\n{check.stderr}",
                    )
                finally:
                    if leak_path.exists():
                        leak_path.unlink()
                    if created_dir and created_dir.exists():
                        shutil.rmtree(created_dir)

        # Empty excluded directories (top-level and nested) must also fail non-vacuously
        for empty_rel in (".claude", "sub/.claude", "sub/.codex", "sub/.agents"):
            with self.subTest(empty_dir=empty_rel):
                empty_dir = base_export / empty_rel
                top_created = empty_dir
                while not top_created.parent.exists():
                    top_created = top_created.parent
                try:
                    empty_dir.mkdir(parents=True, exist_ok=True)
                    check = run_cmd(
                        [
                            sys.executable,
                            "-B",
                            str(base_export / "tools" / "validate_repo.py"),
                            "--root",
                            str(base_export),
                            "--release-tree",
                        ]
                    )
                    self.assertEqual(check.returncode, 1, f"empty {empty_rel} directory was not rejected")
                    self.assertIn(
                        "release-tree filesystem leak",
                        check.stderr,
                        f"expected filesystem leak error for empty {empty_rel}, got:\n{check.stderr}",
                    )
                finally:
                    if top_created.exists():
                        shutil.rmtree(top_created)

        # B2 & M7: Symlinks inside the release tree (file, dir, broken) must all fail closed
        symlink_cases = [
            ("docs/sym-file.md", "../README.md"),
            ("docs/sym-dir", "../schemas"),
            ("docs/sym-broken", "./does-not-exist-target"),
        ]
        for sym_rel, sym_target in symlink_cases:
            with self.subTest(symlink=sym_rel):
                sym_path = base_export / sym_rel
                try:
                    os.symlink(sym_target, sym_path)
                    check = run_cmd(
                        [
                            sys.executable,
                            "-B",
                            str(base_export / "tools" / "validate_repo.py"),
                            "--root",
                            str(base_export),
                            "--release-tree",
                        ]
                    )
                    self.assertEqual(
                        check.returncode,
                        1,
                        f"symlink {sym_rel} was not rejected:\n{check.stdout}\n{check.stderr}",
                    )
                    self.assertIn(
                        "release-tree symlink",
                        check.stderr,
                        f"expected symlink error for {sym_rel}, got:\n{check.stderr}",
                    )
                finally:
                    if sym_path.is_symlink():
                        sym_path.unlink()

        # Leak present only in linear git history (committed then deleted) must still fail
        hist_export = self.tmp_root / "export-history-leak"
        shutil.copytree(base_export, hist_export)
        git_env = clean_git_env()
        (hist_export / "briefs").mkdir()
        (hist_export / "briefs" / "history-leak.md").write_text("secret\n", encoding="utf-8")
        self.assertEqual(run_cmd(["git", "add", "briefs/history-leak.md"], cwd=hist_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(
                ["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "leak in history"],
                cwd=hist_export,
                env=git_env,
            ).returncode,
            0,
        )
        self.assertEqual(run_cmd(["git", "rm", "briefs/history-leak.md"], cwd=hist_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(
                ["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "delete leak"],
                cwd=hist_export,
                env=git_env,
            ).returncode,
            0,
        )
        hist_check = run_cmd(
            [
                sys.executable,
                "-B",
                str(hist_export / "tools" / "validate_repo.py"),
                "--root",
                str(hist_export),
                "--release-tree",
            ]
        )
        self.assertEqual(hist_check.returncode, 1, "failed to reject excluded file in git history")
        self.assertIn(
            "release-tree git history leak",
            hist_check.stderr,
            f"expected git history leak error, got:\n{hist_check.stderr}",
        )

        # M4: Leak introduced in an "evil merge" commit (not present in either parent) then deleted
        merge_export = self.tmp_root / "export-merge-history-leak"
        shutil.copytree(base_export, merge_export)
        self.assertEqual(run_cmd(["git", "checkout", "-b", "side"], cwd=merge_export, env=git_env).returncode, 0)
        (merge_export / "docs" / "side-note.md").write_text("# side\n", encoding="utf-8")
        self.assertEqual(run_cmd(["git", "add", "docs/side-note.md"], cwd=merge_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "side commit"], cwd=merge_export, env=git_env).returncode,
            0,
        )
        self.assertEqual(run_cmd(["git", "checkout", "main"], cwd=merge_export, env=git_env).returncode, 0)
        (merge_export / "docs" / "main-note.md").write_text("# main\n", encoding="utf-8")
        self.assertEqual(run_cmd(["git", "add", "docs/main-note.md"], cwd=merge_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "main commit"], cwd=merge_export, env=git_env).returncode,
            0,
        )
        self.assertEqual(
            run_cmd(["git", "merge", "--no-commit", "--no-ff", "side"], cwd=merge_export, env=git_env).returncode,
            0,
        )
        (merge_export / "briefs").mkdir()
        (merge_export / "briefs" / "evil-merge-leak.md").write_text("evil merge secret\n", encoding="utf-8")
        self.assertEqual(run_cmd(["git", "add", "briefs/evil-merge-leak.md"], cwd=merge_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "evil merge"], cwd=merge_export, env=git_env).returncode,
            0,
        )
        self.assertEqual(run_cmd(["git", "rm", "briefs/evil-merge-leak.md"], cwd=merge_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "remove evil merge leak"], cwd=merge_export, env=git_env).returncode,
            0,
        )
        merge_check = run_cmd(
            [
                sys.executable,
                "-B",
                str(merge_export / "tools" / "validate_repo.py"),
                "--root",
                str(merge_export),
                "--release-tree",
            ]
        )
        self.assertEqual(merge_check.returncode, 1, "failed to reject evil-merge git history leak")
        self.assertIn(
            "release-tree git history leak",
            merge_check.stderr,
            f"expected git history leak error for evil merge, got:\n{merge_check.stderr}",
        )

        # M4: Leak reachable only from detached HEAD (not any ref in refs/*)
        detached_export = self.tmp_root / "export-detached-head-leak"
        shutil.copytree(base_export, detached_export)
        self.assertEqual(run_cmd(["git", "checkout", "--detach", "HEAD"], cwd=detached_export, env=git_env).returncode, 0)
        (detached_export / "briefs").mkdir()
        (detached_export / "briefs" / "detached-leak.md").write_text("detached secret\n", encoding="utf-8")
        self.assertEqual(run_cmd(["git", "add", "briefs/detached-leak.md"], cwd=detached_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "detached leak"], cwd=detached_export, env=git_env).returncode,
            0,
        )
        self.assertEqual(run_cmd(["git", "rm", "briefs/detached-leak.md"], cwd=detached_export, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "delete detached leak"], cwd=detached_export, env=git_env).returncode,
            0,
        )
        detached_check = run_cmd(
            [
                sys.executable,
                "-B",
                str(detached_export / "tools" / "validate_repo.py"),
                "--root",
                str(detached_export),
                "--release-tree",
            ]
        )
        self.assertEqual(detached_check.returncode, 1, "failed to reject detached-HEAD git history leak")
        self.assertIn(
            "release-tree git history leak",
            detached_check.stderr,
            f"expected git history leak error for detached HEAD, got:\n{detached_check.stderr}",
        )

    def test_04_release_tree_validator_rejects_dev_repo(self) -> None:
        fixture_check = run_cmd(
            [
                sys.executable,
                "-B",
                str(VALIDATE_SCRIPT),
                "--root",
                str(self.git_source),
                "--release-tree",
            ]
        )
        self.assertEqual(
            fixture_check.returncode,
            1,
            "validate_repo --release-tree must fail on a dev repo containing excluded paths",
        )
        self.assertIn(
            "release-tree filesystem leak",
            fixture_check.stderr,
            f"expected non-vacuous filesystem leak error on fixture repo, got:\n{fixture_check.stderr}",
        )

        if (REPO_ROOT / "AGENTS.md").is_file():
            dev_check = run_cmd(
                [
                    sys.executable,
                    "-B",
                    str(VALIDATE_SCRIPT),
                    "--root",
                    str(REPO_ROOT),
                    "--release-tree",
                ]
            )
            self.assertEqual(
                dev_check.returncode,
                1,
                "validate_repo --release-tree must fail on the development repository itself",
            )
            self.assertIn(
                "release-tree filesystem leak",
                dev_check.stderr,
                f"expected non-vacuous filesystem leak error on dev repo, got:\n{dev_check.stderr}",
            )

    def test_05_export_is_deterministic(self) -> None:
        out_a = self.tmp_root / "export-det-a"
        out_b = self.tmp_root / "export-det-b"
        for out in (out_a, out_b):
            proc = run_cmd(
                [
                    sys.executable,
                    "-B",
                    str(EXPORT_SCRIPT),
                    "--source",
                    str(self.git_source),
                    "--ref",
                    "HEAD",
                    "--output",
                    str(out),
                    "--init-git",
                    "--version",
                    "0.1.0-preview",
                ]
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)

        hashes_a = file_tree_hashes(out_a)
        hashes_b = file_tree_hashes(out_b)
        self.assertEqual(set(hashes_a.keys()), set(hashes_b.keys()))
        self.assertEqual(hashes_a, hashes_b)

        git_env = clean_git_env(commit_date=None)
        tree_a = run_cmd(["git", "rev-parse", "HEAD^{tree}"], cwd=out_a, env=git_env).stdout.strip()
        tree_b = run_cmd(["git", "rev-parse", "HEAD^{tree}"], cwd=out_b, env=git_env).stdout.strip()
        self.assertEqual(tree_a, tree_b)

        commit_a = run_cmd(["git", "rev-parse", "HEAD"], cwd=out_a, env=git_env).stdout.strip()
        commit_b = run_cmd(["git", "rev-parse", "HEAD"], cwd=out_b, env=git_env).stdout.strip()
        self.assertEqual(commit_a, commit_b)

    def test_06_export_strips_nested_case_variants_and_non_source_files(self) -> None:
        """B2 & M5: nested .claude/.codex/.agents, case variants, and tracked .log files are stripped."""
        src = self.tmp_root / "source-nested-case"
        shutil.copytree(self.git_source, src)
        git_env = clean_git_env()

        # Remove canonical-cased excluded entries so case variants are distinct even on case-insensitive APFS.
        for path_to_rm in ("AGENTS.md", "briefs", ".env", ".env.local"):
            target = src / path_to_rm
            if target.is_dir():
                shutil.rmtree(target)
            elif target.exists():
                target.unlink()

        extras = {
            "sub/.claude/nested.md": "nested claude\n",
            "sub/.codex/nested.toml": "nested = true\n",
            "sub/.agents/nested.md": "nested agents\n",
            "Agents.md": "case variant\n",
            "BRIEFS/case-brief.md": "case brief\n",
            ".ENV": "CASE_SECRET=1\n",
            "docs/tracked-debug.log": "should not be exported\n",
        }
        for rel, content in extras.items():
            p = src / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(content, encoding="utf-8")

        self.assertEqual(run_cmd(["git", "add", "--all", "--force"], cwd=src, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "nested and case fixtures"], cwd=src, env=git_env).returncode,
            0,
        )

        for mode_name, extra_args in (
            ("ref", ["--ref", "HEAD"]),
            ("wt", ["--from-working-tree"]),
        ):
            with self.subTest(mode=mode_name):
                out = self.tmp_root / f"export-nested-case-{mode_name}"
                proc = run_cmd(
                    [
                        sys.executable,
                        "-B",
                        str(EXPORT_SCRIPT),
                        "--source",
                        str(src),
                        *extra_args,
                        "--output",
                        str(out),
                        "--init-git",
                        "--version",
                        "0.1.0-preview",
                        "--verify",
                    ]
                )
                self.assertEqual(
                    proc.returncode,
                    0,
                    f"{mode_name} export failed:\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}",
                )
                self._assert_clean_release_repo(out, "0.1.0-preview")
                self.assertFalse((out / "docs" / "tracked-debug.log").exists())
                self.assertFalse((out / "sub").exists())

    def test_07_export_fails_closed_on_symlinks_and_gitlinks(self) -> None:
        """B2: symlinks in --ref / --from-working-tree and gitlinks in --ref fail closed."""
        git_env = clean_git_env()

        # 1. Symlink in --ref and --from-working-tree
        sym_src = self.tmp_root / "source-with-symlink"
        shutil.copytree(self.git_source, sym_src)
        os.symlink("../README.md", sym_src / "docs" / "linked-readme.md")
        self.assertEqual(run_cmd(["git", "add", "docs/linked-readme.md"], cwd=sym_src, env=git_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "add symlink"], cwd=sym_src, env=git_env).returncode,
            0,
        )

        ref_sym_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(sym_src),
                "--ref",
                "HEAD",
                "--output",
                str(self.tmp_root / "out-sym-ref"),
            ]
        )
        self.assertNotEqual(ref_sym_proc.returncode, 0, "--ref export must fail closed on symlink")
        self.assertIn("symlink", ref_sym_proc.stderr.lower())

        wt_sym_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(sym_src),
                "--from-working-tree",
                "--output",
                str(self.tmp_root / "out-sym-wt"),
            ]
        )
        self.assertNotEqual(wt_sym_proc.returncode, 0, "--from-working-tree export must fail closed on symlink")
        self.assertIn("symlink", wt_sym_proc.stderr.lower())

        # 2. Gitlink/submodule (mode 160000) in --ref
        gitlink_src = self.tmp_root / "source-with-gitlink"
        shutil.copytree(self.git_source, gitlink_src)
        head_sha = run_cmd(["git", "rev-parse", "HEAD"], cwd=gitlink_src, env=git_env).stdout.strip()
        add_gl = run_cmd(
            ["git", "update-index", "--add", "--cacheinfo", f"160000,{head_sha},vendor-submod"],
            cwd=gitlink_src,
            env=git_env,
        )
        self.assertEqual(add_gl.returncode, 0, add_gl.stderr)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "add gitlink"], cwd=gitlink_src, env=git_env).returncode,
            0,
        )

        ref_gl_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(gitlink_src),
                "--ref",
                "HEAD",
                "--output",
                str(self.tmp_root / "out-gitlink-ref"),
            ]
        )
        self.assertNotEqual(ref_gl_proc.returncode, 0, "--ref export must fail closed on gitlink/submodule")
        self.assertIn("160000", ref_gl_proc.stderr)

    def test_08_export_is_deterministic_under_hostile_git_env(self) -> None:
        """M2: hostile GIT_CONFIG_GLOBAL / GIT_DIR env vars do not change commit SHA or touch external repos."""
        clean_out = self.tmp_root / "export-hostile-baseline"
        hostile_out = self.tmp_root / "export-hostile-run"

        clean_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(clean_out),
                "--init-git",
                "--version",
                "0.1.0-preview",
            ],
            env=clean_git_env(commit_date=None),
        )
        self.assertEqual(clean_proc.returncode, 0, clean_proc.stderr)

        # Build hostile global gitconfig + failing hook + decoy external repo
        hostile_dir = self.tmp_root / "hostile-git-setup"
        hostile_dir.mkdir()
        excludes_file = hostile_dir / "global-excludes"
        excludes_file.write_text("*.md\n*.json\n", encoding="utf-8")
        hooks_dir = hostile_dir / "hooks"
        hooks_dir.mkdir()
        pre_commit = hooks_dir / "pre-commit"
        pre_commit.write_text("#!/bin/sh\necho hostile-hook-fired >&2\nexit 1\n", encoding="utf-8")
        os.chmod(pre_commit, 0o755)
        hostile_cfg = hostile_dir / "gitconfig"
        hostile_cfg.write_text(
            f"[core]\n"
            f"    excludesFile = {excludes_file}\n"
            f"    autocrlf = true\n"
            f"    hooksPath = {hooks_dir}\n"
            f"[user]\n"
            f"    name = Hostile User\n"
            f"    email = hostile@example.com\n",
            encoding="utf-8",
        )

        decoy_repo = self.tmp_root / "decoy-repo"
        decoy_repo.mkdir()
        decoy_env = clean_git_env()
        self.assertEqual(run_cmd(["git", "init", "--template=", "-b", "main"], cwd=decoy_repo, env=decoy_env).returncode, 0)
        (decoy_repo / "sentinel.txt").write_text("do not mutate\n", encoding="utf-8")
        self.assertEqual(run_cmd(["git", "add", "sentinel.txt"], cwd=decoy_repo, env=decoy_env).returncode, 0)
        self.assertEqual(
            run_cmd(["git", "commit", "--no-verify", "--no-gpg-sign", "-m", "decoy"], cwd=decoy_repo, env=decoy_env).returncode,
            0,
        )
        decoy_head_before = run_cmd(["git", "rev-parse", "HEAD"], cwd=decoy_repo, env=decoy_env).stdout.strip()

        hostile_env = dict(os.environ)
        hostile_env["GIT_CONFIG_GLOBAL"] = str(hostile_cfg)
        hostile_env["GIT_DIR"] = str(decoy_repo / ".git")
        hostile_env["GIT_WORK_TREE"] = str(decoy_repo)

        hostile_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(hostile_out),
                "--init-git",
                "--version",
                "0.1.0-preview",
                "--verify",
            ],
            env=hostile_env,
        )
        self.assertEqual(
            hostile_proc.returncode,
            0,
            f"hostile env export failed:\nSTDOUT:\n{hostile_proc.stdout}\nSTDERR:\n{hostile_proc.stderr}",
        )

        probe_env = clean_git_env(commit_date=None)
        sha_clean = run_cmd(["git", "rev-parse", "HEAD"], cwd=clean_out, env=probe_env).stdout.strip()
        sha_hostile = run_cmd(["git", "rev-parse", "HEAD"], cwd=hostile_out, env=probe_env).stdout.strip()
        self.assertEqual(sha_clean, sha_hostile, "hostile git env altered deterministic release commit SHA")

        decoy_head_after = run_cmd(["git", "rev-parse", "HEAD"], cwd=decoy_repo, env=probe_env).stdout.strip()
        decoy_status = run_cmd(["git", "status", "--porcelain"], cwd=decoy_repo, env=probe_env).stdout.strip()
        self.assertEqual(decoy_head_before, decoy_head_after, "hostile GIT_DIR decoy repo was mutated")
        self.assertEqual(decoy_status, "", "hostile GIT_DIR decoy repo working tree was dirtied")

    def test_09_force_safety_and_output_guards(self) -> None:
        """M3: --force does not destroy --output on invalid --ref, rejects symlinked/critical outputs, resolves repo toplevel."""
        # 1. Existing output preserved when --ref is invalid even with --force
        preserved_dir = self.tmp_root / "preserve-on-bad-ref"
        preserved_dir.mkdir()
        sentinel = preserved_dir / "keep.txt"
        sentinel.write_text("must survive\n", encoding="utf-8")

        bad_ref_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "refs/heads/does-not-exist-rm9",
                "--output",
                str(preserved_dir),
                "--force",
            ]
        )
        self.assertNotEqual(bad_ref_proc.returncode, 0, "expected invalid --ref to fail")
        self.assertTrue(sentinel.is_file(), "--force destroyed existing --output before validating --ref")
        self.assertEqual(sentinel.read_text(encoding="utf-8"), "must survive\n")

        # 2. Symlinked --output rejected without deleting target
        target_dir = self.tmp_root / "symlink-target-dir"
        target_dir.mkdir()
        target_sentinel = target_dir / "keep.txt"
        target_sentinel.write_text("target must survive\n", encoding="utf-8")
        sym_out = self.tmp_root / "symlink-output"
        os.symlink(str(target_dir), sym_out)

        sym_out_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(sym_out),
                "--force",
            ]
        )
        self.assertNotEqual(sym_out_proc.returncode, 0, "expected symlinked --output to be rejected")
        self.assertIn("symlink", sym_out_proc.stderr.lower())
        self.assertTrue(target_sentinel.is_file(), "symlinked --output --force deleted target directory")

        # 3. Broken symlink --output rejected cleanly (no traceback)
        broken_sym_out = self.tmp_root / "broken-symlink-output"
        os.symlink(str(self.tmp_root / "nonexistent-target-dir"), broken_sym_out)
        broken_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                str(broken_sym_out),
                "--force",
            ]
        )
        self.assertEqual(broken_proc.returncode, 1, f"expected clean exit 1 on broken symlink, got {broken_proc.returncode}: {broken_proc.stderr}")
        self.assertNotIn("Traceback", broken_proc.stderr)
        self.assertIn("symlink", broken_proc.stderr.lower())

        # 4. --source pointing to subdir resolves to git toplevel and rejects overlapping --output
        subdir_overlap_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source / "docs"),
                "--ref",
                "HEAD",
                "--output",
                str(self.git_source / "sibling-export"),
            ]
        )
        self.assertNotEqual(
            subdir_overlap_proc.returncode,
            0,
            "expected --source subdir to resolve to git toplevel and reject --output inside repo",
        )

        # 5. Critical directory guard (/tmp)
        tmp_guard_proc = run_cmd(
            [
                sys.executable,
                "-B",
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--ref",
                "HEAD",
                "--output",
                "/tmp",
            ]
        )
        self.assertNotEqual(tmp_guard_proc.returncode, 0, "expected /tmp output target to be rejected")

    def test_10_strict_manifest_validation_and_match_normalization(self) -> None:
        """B2 & M6: strict manifest path rules and match_release_exclusion normalization/case/nested matching."""
        manifest_path = REPO_ROOT / "schemas" / "release-export-manifest.json"
        base_manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        validated, errors = validate_repo.validate_release_export_manifest_data(base_manifest)
        self.assertEqual(errors, [])
        self.assertIsNotNone(validated)
        assert validated is not None

        # M6: invalid manifest entries must be rejected
        bad_manifest_mutations = [
            ("whitespace in exact", lambda m: m["excluded_exact_paths"].append(" extra.md ")),
            ("leading slash in exact", lambda m: m["excluded_exact_paths"].append("/extra.md")),
            ("trailing slash in exact", lambda m: m["excluded_exact_paths"].append("extra/")),
            ("root slash in prefix", lambda m: m["excluded_path_prefixes"].append("/")),
            ("leading slash in prefix", lambda m: m["excluded_path_prefixes"].append("/private/")),
            ("dotdot in prefix", lambda m: m["excluded_path_prefixes"].append("../private/")),
            ("slash in basename", lambda m: m["excluded_basenames"].append("a/b.json")),
            ("backslash in basename", lambda m: m["excluded_basenames"].append("a\\b.json")),
            ("absolute required file", lambda m: m["required_release_files"].append("/etc/passwd")),
            ("dotdot required file", lambda m: m["required_release_files"].append("../LICENSE")),
            ("backslash required file", lambda m: m["required_release_files"].append("docs\\a.md")),
            ("whitespace in required", lambda m: m["required_release_files"].append(" README.md")),
        ]
        for label, mutate in bad_manifest_mutations:
            with self.subTest(manifest_case=label):
                candidate = copy.deepcopy(base_manifest)
                mutate(candidate)
                res, errs = validate_repo.validate_release_export_manifest_data(candidate)
                self.assertIsNone(res, f"manifest mutation '{label}' unexpectedly succeeded")
                self.assertTrue(len(errs) > 0, f"manifest mutation '{label}' produced no errors")

        # B2: match_release_exclusion normalization, case-insensitivity, nested segments, escapes
        must_exclude = [
            "./AGENTS.md",
            "docs/../AGENTS.md",
            "tools\\sync_agent_docs.py",
            "Agents.md",
            "agents.md",
            "BRIEFS/leak.md",
            ".Claude/settings.json",
            ".ENV",
            ".Env.local",
            "Settings.Local.json",
            "sub/.claude/x.md",
            "sub/.codex/x.toml",
            "sub/.agents/x.md",
            "sub/.CODEX",
            "../outside.txt",
            "/AGENTS.md",
        ]
        for rel in must_exclude:
            with self.subTest(exclude_path=rel):
                self.assertIsNotNone(
                    validate_repo.match_release_exclusion(rel, validated),
                    f"match_release_exclusion failed to exclude {rel!r}",
                )

        must_allow = [
            "README.md",
            "LICENSE",
            "docs/ci.md",
            "tools/validate_repo.py",
            "runtime/crates/collab-core/src/lib.rs",
        ]
        for rel in must_allow:
            with self.subTest(allow_path=rel):
                self.assertIsNone(
                    validate_repo.match_release_exclusion(rel, validated),
                    f"match_release_exclusion falsely excluded {rel!r}",
                )

    def test_11_release_tree_rejects_raw_perf_archives_and_private_content_leaks(self) -> None:
        """R1: raw performance archives are excluded and private content leaks fail --release-tree."""
        out_dir = self.tmp_root / "export-content-leak-test"
        proc = run_cmd(
            [
                sys.executable,
                str(EXPORT_SCRIPT),
                "--source",
                str(self.git_source),
                "--output",
                str(out_dir),
                "--version",
                "v0.1.0-alpha.1",
                "--init-git",
                "--verify",
            ],
            env=clean_git_env(),
        )
        self.assertEqual(proc.returncode, 0, f"export failed:\n{proc.stdout}\n{proc.stderr}")
        self._assert_clean_release_repo(out_dir, "v0.1.0-alpha.1")

        # Required community/security files must exist in release tree
        for req in ("SECURITY.md", "CONTRIBUTING.md", "CODE_OF_CONDUCT.md"):
            self.assertTrue((out_dir / req).is_file(), f"missing {req} in release export")

        # Raw performance archives must never be exported
        self.assertFalse((out_dir / "docs/performance-runs/artifacts").exists())

        # Inject a private personal-path token into an exported doc -> --release-tree MUST fail
        leaked_doc = out_dir / "docs/performance.md"
        original = leaked_doc.read_text(encoding="utf-8")
        try:
            leaked_doc.write_text(original + "\n# leak /Users/example/private-dir\n", encoding="utf-8")
            val_proc = run_cmd(
                [sys.executable, str(VALIDATE_SCRIPT), "--root", str(out_dir), "--release-tree"],
                env=clean_git_env(commit_date=None),
            )
            self.assertNotEqual(val_proc.returncode, 0, "expected --release-tree to reject /Users/ leak")
            self.assertIn("release-tree content leak", val_proc.stderr)
        finally:
            leaked_doc.write_text(original, encoding="utf-8")


if __name__ == "__main__":
    unittest.main(verbosity=2)
