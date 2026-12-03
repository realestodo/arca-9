#!/usr/bin/env python3
"""Unit tests for Apple XCFramework target codegen and verification helpers.

Uses only the Python standard library so it can run in any local or CI checkout.
"""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import build_apple_xcframework as builder  # noqa: E402


class TestRustflagsForTarget(unittest.TestCase):
    def test_ios_device_target_cpu_constant_is_universal_ios26_floor(self) -> None:
        self.assertEqual(builder.IOS_DEVICE_TARGET_CPU, "apple-a12")
        self.assertEqual(builder.DEPLOYMENT_TARGET, "26.0")
        self.assertEqual(builder.OUTPUT.name, "CArca9FFI.xcframework")

    def test_ios_device_empty_rustflags_injects_apple_a12(self) -> None:
        self.assertEqual(
            builder.rustflags_for_target("aarch64-apple-ios", ""),
            "-C target-cpu=apple-a12",
        )
        self.assertEqual(
            builder.rustflags_for_target("aarch64-apple-ios", "   "),
            "-C target-cpu=apple-a12",
        )

    def test_ios_device_preserves_existing_flags_and_appends_apple_a12(self) -> None:
        self.assertEqual(
            builder.rustflags_for_target("aarch64-apple-ios", "-C link-arg=-foo"),
            "-C link-arg=-foo -C target-cpu=apple-a12",
        )

    def test_ios_device_respects_caller_target_cpu_override(self) -> None:
        overrides = [
            "-C target-cpu=apple-a14",
            "-Ctarget-cpu=apple-a14",
            "-C target_cpu=apple-a14",
            "-Ctarget_cpu=apple-a14",
            "-C link-arg=-foo -C target-cpu=apple-a14",
            "-C link-arg=-foo -C target_cpu=apple-a14",
            "-C link-arg=-foo -Ctarget-cpu=apple-a14 -C opt-level=3",
            "--codegen target-cpu=apple-a14",
            "--codegen target_cpu=apple-a14",
            "--codegen=target-cpu=apple-a14",
            "--codegen=target_cpu=apple-a14",
        ]
        for existing in overrides:
            with self.subTest(existing=existing):
                result = builder.rustflags_for_target("aarch64-apple-ios", existing)
                self.assertEqual(result, existing)
                self.assertEqual(result.replace("_", "-").count("target-cpu"), 1)

    def test_macos_and_ios_simulator_do_not_inject_apple_a12(self) -> None:
        for triple in ("aarch64-apple-darwin", "aarch64-apple-ios-sim"):
            with self.subTest(triple=triple):
                self.assertEqual(builder.rustflags_for_target(triple, ""), "")
                self.assertEqual(
                    builder.rustflags_for_target(triple, "-C link-arg=-foo"),
                    "-C link-arg=-foo",
                )


