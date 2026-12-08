use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use collab_ffi::arca_abi_version;

fn find_built_library() -> (PathBuf, PathBuf) {
    // Reference a symbol from `collab_ffi` so Cargo always builds the library
    // artifacts before running this integration test.
    let v = arca_abi_version();
    assert_eq!(v.major, 1);

    if let Some(value) = env::var_os("ARCA9_FFI_TEST_LIBRARY") {
        let path = PathBuf::from(value);
        let valid_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                [".dylib", ".so", ".a"].iter().any(|suffix| {
                    name.strip_suffix(suffix).is_some_and(|stem| {
                        stem == "libcollab_ffi" || stem.starts_with("libcollab_ffi-")
                    })
                })
            });
        assert!(
            path.is_absolute() && path.is_file() && valid_name,
            "ARCA9_FFI_TEST_LIBRARY must be an absolute path to a libcollab_ffi library file: {}",
            path.display()
        );
        let mut bytes = [0_u8; 8];
        fs::File::open(&path)
            .and_then(|mut file| file.read_exact(&mut bytes))
            .expect("read ARCA9_FFI_TEST_LIBRARY header");
        let valid_type = if path.extension().is_some_and(|ext| ext == "a") {
            bytes.starts_with(b"!<arch>\n")
        } else if path.extension().is_some_and(|ext| ext == "so") {
            bytes.starts_with(b"\x7fELF")
        } else {
            bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
                || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xcf])
                || bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
                || bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbf])
        };
        assert!(
            valid_type,
            "invalid native library type: {}",
            path.display()
        );
        return (path.parent().expect("library parent").to_path_buf(), path);
    }

    let current_exe = env::current_exe().expect("current_exe");
    let executable_dir = current_exe.parent().expect("executable dir");
    // Cargo's build-dir layout places this test at
    // <profile>/build/collab-ffi/<unit>/out/<executable>.
    let out_layout_profile = executable_dir
        .parent()
        .and_then(Path::parent)
        .filter(|package| package.file_name().is_some_and(|name| name == "collab-ffi"))
        .and_then(Path::parent)
        .filter(|build| build.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .filter(|_| executable_dir.file_name().is_some_and(|name| name == "out"));
    if let Some(profile) = out_layout_profile {
        static LIBRARY: OnceLock<PathBuf> = OnceLock::new();
        let library = LIBRARY.get_or_init(|| cargo_test_library(profile));
        return (
            library.parent().expect("library parent").to_path_buf(),
            library.clone(),
        );
    }
    let deps_dir = executable_dir.to_path_buf();
    let profile_dir = executable_dir.parent().expect("profile dir").to_path_buf();

    let dynamic_candidates = [
        deps_dir.join("libcollab_ffi.dylib"),
        deps_dir.join("libcollab_ffi.so"),
        profile_dir.join("libcollab_ffi.dylib"),
        profile_dir.join("libcollab_ffi.so"),
    ];
    if let Some(newest) = dynamic_candidates
        .iter()
        .filter(|candidate| candidate.is_file())
        .max_by_key(|candidate| candidate.metadata().and_then(|m| m.modified()).ok())
    {
        return (newest.parent().unwrap().to_path_buf(), newest.clone());
    }

    let static_candidates = [
        deps_dir.join("libcollab_ffi.a"),
        profile_dir.join("libcollab_ffi.a"),
    ];
    if let Some(newest) = static_candidates
        .iter()
        .filter(|candidate| candidate.is_file())
        .max_by_key(|candidate| candidate.metadata().and_then(|m| m.modified()).ok())
    {
        return (newest.parent().unwrap().to_path_buf(), newest.clone());
    }

    // Fallback: search `deps_dir` for hashed `libcollab_ffi-*.dylib` / `.a`.
    for entry in fs::read_dir(&deps_dir).expect("read deps_dir").flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("libcollab_ffi")
            && (name.ends_with(".dylib") || name.ends_with(".so") || name.ends_with(".a"))
        {
            return (deps_dir.to_path_buf(), path);
        }
    }

    panic!(
        "could not locate built libcollab_ffi in {} or {}",
        profile_dir.display(),
        deps_dir.display()
    );
}