class TestBuildSliceEnvironment(unittest.TestCase):
    def _run_build_slice_capture_env(
        self,
        triple: str,
        initial_env: dict[str, str],
        release: bool = False,
    ) -> dict[str, str]:
        slice_ = next(s for s in builder.SLICES if s.triple == triple)
        captured: dict[str, str] = {}

        with tempfile.TemporaryDirectory(prefix="arcanine-xcf-test-") as tmp:
            tmp_target = Path(tmp)
            profile_dir = tmp_target / triple / ("release" if release else "debug")
            profile_dir.mkdir(parents=True)
            (profile_dir / builder.LIBRARY_NAME).write_bytes(b"!<arch>\n")

            def fake_run(cmd: list[str], env: dict[str, str] | None = None, capture: bool = False) -> str:
                assert env is not None
                captured.update(env)
                return ""

            with (
                mock.patch.object(builder, "TARGET_DIR", tmp_target),
                mock.patch.object(builder, "run", side_effect=fake_run),
                mock.patch.dict(os.environ, initial_env, clear=True),
            ):
                lib = builder.build_slice(slice_, release=release)
                self.assertEqual(lib, profile_dir / builder.LIBRARY_NAME)

        return captured

    def test_build_slice_sets_apple_a12_for_ios_device(self) -> None:
        env = self._run_build_slice_capture_env("aarch64-apple-ios", {})
        self.assertEqual(env["IPHONEOS_DEPLOYMENT_TARGET"], "26.0")
        self.assertEqual(env["RUSTFLAGS"], "-C target-cpu=apple-a12")

    def test_build_slice_preserves_caller_rustflags_for_ios_device(self) -> None:
        env = self._run_build_slice_capture_env(
            "aarch64-apple-ios",
            {"RUSTFLAGS": "-C link-arg=-foo"},
        )
        self.assertEqual(env["RUSTFLAGS"], "-C link-arg=-foo -C target-cpu=apple-a12")

    def test_build_slice_respects_caller_target_cpu_override(self) -> None:
        env = self._run_build_slice_capture_env(
            "aarch64-apple-ios",
            {"RUSTFLAGS": "-C target-cpu=apple-a14"},
        )
        self.assertEqual(env["RUSTFLAGS"], "-C target-cpu=apple-a14")

    def test_build_slice_leaves_rustflags_unset_for_macos_and_simulator(self) -> None:
        for triple, dep_env in (
            ("aarch64-apple-darwin", "MACOSX_DEPLOYMENT_TARGET"),
            ("aarch64-apple-ios-sim", "IPHONEOS_DEPLOYMENT_TARGET"),
        ):
            with self.subTest(triple=triple):
                env = self._run_build_slice_capture_env(triple, {})
                self.assertEqual(env[dep_env], "26.0")
                self.assertNotIn("RUSTFLAGS", env)

    def test_build_slice_appends_to_cargo_encoded_rustflags_without_touching_rustflags(
        self,
    ) -> None:
        env = self._run_build_slice_capture_env(
            "aarch64-apple-ios",
            {"CARGO_ENCODED_RUSTFLAGS": "-C\x1flink-arg=-foo"},
        )
        self.assertEqual(
            env["CARGO_ENCODED_RUSTFLAGS"],
            "-C\x1flink-arg=-foo\x1f-C\x1ftarget-cpu=apple-a12",
        )
        self.assertNotIn("RUSTFLAGS", env)

        # Even if RUSTFLAGS is also present in the caller environment, Cargo gives
        # CARGO_ENCODED_RUSTFLAGS precedence, so RUSTFLAGS must remain untouched.
        env_both = self._run_build_slice_capture_env(
            "aarch64-apple-ios",
            {
                "CARGO_ENCODED_RUSTFLAGS": "-C\x1flink-arg=-foo",
                "RUSTFLAGS": "-C opt-level=2",
            },
        )
        self.assertEqual(
            env_both["CARGO_ENCODED_RUSTFLAGS"],
            "-C\x1flink-arg=-foo\x1f-C\x1ftarget-cpu=apple-a12",
        )
        self.assertEqual(env_both["RUSTFLAGS"], "-C opt-level=2")

    def test_build_slice_respects_target_cpu_override_in_cargo_encoded_rustflags(
        self,
    ) -> None:
        for encoded in (
            "-C\x1ftarget-cpu=apple-a14",
            "-Ctarget-cpu=apple-a14",
            "-C\x1ftarget_cpu=apple-a14",
            "-Ctarget_cpu=apple-a14",
            "--codegen\x1ftarget_cpu=apple-a14",
            "--codegen=target_cpu=apple-a14",
        ):
            with self.subTest(encoded=encoded):
                env = self._run_build_slice_capture_env(
                    "aarch64-apple-ios",
                    {"CARGO_ENCODED_RUSTFLAGS": encoded},
                )
                self.assertEqual(env["CARGO_ENCODED_RUSTFLAGS"], encoded)
                self.assertNotIn("RUSTFLAGS", env)

    def test_build_slice_preserves_target_specific_ios_rustflags_without_setting_rustflags(
        self,
    ) -> None:
        key = "CARGO_TARGET_AARCH64_APPLE_IOS_RUSTFLAGS"
        env = self._run_build_slice_capture_env(
            "aarch64-apple-ios",
            {key: "-C link-arg=-bar"},
        )
        self.assertEqual(env[key], "-C link-arg=-bar -C target-cpu=apple-a12")
        self.assertNotIn("RUSTFLAGS", env)

        env_override = self._run_build_slice_capture_env(
            "aarch64-apple-ios",
            {key: "-C target_cpu=apple-a14"},
        )
        self.assertEqual(env_override[key], "-C target_cpu=apple-a14")
        self.assertNotIn("RUSTFLAGS", env_override)


class TestWorkspaceAtomicInstructionAudit(unittest.TestCase):
    def test_counts_only_workspace_collab_objects(self) -> None:
        sample = "\n".join(
            [
                "libcollab_ffi.a(compiler_builtins-1234.o):",
                "000000000000000c\tcasal\tw0, w1, [x2]",
                "0000000000000010\tldaxr\tw0, [x2]",
                "libcollab_ffi.a(collab_ffi-abcd.collab_ffi.1-cgu.0.rcgu.o):",
                "0000000000003c8c\tcas\tx9, x10, [x11]",
                "0000000000003cdc\tcasal\tx9, x10, [x11]",
                "0000000000003d10\tldaddal\tx8, x8, [x0]",
                "libcollab_ffi.a(collab_snapshot-ef01.collab_snapshot.2-cgu.0.rcgu.o):",
                "0000000000000120\tswpal\tw8, w8, [x0]",
                "libcollab_ffi.a(std-9999.o):",
                "0000000000000014\tstlxr\tw1, w0, [x2]",
            ]
        )
        lse_count, llsc_count = builder.count_workspace_atomic_instructions(sample)
        self.assertEqual(lse_count, 4)
        self.assertEqual(llsc_count, 0)

    def test_detects_llsc_loops_in_workspace_objects(self) -> None:
        sample = "\n".join(
            [
                "libcollab_ffi.a(collab_ffi-abcd.collab_ffi.1-cgu.0.rcgu.o):",
                "0000000000000020\tldaxr\tx8, [x0]",
                "0000000000000028\tstlxr\tw9, x10, [x0]",
            ]
        )
        lse_count, llsc_count = builder.count_workspace_atomic_instructions(sample)
        self.assertEqual(lse_count, 0)
        self.assertEqual(llsc_count, 2)

    def test_detects_byte_halfword_and_pair_llsc_instructions(self) -> None:
        sample = "\n".join(
            [
                "libcollab_ffi.a(collab_ffi-abcd.collab_ffi.1-cgu.0.rcgu.o):",
                "0000000000000010\tldaxrb\tw8, [x0]",
                "0000000000000014\tstlxrb\tw9, w10, [x0]",
                "0000000000000018\tldxrh\tw8, [x0]",
                "000000000000001c\tstxrh\tw9, w10, [x0]",
                "0000000000000020\tldaxp\tx8, x9, [x0]",
                "0000000000000024\tstlxp\tw10, x8, x9, [x0]",
                "0000000000000028\tldxp\tx8, x9, [x0]",
                "000000000000002c\tstxp\tw10, x8, x9, [x0]",
            ]
        )
        lse_count, llsc_count = builder.count_workspace_atomic_instructions(sample)
        self.assertEqual(lse_count, 0)
        self.assertEqual(llsc_count, 8)

    def test_detects_store_only_and_minmax_lse_instructions(self) -> None:
        sample = "\n".join(
            [
                "libcollab_ffi.a(collab_ffi-abcd.collab_ffi.1-cgu.0.rcgu.o):",
                "0000000000000010\tstaddl\tw8, [x0]",
                "0000000000000014\tldsmaxal\tw8, w9, [x0]",
                "0000000000000018\tstclrlb\tw8, [x0]",
                "000000000000001c\tsteorlh\tw8, [x0]",
                "0000000000000020\tstsetl\tx8, [x0]",
                "0000000000000024\tlduminal\tx8, x9, [x0]",
                "0000000000000028\tstsmaxl\tw8, [x0]",
                "000000000000002c\tcaspal\tx0, x1, x2, x3, [x4]",
            ]
        )
        lse_count, llsc_count = builder.count_workspace_atomic_instructions(sample)
        self.assertEqual(lse_count, 8)
        self.assertEqual(llsc_count, 0)

    def test_does_not_false_positive_on_comments_or_symbol_lines(self) -> None:
        sample = "\n".join(
            [
                "libcollab_ffi.a(collab_ffi-abcd.collab_ffi.1-cgu.0.rcgu.o):",
                "\tcase_label:",
                "_foo_symbol:\tcase_label",
                "0000000000000010\tadrp\tx0, _foo ; \tcase_label",
                "0000000000000014\tmov\tx0, x1 ; \tcasal comment",
                "0000000000000018\tmov\tx0, x1 ; \tldaxr comment",
            ]
        )
        lse_count, llsc_count = builder.count_workspace_atomic_instructions(sample)
        self.assertEqual(lse_count, 0)
        self.assertEqual(llsc_count, 0)


if __name__ == "__main__":
    unittest.main()