fn cargo_test_library(profile_dir: &Path) -> PathBuf {
    let profile = profile_dir
        .file_name()
        .and_then(|name| name.to_str())
        .expect("profile name");
    let profile = match profile {
        "debug" => "test",
        "release" => "release",
        custom => custom,
    };
    let parent = profile_dir.parent().expect("profile parent");
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let targets = Command::new(rustc)
        .args(["--print", "target-list"])
        .output()
        .expect("rustc target list");
    assert!(
        targets.status.success(),
        "rustc target-list failed: {}",
        String::from_utf8_lossy(&targets.stderr)
    );
    let target_name = parent.file_name().and_then(|name| name.to_str());
    let target = target_name.filter(|name| {
        String::from_utf8_lossy(&targets.stdout)
            .lines()
            .any(|entry| entry == *name)
    });
    let target_dir = if target.is_some() {
        parent.parent().expect("target root")
    } else {
        parent
    };
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut cargo = Command::new(env!("CARGO"));
    cargo
        .args([
            "test",
            "--locked",
            "--no-run",
            "--test",
            "c_consumer",
            "-p",
            "collab-ffi",
            "--message-format=json",
            "--manifest-path",
        ])
        .arg(manifest)
        .arg("--target-dir")
        .arg(target_dir)
        .arg("--profile")
        .arg(profile);
    if let Some(target) = target {
        cargo.arg("--target").arg(target);
    }
    let output = cargo
        .output()
        .expect("run cargo test --no-run for C consumer library");
    assert!(
        output.status.success(),
        "cargo library discovery failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let suffix = if cfg!(target_os = "macos") {
        ".dylib"
    } else {
        ".so"
    };
    let libraries: BTreeSet<PathBuf> = String::from_utf8(output.stdout)
        .expect("cargo output UTF-8")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| {
            message["reason"] == "compiler-artifact" && message["target"]["name"] == "collab_ffi"
        })
        .flat_map(|message| message["filenames"].as_array().cloned().unwrap_or_default())
        .filter_map(|filename| filename.as_str().map(PathBuf::from))
        .filter(|path| path.to_string_lossy().ends_with(suffix) && path.is_file())
        .collect();
    assert_eq!(
        libraries.len(),
        1,
        "expected one Cargo-reported dynamic library, got {libraries:?}"
    );
    libraries.into_iter().next().expect("one library")
}

/// The expected values of the C consumer, read from the golden files at run time (RM4.4 run 6):
/// the empty runtime and blob (binary-v1-goldens.json), the official registry hash (the registry hash
/// of empty-v4 in block-kernel-v4-goldens.json), and two F1 pins (connector-digests-v1.json).
fn golden_expectations() -> Vec<(&'static str, String)> {
    let kernel: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/conformance/vectors/block-kernel-v4-goldens.json"
    ))
    .expect("block-kernel-v4-goldens.json");
    let empty_case = kernel["cases"]
        .as_array()
        .and_then(|cases| cases.iter().find(|case| case["id"] == "empty-v4"))
        .expect("empty-v4 case");
    let pinned = collab_conformance::pinned_connector_digests();
    let pin = |id: &str| {
        pinned
            .iter()
            .find(|digest| digest.id == id)
            .unwrap_or_else(|| panic!("pinned digest {id}"))
            .state_hash_hex
            .clone()
    };
    let empty = collab_conformance::snapshot_golden("empty");
    // The host command CreateComponent of core.heading@1 (level 2): the bytes come from the
    // host-command goldens (produced by the regeneration command), never from the C source.
    let host_goldens: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../tests/conformance/vectors/host-command-goldens.json"),
        )
        .expect("host-command-goldens.json"),
    )
    .expect("host-command-goldens.json is JSON");
    let create_component = host_goldens["commands"]
        .as_array()
        .and_then(|commands| {
            commands
                .iter()
                .find(|command| command["id"] == "create-component")
        })
        .and_then(|command| command["canonical_cbor_hex"].as_str())
        .expect("the create-component host command golden")
        .to_string();
    vec![
        ("ARCA_HOST_CREATE_COMPONENT_HEX", create_component),
        ("ARCA_EXPECTED_EMPTY_STATE_HASH", empty.kernel_state_hash),
        ("ARCA_EXPECTED_EMPTY_BLOB_HASH", empty.snapshot_blob_hash),
        (
            "ARCA_EXPECTED_REGISTRY_HASH",
            empty_case["registry_hash"]
                .as_str()
                .expect("registry_hash")
                .to_string(),
        ),
        (
            "ARCA_EXPECTED_SAME_GAP_HASH",
            pin("concurrent-runs-same-gap"),
        ),
        (
            "ARCA_EXPECTED_CHILD_BEFORE_PARENT_HASH",
            pin("child-before-parent"),
        ),
    ]
    .into_iter()
    .collect()
}

fn compile_and_run_consumer(
    compiler: &str,
    std_flag: &str,
    extra_flags: &[&str],
    c_source: &Path,
    include_dir: &Path,
    lib_path: &Path,
    out_bin: &Path,
) {
    let lib_dir = lib_path.parent().expect("lib_path parent");
    let mut cmd = Command::new(compiler);
    cmd.arg(std_flag)
        .args(["-Wall", "-Wextra", "-Werror", "-Wpedantic"])
        .args(extra_flags)
        .arg("-I")
        .arg(include_dir)
        .arg(c_source);
    if extra_flags.contains(&"c++") {
        cmd.args(["-x", "none"]);
    }
    cmd.arg(lib_path)
        .arg("-pthread")
        .arg(format!("-Wl,-rpath,{}", lib_dir.display()))
        .arg("-o")
        .arg(out_bin);

    let compile_out = cmd
        .output()
        .unwrap_or_else(|err| panic!("failed to invoke {compiler}: {err}"));
    assert!(
        compile_out.status.success(),
        "{compiler} ({std_flag}) compilation failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&compile_out.stdout),
        String::from_utf8_lossy(&compile_out.stderr)
    );

    // Every expected hash the C consumer checks comes from a golden file, never from the C source (RM4.4 run 6).
    let run_out = Command::new(out_bin)
        .env("DYLD_LIBRARY_PATH", lib_dir)
        .env("LD_LIBRARY_PATH", lib_dir)
        .envs(golden_expectations())
        .output()
        .unwrap_or_else(|err| panic!("failed to run {}: {err}", out_bin.display()));
    assert!(
        run_out.status.success(),
        "C ABI consumer binary ({std_flag}) failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
}

#[test]
fn c11_and_cpp17_consumers_compile_link_and_pass_against_native_abi_v1() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let include_dir = manifest_dir.join("include");
    let c_source = manifest_dir.join("tests").join("c_abi_consumer.c");
    let (_lib_dir, lib_path) = find_built_library();

    // Verify exported symbols in the built native library artifact.
    let nm_out = Command::new("nm")
        .args(["-gU"])
        .arg(&lib_path)
        .output()
        .expect("nm -gU on libcollab_ffi");
    assert!(
        nm_out.status.success(),
        "nm failed: {}",
        String::from_utf8_lossy(&nm_out.stderr)
    );
    let symbols_stdout = String::from_utf8_lossy(&nm_out.stdout);
    // Every defined global `arca_*` symbol, with the platform's leading
    // underscore (Mach-O) removed. A static archive may list a symbol once
    // per member, so the set deduplicates.
    let exported: BTreeSet<String> = symbols_stdout
        .lines()
        .filter_map(|line| line.split_whitespace().last())
        .map(|name| name.strip_prefix('_').unwrap_or(name))
        .filter(|name| name.starts_with("arca_"))
        .map(str::to_string)
        .collect();
    let expected_symbols = [
        "arca_abi_version",
        "arca_abi_check_version",
        "arca_abi_capabilities",
        "arca_abi_layout",
        "arca_status_message",
        "arca_status_code_name",
        "arca_last_thread_error",
        "arca_runtime_last_error",
        "arca_runtime_is_poisoned",
        "arca_runtime_new",
        "arca_runtime_from_snapshot",
        "arca_runtime_destroy",
        "arca_runtime_free",
        "arca_runtime_document_id",
        "arca_runtime_scope_id",
        "arca_runtime_actor_id",
        "arca_runtime_insert_text",
        "arca_runtime_delete_text",
        "arca_runtime_set_mark",
        "arca_runtime_clear_mark",
        "arca_runtime_create_text_comment",
        "arca_runtime_begin_transaction",
        "arca_runtime_execute_command",
        "arca_runtime_execute_host_command",
        "arca_runtime_commit_transaction",
        "arca_runtime_abort_transaction",
        "arca_runtime_transact",
        "arca_runtime_transact_host_command",
        "arca_runtime_transact_projected_host_command",
        "arca_runtime_undo_change",
        "arca_runtime_can_undo",
        "arca_runtime_can_redo",
        "arca_runtime_close_undo_group",
        "arca_runtime_undo",
        "arca_runtime_redo",
        "arca_runtime_anchor_at",
        "arca_runtime_resolve_anchor",
        "arca_runtime_resolve_comment_range",
        "arca_runtime_text_block_order",
        "arca_runtime_table_projection",
        "arca_runtime_chart_projection",
        "arca_runtime_apply_change",
        "arca_runtime_apply_changes",
        "arca_runtime_apply_changes_projected",
        "arca_runtime_projection_cursor",
        "arca_runtime_projection_snapshot",
        "arca_validate_patch_batch",
        "arca_runtime_visible_text",
        "arca_runtime_state_hash",
        "arca_runtime_official_registry_sha256",
        "arca_runtime_state_profiles",
        "arca_runtime_registry_keys",
        "arca_runtime_read",
        "arca_runtime_snapshot",
        "arca_buffer_free",
        "arca_commit_result_free",
        "arca_apply_result_free",
        "arca_snapshot_artifact_free",
        "arca_runtime_set_authoring_privileges",
        "arca_runtime_has_structural_privilege",
        "arca_runtime_last_error_message",
        "arca_runtime_budget_report",
        "arca_runtime_tombstone_subtree_deferred_hash",
        "arca_runtime_undo_depth",
        "arca_runtime_redo_depth",
        "arca_runtime_undo_mark",
        "arca_runtime_undo_to_mark_deferred_hash",
        "arca_runtime_commit_transaction_deferred_hash",
        "arca_runtime_transact_host_command_deferred_hash",
        "arca_runtime_apply_changes_deferred_hash",
        "arca_runtime_undo_deferred_hash",
        "arca_runtime_redo_deferred_hash",
        "arca_runtime_commit_transaction_chunked_deferred_hash",
        "arca_runtime_transact_host_command_chunked_deferred_hash",
        "arca_runtime_seed_successor_with_id_map",
        "arca_deferred_commit_result_free",
        "arca_deferred_apply_result_free",
        "arca_chunked_commit_result_free",
        "arca_undo_to_mark_result_free",
        "arca_runtime_set_principal_id",
        "arca_runtime_principal_id",
        "arca_runtime_set_origin",
        "arca_runtime_origin",
        "arca_runtime_set_acting_for",
        "arca_runtime_acting_for",
        "arca_runtime_tombstone_subtree_chunked_deferred_hash",
        "arca_runtime_exact_budget_report",
    ];
    let expected: BTreeSet<String> = expected_symbols.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        exported,
        expected,
        "built native library {} must export exactly the native ABI v1 symbol set",
        lib_path.display()
    );

    let out_dir = env::temp_dir().join(format!("arcanine-c-consumer-{}", std::process::id()));
    fs::create_dir_all(&out_dir).expect("create temp dir");

    let source_text = fs::read_to_string(&c_source).expect("read the C consumer source");
    for (_, value) in golden_expectations() {
        assert!(
            !source_text.contains(&value),
            "the C consumer source must not hold the golden value {value}"
        );
    }

    let c11_bin = out_dir.join("c_abi_consumer_c11");
    compile_and_run_consumer(
        "clang",
        "-std=c11",
        &["-fsanitize=address,undefined", "-fno-omit-frame-pointer"],
        &c_source,
        &include_dir,
        &lib_path,
        &c11_bin,
    );

    let cpp17_bin = out_dir.join("c_abi_consumer_cpp17");
    compile_and_run_consumer(
        "clang++",
        "-std=c++17",
        &[
            "-x",
            "c++",
            "-fsanitize=address,undefined",
            "-fno-omit-frame-pointer",
        ],
        &c_source,
        &include_dir,
        &lib_path,
        &cpp17_bin,
    );

    let _ = fs::remove_dir_all(&out_dir);
}

const CATALOG_PARITY_CONSUMER_C: &str = r#"#include "arcanine_ffi.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(cond, msg)                                                       \
    do {                                                                       \
        if (!(cond)) {                                                         \
            fprintf(stderr, "FAIL (%s:%d): %s\n", __FILE__, __LINE__, (msg));  \
            return 1;                                                          \
        }                                                                      \
    } while (0)

typedef struct {
    uint8_t *data;
    size_t len;
} OwnedBytes;

static int hex_nibble(char c) {
    if (c >= '0' && c <= '9') {
        return (int)(c - '0');
    }
    if (c >= 'a' && c <= 'f') {
        return 10 + (int)(c - 'a');
    }
    if (c >= 'A' && c <= 'F') {
        return 10 + (int)(c - 'A');
    }
    return -1;
}

static int decode_hex_alloc(const char *hex, OwnedBytes *out) {
    size_t hex_len;
    size_t byte_len;
    size_t i;
    uint8_t *buf;
    out->data = NULL;
    out->len = 0u;
    if (hex == NULL) {
        return 0;
    }
    hex_len = strlen(hex);
    if ((hex_len % 2u) != 0u) {
        return 0;
    }
    byte_len = hex_len / 2u;
    buf = (uint8_t *)malloc(byte_len > 0u ? byte_len : 1u);
    if (buf == NULL) {
        return 0;
    }
    for (i = 0u; i < byte_len; ++i) {
        int hi = hex_nibble(hex[2u * i]);
        int lo = hex_nibble(hex[2u * i + 1u]);
        if (hi < 0 || lo < 0) {
            free(buf);
            return 0;
        }
        buf[i] = (uint8_t)((hi << 4) | lo);
    }
    out->data = buf;
    out->len = byte_len;
    return 1;
}

static int decode_hex_fixed(const char *hex, uint8_t *out, size_t expected_bytes) {
    OwnedBytes tmp;
    if (!decode_hex_alloc(hex, &tmp)) {
        return 0;
    }
    if (tmp.len != expected_bytes) {
        free(tmp.data);
        return 0;
    }
    memcpy(out, tmp.data, expected_bytes);
    free(tmp.data);
    return 1;
}

static int verify_runtime_state(
    const ArcaRuntime *rt,
    const uint8_t expected_hash[32],
    const OwnedBytes *expected_snap,
    size_t read_count,
    const OwnedBytes *read_queries,
    const OwnedBytes *read_views,
    size_t table_count,
    const ArcaId16 *table_ids,
    const OwnedBytes *table_bytes,
    size_t chart_count,
    const ArcaId16 *chart_ids,
    const OwnedBytes *chart_bytes,
    size_t chart_err_count,
    const ArcaId16 *chart_err_ids
) {
    ArcaHash32 state_hash;
    ArcaSnapshotArtifact snap;
    size_t i;

    memset(&state_hash, 0, sizeof(state_hash));
    CHECK(arca_runtime_state_hash(rt, &state_hash) == ARCA_STATUS_OK, "state_hash ok");
    CHECK(memcmp(state_hash.bytes, expected_hash, 32u) == 0, "state_hash matches golden");

    memset(&snap, 0, sizeof(snap));
    CHECK(arca_runtime_snapshot(rt, &snap) == ARCA_STATUS_OK, "snapshot ok");
    CHECK(
        snap.snapshot_blob_bytes.len == (uint64_t)expected_snap->len &&
            (expected_snap->len == 0u ||
             memcmp(snap.snapshot_blob_bytes.ptr, expected_snap->data, expected_snap->len) == 0),
        "snapshot blob matches golden"
    );
    CHECK(
        memcmp(snap.kernel_state_hash.bytes, expected_hash, 32u) == 0,
        "snapshot state_hash matches golden"
    );
    arca_snapshot_artifact_free(&snap);

    for (i = 0u; i < read_count; ++i) {
        ArcaByteBuffer out_buf;
        memset(&out_buf, 0, sizeof(out_buf));
        CHECK(
            arca_runtime_read(
                rt, read_queries[i].data, (uint64_t)read_queries[i].len, &out_buf
            ) == ARCA_STATUS_OK,
            "arca_runtime_read ok"
        );
        CHECK(
            out_buf.len == (uint64_t)read_views[i].len &&
                (read_views[i].len == 0u ||
                 memcmp(out_buf.ptr, read_views[i].data, read_views[i].len) == 0),
            "arca_runtime_read view bytes match golden"
        );
        arca_buffer_free(&out_buf);
    }

    for (i = 0u; i < table_count; ++i) {
        ArcaByteBuffer out_buf;
        memset(&out_buf, 0, sizeof(out_buf));
        CHECK(
            arca_runtime_table_projection(rt, table_ids[i], &out_buf) == ARCA_STATUS_OK,
            "arca_runtime_table_projection ok"
        );
        CHECK(
            out_buf.len == (uint64_t)table_bytes[i].len &&
                (table_bytes[i].len == 0u ||
                 memcmp(out_buf.ptr, table_bytes[i].data, table_bytes[i].len) == 0),
            "table_projection bytes match golden"
        );
        arca_buffer_free(&out_buf);
    }

    for (i = 0u; i < chart_count; ++i) {
        ArcaByteBuffer out_buf;
        memset(&out_buf, 0, sizeof(out_buf));
        CHECK(
            arca_runtime_chart_projection(rt, chart_ids[i], &out_buf) == ARCA_STATUS_OK,
            "arca_runtime_chart_projection ok"
        );
        CHECK(
            out_buf.len == (uint64_t)chart_bytes[i].len &&
                (chart_bytes[i].len == 0u ||
                 memcmp(out_buf.ptr, chart_bytes[i].data, chart_bytes[i].len) == 0),
            "chart_projection bytes match golden"
        );
        arca_buffer_free(&out_buf);
    }

    for (i = 0u; i < chart_err_count; ++i) {
        ArcaByteBuffer out_buf;
        ArcaErrorDetail detail;
        memset(&out_buf, 0, sizeof(out_buf));
        memset(&detail, 0, sizeof(detail));
        CHECK(
            arca_runtime_chart_projection(rt, chart_err_ids[i], &out_buf) ==
                ARCA_STATUS_INVALID_RANGE,
            "chart_projection V2 mismatch returns ARCA_STATUS_INVALID_RANGE"
        );
        CHECK(
            out_buf.ptr == NULL && out_buf.len == 0u && out_buf.owner == NULL,
            "chart_projection error zeroes buffer"
        );
        CHECK(arca_last_thread_error(&detail) == ARCA_STATUS_OK, "last_thread_error ok");
        CHECK(detail.status == ARCA_STATUS_INVALID_RANGE, "last_thread_error status");
        arca_buffer_free(&out_buf);
    }

    return 0;
}

int main(void) {
    ArcaId16 doc_id;
    ArcaId16 scope_id;
    ArcaId16 observer;
    uint8_t expected_hash[32];
    OwnedBytes expected_snap;
    size_t change_count;
    size_t read_count;
    size_t table_count;
    size_t chart_count;
    size_t chart_err_count;
    OwnedBytes *changes = NULL;
    OwnedBytes *read_queries = NULL;
    OwnedBytes *read_views = NULL;
    ArcaId16 *table_ids = NULL;
    OwnedBytes *table_bytes = NULL;
    ArcaId16 *chart_ids = NULL;
    OwnedBytes *chart_bytes = NULL;
    ArcaId16 *chart_err_ids = NULL;
    size_t i;
    int rc = 0;

    memset(&doc_id, 0, sizeof(doc_id));
    memset(&scope_id, 0, sizeof(scope_id));
    memset(observer.bytes, 0xee, sizeof(observer.bytes));
    memset(expected_hash, 0, sizeof(expected_hash));
    expected_snap.data = NULL;
    expected_snap.len = 0u;

    CHECK(decode_hex_fixed(getenv("ARCA_CAT_DOC_ID"), doc_id.bytes, 16u), "doc_id env");
    CHECK(decode_hex_fixed(getenv("ARCA_CAT_SCOPE_ID"), scope_id.bytes, 16u), "scope_id env");
    CHECK(decode_hex_fixed(getenv("ARCA_CAT_STATE_HASH"), expected_hash, 32u), "state_hash env");
    CHECK(decode_hex_alloc(getenv("ARCA_CAT_SNAPSHOT_BLOB"), &expected_snap), "snapshot env");

    CHECK(getenv("ARCA_CAT_CHANGE_COUNT") != NULL, "change_count env");
    CHECK(getenv("ARCA_CAT_READ_COUNT") != NULL, "read_count env");
    CHECK(getenv("ARCA_CAT_TABLE_COUNT") != NULL, "table_count env");
    CHECK(getenv("ARCA_CAT_CHART_COUNT") != NULL, "chart_count env");
    CHECK(getenv("ARCA_CAT_CHART_ERR_COUNT") != NULL, "chart_err_count env");

    change_count = (size_t)strtoull(getenv("ARCA_CAT_CHANGE_COUNT"), NULL, 10);
    read_count = (size_t)strtoull(getenv("ARCA_CAT_READ_COUNT"), NULL, 10);
    table_count = (size_t)strtoull(getenv("ARCA_CAT_TABLE_COUNT"), NULL, 10);
    chart_count = (size_t)strtoull(getenv("ARCA_CAT_CHART_COUNT"), NULL, 10);
    chart_err_count = (size_t)strtoull(getenv("ARCA_CAT_CHART_ERR_COUNT"), NULL, 10);
    CHECK(change_count >= 3u && read_count >= 1u, "non-empty changes and reads");

    changes = (OwnedBytes *)calloc(change_count, sizeof(OwnedBytes));
    CHECK(changes != NULL, "calloc changes");
    read_queries = (OwnedBytes *)calloc(read_count, sizeof(OwnedBytes));
    CHECK(read_queries != NULL, "calloc read_queries");
    read_views = (OwnedBytes *)calloc(read_count, sizeof(OwnedBytes));
    CHECK(read_views != NULL, "calloc read_views");
    if (table_count > 0u) {
        table_ids = (ArcaId16 *)calloc(table_count, sizeof(ArcaId16));
        CHECK(table_ids != NULL, "calloc table_ids");
        table_bytes = (OwnedBytes *)calloc(table_count, sizeof(OwnedBytes));
        CHECK(table_bytes != NULL, "calloc table_bytes");
    }
    if (chart_count > 0u) {
        chart_ids = (ArcaId16 *)calloc(chart_count, sizeof(ArcaId16));
        CHECK(chart_ids != NULL, "calloc chart_ids");
        chart_bytes = (OwnedBytes *)calloc(chart_count, sizeof(OwnedBytes));
        CHECK(chart_bytes != NULL, "calloc chart_bytes");
    }
    if (chart_err_count > 0u) {
        chart_err_ids = (ArcaId16 *)calloc(chart_err_count, sizeof(ArcaId16));
        CHECK(chart_err_ids != NULL, "calloc chart_err_ids");
    }

    for (i = 0u; i < change_count; ++i) {
        char key[64];
        snprintf(key, sizeof(key), "ARCA_CAT_CHANGE_%zu", i);
        CHECK(decode_hex_alloc(getenv(key), &changes[i]), "change hex env");
    }
    for (i = 0u; i < read_count; ++i) {
        char key_q[64];
        char key_v[64];
        snprintf(key_q, sizeof(key_q), "ARCA_CAT_READ_Q_%zu", i);
        snprintf(key_v, sizeof(key_v), "ARCA_CAT_READ_V_%zu", i);
        CHECK(decode_hex_alloc(getenv(key_q), &read_queries[i]), "read query env");
        CHECK(decode_hex_alloc(getenv(key_v), &read_views[i]), "read view env");
    }
    for (i = 0u; i < table_count; ++i) {
        char key_id[64];
        char key_b[64];
        snprintf(key_id, sizeof(key_id), "ARCA_CAT_TABLE_ID_%zu", i);
        snprintf(key_b, sizeof(key_b), "ARCA_CAT_TABLE_BYTES_%zu", i);
        CHECK(decode_hex_fixed(getenv(key_id), table_ids[i].bytes, 16u), "table id env");
        CHECK(decode_hex_alloc(getenv(key_b), &table_bytes[i]), "table bytes env");
    }
    for (i = 0u; i < chart_count; ++i) {
        char key_id[64];
        char key_b[64];
        snprintf(key_id, sizeof(key_id), "ARCA_CAT_CHART_ID_%zu", i);
        snprintf(key_b, sizeof(key_b), "ARCA_CAT_CHART_BYTES_%zu", i);
        CHECK(decode_hex_fixed(getenv(key_id), chart_ids[i].bytes, 16u), "chart id env");
        CHECK(decode_hex_alloc(getenv(key_b), &chart_bytes[i]), "chart bytes env");
    }
    for (i = 0u; i < chart_err_count; ++i) {
        char key_id[64];
        snprintf(key_id, sizeof(key_id), "ARCA_CAT_CHART_ERR_ID_%zu", i);
        CHECK(decode_hex_fixed(getenv(key_id), chart_err_ids[i].bytes, 16u), "chart err id env");
    }

    /* 1. Out-of-order single-change replay (reversed) via arca_runtime_apply_change */
    {
        ArcaRuntime *rt = NULL;
        int saw_pending = 0;
        uint64_t last_pending = 999u;
        CHECK(arca_runtime_new(doc_id, scope_id, observer, &rt) == ARCA_STATUS_OK, "rt new");
        for (i = change_count; i > 0u; --i) {
            size_t idx = i - 1u;
            ArcaApplyResult app;
            memset(&app, 0, sizeof(app));
            CHECK(
                arca_runtime_apply_change(
                    rt, changes[idx].data, (uint64_t)changes[idx].len, &app
                ) == ARCA_STATUS_OK,
                "out-of-order apply_change ok"
            );
            if (app.pending_changes > 0u) {
                saw_pending = 1;
            }
            last_pending = app.pending_changes;
            arca_apply_result_free(&app);
        }
        CHECK(saw_pending == 1, "reversed replay buffered at least one pending change");
        CHECK(last_pending == 0u, "reversed replay drained all pending changes");
        rc = verify_runtime_state(
            rt, expected_hash, &expected_snap, read_count, read_queries, read_views,
            table_count, table_ids, table_bytes, chart_count, chart_ids, chart_bytes,
            chart_err_count, chart_err_ids
        );
        CHECK(arca_runtime_destroy(&rt) == ARCA_STATUS_OK, "destroy reversed rt");
        CHECK(rc == 0, "verify reversed rt");
    }

    /* 2. Out-of-order batch replay (reversed) via arca_runtime_apply_changes */
    {
        ArcaRuntime *rt = NULL;
        ArcaByteSlice *slices = (ArcaByteSlice *)calloc(change_count, sizeof(ArcaByteSlice));
        ArcaApplyResult app;
        CHECK(slices != NULL, "alloc slices");
        for (i = 0u; i < change_count; ++i) {
            size_t idx = change_count - 1u - i;
            slices[i].ptr = changes[idx].data;
            slices[i].len = (uint64_t)changes[idx].len;
        }
        CHECK(arca_runtime_new(doc_id, scope_id, observer, &rt) == ARCA_STATUS_OK, "batch rt new");
        memset(&app, 0, sizeof(app));
        CHECK(
            arca_runtime_apply_changes(rt, slices, (uint64_t)change_count, &app) == ARCA_STATUS_OK,
            "out-of-order apply_changes ok"
        );
        CHECK(app.pending_changes == 0u, "batch apply_changes pending == 0");
        CHECK(
            memcmp(app.state_hash.bytes, expected_hash, 32u) == 0,
            "batch apply_changes state_hash matches"
        );
        arca_apply_result_free(&app);
        free(slices);
        rc = verify_runtime_state(
            rt, expected_hash, &expected_snap, read_count, read_queries, read_views,
            table_count, table_ids, table_bytes, chart_count, chart_ids, chart_bytes,
            chart_err_count, chart_err_ids
        );
        CHECK(arca_runtime_destroy(&rt) == ARCA_STATUS_OK, "destroy batch rt");
        CHECK(rc == 0, "verify batch rt");
    }

    /* 3. Snapshot restore via arca_runtime_from_snapshot */
    {
        ArcaRuntime *restored = NULL;
        CHECK(
            arca_runtime_from_snapshot(
                expected_snap.data, (uint64_t)expected_snap.len, observer, &restored
            ) == ARCA_STATUS_OK,
            "from_snapshot ok"
        );
        rc = verify_runtime_state(
            restored, expected_hash, &expected_snap, read_count, read_queries, read_views,
            table_count, table_ids, table_bytes, chart_count, chart_ids, chart_bytes,
            chart_err_count, chart_err_ids
        );
        CHECK(arca_runtime_destroy(&restored) == ARCA_STATUS_OK, "destroy restored rt");
        CHECK(rc == 0, "verify restored rt");
    }

    for (i = 0u; i < change_count; ++i) {
        free(changes[i].data);
    }
    for (i = 0u; i < read_count; ++i) {
        free(read_queries[i].data);
        free(read_views[i].data);
    }
    for (i = 0u; i < table_count; ++i) {
        free(table_bytes[i].data);
    }
    for (i = 0u; i < chart_count; ++i) {
        free(chart_bytes[i].data);
    }
    free(changes);
    free(read_queries);
    free(read_views);
    free(table_ids);
    free(table_bytes);
    free(chart_ids);
    free(chart_bytes);
    free(chart_err_ids);
    free(expected_snap.data);
    return 0;
}
"#;

fn bytes_to_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn catalog_family_env(family: &collab_conformance::CatalogParityFamily) -> Vec<(String, String)> {
    let mut envs = vec![
        ("ARCA_CAT_DOC_ID".to_string(), family.document_id.to_hex()),
        ("ARCA_CAT_SCOPE_ID".to_string(), family.scope_id.to_hex()),
        (
            "ARCA_CAT_STATE_HASH".to_string(),
            family.kernel_state_hash.clone(),
        ),
        (
            "ARCA_CAT_SNAPSHOT_BLOB".to_string(),
            bytes_to_hex_lower(&family.snapshot_blob_bytes),
        ),
        (
            "ARCA_CAT_CHANGE_COUNT".to_string(),
            family.changes.len().to_string(),
        ),
        (
            "ARCA_CAT_READ_COUNT".to_string(),
            family.reads.len().to_string(),
        ),
        (
            "ARCA_CAT_TABLE_COUNT".to_string(),
            family.table_projections.len().to_string(),
        ),
        (
            "ARCA_CAT_CHART_COUNT".to_string(),
            family.chart_projections.len().to_string(),
        ),
        (
            "ARCA_CAT_CHART_ERR_COUNT".to_string(),
            family.chart_projection_errors.len().to_string(),
        ),
    ];
    for (i, ch) in family.changes.iter().enumerate() {
        envs.push((
            format!("ARCA_CAT_CHANGE_{i}"),
            bytes_to_hex_lower(&ch.canonical_cbor_bytes),
        ));
    }
    for (i, rd) in family.reads.iter().enumerate() {
        envs.push((
            format!("ARCA_CAT_READ_Q_{i}"),
            bytes_to_hex_lower(&rd.query_cbor_bytes),
        ));
        envs.push((
            format!("ARCA_CAT_READ_V_{i}"),
            bytes_to_hex_lower(&rd.view_cbor_bytes),
        ));
    }
    for (i, tp) in family.table_projections.iter().enumerate() {
        envs.push((format!("ARCA_CAT_TABLE_ID_{i}"), tp.component_id.to_hex()));
        envs.push((
            format!("ARCA_CAT_TABLE_BYTES_{i}"),
            bytes_to_hex_lower(&tp.projection_cbor_bytes),
        ));
    }
    for (i, cp) in family.chart_projections.iter().enumerate() {
        envs.push((format!("ARCA_CAT_CHART_ID_{i}"), cp.component_id.to_hex()));
        envs.push((
            format!("ARCA_CAT_CHART_BYTES_{i}"),
            bytes_to_hex_lower(&cp.projection_cbor_bytes),
        ));
    }
    for (i, cpe) in family.chart_projection_errors.iter().enumerate() {
        envs.push((
            format!("ARCA_CAT_CHART_ERR_ID_{i}"),
            cpe.component_id.to_hex(),
        ));
    }
    envs
}

fn compile_consumer_binary(
    compiler: &str,
    std_flag: &str,
    extra_flags: &[&str],
    c_source: &Path,
    include_dir: &Path,
    lib_path: &Path,
    out_bin: &Path,
) {
    let lib_dir = lib_path.parent().expect("lib_path parent");
    let mut cmd = Command::new(compiler);
    cmd.arg(std_flag)
        .args(["-Wall", "-Wextra", "-Werror", "-Wpedantic"])
        .args(extra_flags)
        .arg("-I")
        .arg(include_dir)
        .arg(c_source);
    if extra_flags.contains(&"c++") {
        cmd.args(["-x", "none"]);
    }
    cmd.arg(lib_path)
        .arg("-pthread")
        .arg(format!("-Wl,-rpath,{}", lib_dir.display()))
        .arg("-o")
        .arg(out_bin);

    let compile_out = cmd
        .output()
        .unwrap_or_else(|err| panic!("failed to invoke {compiler}: {err}"));
    assert!(
        compile_out.status.success(),
        "{compiler} ({std_flag}) compilation failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&compile_out.stdout),
        String::from_utf8_lossy(&compile_out.stderr)
    );
}

#[test]
fn c11_and_cpp17_consumers_replay_catalog_parity_families_under_asan_ubsan() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let include_dir = manifest_dir.join("include");
    let (_lib_dir, lib_path) = find_built_library();

    let out_dir = env::temp_dir().join(format!(
        "arcanine-c-catalog-parity-consumer-{}",
        std::process::id()
    ));
    fs::create_dir_all(&out_dir).expect("create temp dir");
    let c_source = out_dir.join("catalog_parity_consumer.c");
    fs::write(&c_source, CATALOG_PARITY_CONSUMER_C).expect("write catalog parity C source");

    let c11_bin = out_dir.join("catalog_parity_c11");
    compile_consumer_binary(
        "clang",
        "-std=c11",
        &["-fsanitize=address,undefined", "-fno-omit-frame-pointer"],
        &c_source,
        &include_dir,
        &lib_path,
        &c11_bin,
    );

    let cpp17_bin = out_dir.join("catalog_parity_cpp17");
    compile_consumer_binary(
        "clang++",
        "-std=c++17",
        &[
            "-x",
            "c++",
            "-fsanitize=address,undefined",
            "-fno-omit-frame-pointer",
        ],
        &c_source,
        &include_dir,
        &lib_path,
        &cpp17_bin,
    );

    let catalog = collab_conformance::catalog_parity_v1_goldens();
    for family_id in ["def-core-table-v1", "def-core-chart-view-v1"] {
        let family = catalog
            .families
            .iter()
            .find(|f| f.id == family_id)
            .unwrap_or_else(|| panic!("missing catalog parity family {family_id}"));
        let envs = catalog_family_env(family);
        for (label, bin) in [("c11", &c11_bin), ("c++17", &cpp17_bin)] {
            let run_out = Command::new(bin)
                .env(
                    "DYLD_LIBRARY_PATH",
                    lib_path.parent().expect("library parent"),
                )
                .env(
                    "LD_LIBRARY_PATH",
                    lib_path.parent().expect("library parent"),
                )
                .envs(envs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .output()
                .unwrap_or_else(|err| panic!("failed to run {}: {err}", bin.display()));
            assert!(
                run_out.status.success(),
                "Catalog parity {label} consumer failed on {family_id}:\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&run_out.stdout),
                String::from_utf8_lossy(&run_out.stderr)
            );
        }
    }

    let _ = fs::remove_dir_all(&out_dir);
}
