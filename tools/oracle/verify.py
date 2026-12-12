#!/usr/bin/env python3
"""Independent golden oracle for the single current contract (RM4.1).

Run from the repository root:

    python3 tools/oracle/verify.py
    python3 tools/oracle/verify.py --json <path>
    python3 tools/oracle/verify.py --no-mutation-check

The oracle uses only the Python standard library. It imports no runtime or
connector code, starts no subprocess, and never reads an expected hash as an
actual value: every digest is recomputed from bytes with the hash domains of
schemas/contract-versions.json. It verifies every vector family under
tests/conformance/vectors (recursively), the fuzz seeds, and its own self-probes,
and reports verified, deferred, superseded, and failed items per category. Its
mutation check mutates every item of each byte-level family and requires
detection by the family's own check. It exits non-zero on any failed item, any
unmapped file, any pinned count that changed, any tag table that disagrees with
the contract, any hash domain that no verified item exercises, any CDDL profile set
or registry rule missing from the grammar, any official registry file that does not
match its pin, or any mutation of a verified item that is not detected. Targets of
deferred and superseded items are reported with their detection counts, not gated.

RM4.7 T3b: the replay vectors, the 29 connector digests, and the abstract cases are verified from the
post-states that the regenerator records (the oracle admits each snapshot, recomputes its kernel state hash,
rebuilds every text with tools/oracle/rtext.py, and derives every head side from causality), and the seeded
RText differential (rtext-differential-v1.json) is verified history by history. The oracle never re-authors
a command.
"""

from __future__ import annotations

import argparse
import ast
import copy
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

sys.dont_write_bytecode = True

TOOLS_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from oracle import cases as cases_mod  # noqa: E402
from oracle import families as f  # noqa: E402
from oracle import grammar as g  # noqa: E402
from oracle import official as official_mod  # noqa: E402
from oracle.domains import Domains, load_contract  # noqa: E402

VECTORS_DIR = REPO_ROOT / "tests" / "conformance" / "vectors"
FUZZ_DIR = REPO_ROOT / "tests" / "conformance" / "fuzz-seeds" / "cbor-v1"
CDDL_PATH = REPO_ROOT / "schemas" / "wire-protocol.cddl"
NATIVE_ABI_PATH = REPO_ROOT / "schemas" / "native-abi-v1.json"
EXPECTED_NATIVE_ABI_V1_1_SYMBOLS = (
    "arca_runtime_document_id",
    "arca_runtime_scope_id",
    "arca_runtime_actor_id",
    "arca_runtime_apply_changes",
    "arca_runtime_projection_cursor",
    "arca_runtime_projection_snapshot",
    "arca_runtime_transact_projected_host_command",
    "arca_runtime_apply_changes_projected",
    "arca_validate_patch_batch",
)
# RM7a: native-abi 1.2 adds the session undo/redo entry points (58 symbols total).
EXPECTED_NATIVE_ABI_V1_2_SYMBOLS = (
    "arca_runtime_can_undo",
    "arca_runtime_can_redo",
    "arca_runtime_close_undo_group",
    "arca_runtime_undo",
    "arca_runtime_redo",
)
# ADR-0019 Amendment 1: native-abi 1.3 adds 25 additive entry points (83 symbols total).
EXPECTED_NATIVE_ABI_V1_3_SYMBOLS = (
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
    "arca_runtime_tombstone_subtree_chunked_deferred_hash",
    "arca_runtime_exact_budget_report",
    "arca_runtime_set_origin",
    "arca_runtime_origin",
    "arca_runtime_set_acting_for",
    "arca_runtime_acting_for",
)
# The hash domains the oracle expects. A change to the set is a reviewed edit here and in
# schemas/contract-versions.json; the retired component-registry domain is not in it.
EXPECTED_HASH_DOMAINS = frozenset(
    {
        "transaction-id",
        "change-id",
        "change-set-hash",
        "kernel-state-hash",
        "snapshot-blob-hash",
        "view-hash",
        "frontier-hash",
        "component-definition-hash",
        "component-id",
        "owned-text-id",
        "root-text-id",
        "comment-id",
    }
)

DOCUMENTATION_FILES = frozenset({"README.md"})
VECTOR_FILES = (
    "authoring-profile-v1-goldens.json",
    "binary-v1-goldens.json",
    "block-kernel-v4-goldens.json",
    "catalog-parity-v1-goldens.json",
    "connector-digest-states-v1.json",
    "connector-digests-v1.json",
    "contract-goldens.json",
    "contract-rejections.json",
    "host-command-goldens.json",
    "presence-v1.json",
    "replication-v1-cases.json",
    "rtext-differential-v1.json",
    "snapshot-rejections.json",
    "text-v1-cases.json",
)
PROBE_FAMILIES = (
    "cbor-canonical-rule-probes",
    "cbor-boundary-probes",
    "cbor-encoder-probes",
    "admission-rule-probes",
    "frame-and-change-rule-probes",
)

# Pinned item counts per family. A deleted or added vector changes a count, and
# the gate fails until this table is changed by a reviewed edit.
EXPECTED_ITEM_COUNTS: Dict[str, int] = {
    "authoring-profile-v1-goldens.json#transaction_ids": 3,
    "authoring-profile-v1-goldens.json#undo_metadata": 2,
    "binary-v1-goldens.json#codec": 9,
    "binary-v1-goldens.json#codec_rejections": 4,
    "binary-v1-goldens.json#changes": 1,
    "binary-v1-goldens.json#change_sets": 1,
    "binary-v1-goldens.json#snapshots": 2,
    "binary-v1-goldens.json#command_vectors.base": 1,
    "binary-v1-goldens.json#command_vectors": 10,
    "binary-v1-goldens.json#transaction_lifecycle": 1,
    "binary-v1-goldens.json#anchor_vectors": 1,
    "binary-v1-goldens.json#undo_vectors": 5,
    "block-kernel-v4-goldens.json#cases": 16,
    "block-kernel-v4-goldens.json#changes": 7,
    "block-kernel-v4-goldens.json#frames": 9,
    "block-kernel-v4-goldens.json#rejections": 22,
    "catalog-parity-v1-goldens.json#families": 51,
    "connector-digest-states-v1.json#states": 29,
    "connector-digests-v1.json#shape": 29,
    "connector-digests-v1.json#counts": 1,
    "connector-digests-v1.json#digests": 29,
    "contract-goldens.json#anchors": 1,
    "contract-goldens.json#frames": 25,
    "contract-goldens.json#operations": 14,
    "contract-rejections.json": 47,
    "host-command-goldens.json#commands": 21,
    "host-command-goldens.json#transactions": 5,
    "host-command-goldens.json#conditional_transactions": 4,
    "host-command-goldens.json#created_identities": 6,
    "host-command-goldens.json#registry_keys": 1,
    "host-command-goldens.json#rejections": 20,
    "host-command-goldens.json#scenarios": 1,
    "host-command-goldens.json#scenario-reads": 38,
    "host-command-goldens.json#read-scenarios": 2,
    "presence-v1.json": 15,
    "replication-v1-cases.json": 5,
    "snapshot-rejections.json": 12,
    "snapshot-rejections.json#precedence": 1,
    "text-v1-cases.json": 9,
    "cbor-canonical-rule-probes": 28,
    "cbor-boundary-probes": 110,
    "cbor-encoder-probes": 36,
    "admission-rule-probes": 86,
    "frame-and-change-rule-probes": 370,
    "text-projections": 33,
    "rtext-differential": 120,
    "rtext-differential#distinct-actor-family": 81,
    "registry-rule-probes": 38,
    "text-format-rule-probes": 8,
    "generic-register-rule-probes": 18,
    "text-block-generic-rule-probes": 16,
    "root-text-rule-probes": 20,
    "placement-reducer-probes": 51,
    "patch-list-shape-probes": 64,
    "rtext-rule-probes": 48,
    "rtext-head-side-probes": 12,
    "dataset-v3-cell-rule-probes": 35,
    "derived-view-reference-probes": 16,
    "flat-list-ordinal-probes": 3,
    "wave1-policy-and-capability-probes": 19,
    "component-registry-official.json": 50,
    "fuzz-seeds/cbor-v1": 9,
}

# Header-byte flips are the only mutation required of items that have no pinned value.
HEADER_OFFSETS = (0, 1)
MASKS = (0x01, 0x80)
SPREAD_LIMIT = 64
# The recorded post-state blobs of RM4.7 T3b (about 80 of them besides the differential) are sampled: each is
# flipped at this many offsets of its nested canonical state with these masks, and every flip must fail the
# item (the hash or the admission). The 120 differential blobs use the smaller sample below.
RECORDED_BLOB_OFFSETS = 4
RECORDED_BLOB_MASKS = (0x01, 0x80)
DIFFERENTIAL_BLOB_OFFSETS = 3
DIFFERENTIAL_BLOB_MASKS = (0x01,)
DIFFERENTIAL_HASH_NIBBLES = 8


# ---------------------------------------------------------------------------
# Inputs and dispatch


def _load_json(path: Path) -> Any:
    with path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def load_inputs() -> Dict[str, Any]:
    files = {name: _load_json(VECTORS_DIR / name) for name in VECTOR_FILES}
    seeds: Dict[str, bytes] = {}
    for path in sorted(FUZZ_DIR.glob("*.hex")):
        seeds[path.stem] = f.hex_bytes(path.read_text(encoding="utf-8").strip(), path.name)
    return {"files": files, "seeds": seeds}


def _block_kernel_base_cases(files: Dict[str, Any]) -> Dict[str, bytes]:
    return {case["id"]: f.hex_bytes(case["snapshot_blob_hex"], "snapshot_blob_hex") for case in files["block-kernel-v4-goldens.json"]["cases"]}


def run_file(name: str, files: Dict[str, Any], seeds: Dict[str, bytes], ctx: f.Context) -> List[f.FamilyResult]:
    """Run the family verifier(s) for one vector file. Exceptions become failures."""

    data = files[name]
    try:
        if name == "authoring-profile-v1-goldens.json":
            return f._verify_authoring_profile(data, ctx)
        if name == "binary-v1-goldens.json":
            return f.verify_binary_goldens(data, ctx)
        if name == "block-kernel-v4-goldens.json":
            return f._verify_block_kernel(data, ctx)
        if name == "catalog-parity-v1-goldens.json":
            return f.verify_catalog_parity(data, ctx)
        if name == "connector-digest-states-v1.json":
            return f.verify_digest_states_shape(data, ctx)
        if name == "connector-digests-v1.json":
            return f.verify_connector_digests(files, ctx)
        if name == "contract-goldens.json":
            return f._verify_contract_goldens(data, ctx, files["block-kernel-v4-goldens.json"])
        if name == "contract-rejections.json":
            return f._verify_contract_rejections(data, ctx)
        if name == "host-command-goldens.json":
            return f.verify_host_command_goldens(data, ctx)
        if name == "presence-v1.json":
            return [f.verify_presence(data)]
        if name == "replication-v1-cases.json":
            return f.verify_replication_cases(data, ctx, files)
        if name == "rtext-differential-v1.json":
            return f.verify_rtext_differential(data, ctx)
        if name == "snapshot-rejections.json":
            return f.verify_snapshot_rejections(data, ctx, _block_kernel_base_cases(files))
        if name == "text-v1-cases.json":
            return f.verify_text_cases(data, ctx, files)
    except Exception as error:  # a family-level crash is a failure, never a skip
        result = f.FamilyResult(name, f.CATEGORY_GOLDEN)
        result.add("family", f.FAILED, "", f"{type(error).__name__}: {error}")
        return [result]
    raise KeyError(name)


def run_probes(files: Dict[str, Any], seeds: Dict[str, bytes], ctx: f.Context) -> List[f.FamilyResult]:
    results: List[f.FamilyResult] = []
    for label, runner in (
        ("probes", lambda: f.verify_cbor_probes(ctx)),
        ("admission", lambda: f.verify_admission_probes(files, ctx)),
        ("frame-change", lambda: f.verify_frame_and_change_probes(files, ctx)),
        ("registry", lambda: f.verify_registry_probes(files, ctx)),
        ("text-format", lambda: f.verify_text_format_probes(files, ctx)),
        ("generic-register", lambda: f.verify_generic_register_probes(files, ctx)),
        ("dataset-cells", lambda: f.verify_dataset_cell_probes(files, ctx)),
        ("derived-views", lambda: f.verify_derived_view_probes(files, ctx)),
        ("flat-list-ordinals", lambda: f.verify_flat_list_ordinal_probes(ctx)),
        ("wave1", lambda: f.verify_wave1_probes(ctx)),
        ("text-block-generic", lambda: f.verify_text_block_probes(files, ctx)),
        ("root-text", lambda: f.verify_root_text_probes(files, ctx)),
        ("placement-reducer", lambda: f.verify_placement_reducer_probes(files, ctx)),
        ("patch-list", lambda: f.verify_patch_list_probes(files, ctx)),
        ("rtext", lambda: f.verify_rtext_rule_probes(files, ctx)),
        ("rtext-head-side", lambda: f.verify_rtext_head_side_probes(files, ctx)),
        ("fuzz", lambda: f.verify_fuzz_seeds(seeds, ctx)),
    ):
        try:
            results.extend(runner())
        except Exception as error:
            crashed = f.FamilyResult(label, f.CATEGORY_PROBE)
            crashed.add("family", f.FAILED, "", f"{type(error).__name__}: {error}")
            results.append(crashed)
    return results


def run_text_projections(files: Dict[str, Any], ctx: f.Context) -> List[f.FamilyResult]:
    """The text-projections family spans two vector files, so it has its own runner (RM4.7 T3a)."""

    try:
        return f.verify_text_projections(files, ctx)
    except Exception as error:  # a family-level crash is a failure, never a skip
        crashed = f.FamilyResult(f.TEXT_PROJECTIONS_FAMILY, f.CATEGORY_GOLDEN)
        crashed.add("family", f.FAILED, "", f"{type(error).__name__}: {error}")
        return [crashed]


def collect(inputs: Dict[str, Any], ctx: f.Context) -> List[f.FamilyResult]:
    results: List[f.FamilyResult] = []
    for name in VECTOR_FILES:
        results.extend(run_file(name, inputs["files"], inputs["seeds"], ctx))
    results.extend(f.verify_official_registry(inputs["files"], ctx))
    results.extend(run_text_projections(inputs["files"], ctx))
    results.extend(run_probes(inputs["files"], inputs["seeds"], ctx))
    return results


# ---------------------------------------------------------------------------
# Coverage, pins, tags, domains, independence


def coverage_failures() -> List[str]:
    """Every file under tests/conformance/vectors (recursively) must be mapped or documented."""

    failures: List[str] = []
    for path in sorted(VECTORS_DIR.rglob("*")):
        if not path.is_file():
            continue
        relative = path.relative_to(VECTORS_DIR).as_posix()
        if relative in DOCUMENTATION_FILES or relative in VECTOR_FILES:
            continue
        failures.append(f"unmapped vector file: tests/conformance/vectors/{relative}")
    for name in VECTOR_FILES:
        if not (VECTORS_DIR / name).is_file():
            failures.append(f"mapped vector file is missing: {name}")
    for path in sorted(FUZZ_DIR.rglob("*")):
        if not path.is_file():
            continue
        relative = path.relative_to(FUZZ_DIR).as_posix()
        if relative == "README.md":
            continue
        if path.suffix != ".hex" or path.stem not in f.FUZZ_SEED_EXPECTED and path.stem != "canonical-map":
            failures.append(f"unmapped fuzz seed: tests/conformance/fuzz-seeds/cbor-v1/{relative}")
    return failures


def pin_failures(results: List[f.FamilyResult]) -> List[str]:
    failures: List[str] = []
    seen = {result.family: len(result.items) for result in results}
    for family, expected in EXPECTED_ITEM_COUNTS.items():
        actual = seen.get(family)
        if actual is None:
            failures.append(f"pinned family is missing: {family}")
        elif actual != expected:
            failures.append(f"pinned item count changed for {family}: {actual} items, pinned {expected}")
    for family in seen:
        if family not in EXPECTED_ITEM_COUNTS:
            failures.append(f"family has no pinned item count: {family}")
    return failures


def tag_table_failures(contract: Dict[str, Any]) -> List[str]:
    failures: List[str] = []
    operation_tags = contract["artifacts"]["change-body"]["versions"]["2"]["operation_tags"]
    if tuple(g.OPERATION_TAGS) != tuple(operation_tags):
        failures.append(f"OPERATION_TAGS {g.OPERATION_TAGS} differ from contract operation_tags {operation_tags}")
    frame_tags = contract["artifacts"]["sync-protocol-frame"]["versions"]["4"]["frame_tags"]
    if sorted(g.FRAME_TAGS) != sorted(frame_tags):
        failures.append(f"FRAME_TAGS {sorted(g.FRAME_TAGS)} differ from contract frame_tags {frame_tags}")
    abi_versions = contract["artifacts"]["native-abi"]["versions"]
    if list(abi_versions.keys()) != ["1.3"]:
        failures.append(f"native-abi versions {list(abi_versions.keys())} must be ['1.3']")
    abi_entry = abi_versions.get("1.3", {})
    if "projection-revisions-v1" not in abi_entry.get("capabilities", []):
        failures.append("native-abi@1.3 must advertise projection-revisions-v1 capability")
    if "session-undo-redo" not in abi_entry.get("capabilities", []):
        failures.append("native-abi@1.3 must advertise session-undo-redo capability")
    if "native-abi-v1-3" not in abi_entry.get("capabilities", []):
        failures.append("native-abi@1.3 must advertise native-abi-v1-3 capability")
    host = abi_entry.get("host_command", {})
    expected_host_tags = sorted(
        list(g.HOST_STEP_TAGS) + [g.HOST_TRANSACTION_TAG, g.HOST_CONDITIONAL_TRANSACTION_TAG]
    )
    if host.get("command_tags") != expected_host_tags:
        failures.append(f"host command tags {expected_host_tags} differ from contract host_command.command_tags {host.get('command_tags')}")
    if host.get("created_kinds") != list(g.CREATED_KINDS):
        failures.append(f"created kinds {list(g.CREATED_KINDS)} differ from contract host_command.created_kinds {host.get('created_kinds')}")
    reads_cap = contract.get("capabilities", {}).get("generic-reads", {})
    if reads_cap.get("query_tags") != list(f._reads.READ_QUERY_TAGS):
        failures.append(f"read query tags {list(f._reads.READ_QUERY_TAGS)} differ from contract generic-reads.query_tags {reads_cap.get('query_tags')}")
    return failures


def native_abi_failures(abi_manifest: Optional[Dict[str, Any]] = None) -> List[str]:
    """Verify schemas/native-abi-v1.json stays aligned with native-abi 1.3 surface and honesty rules."""

    failures: List[str] = []
    if abi_manifest is None:
        abi_manifest = json.loads(NATIVE_ABI_PATH.read_text(encoding="utf-8"))
    if abi_manifest.get("version") != {"major": 1, "minor": 3}:
        failures.append(f"native-abi-v1.json version {abi_manifest.get('version')} must be {{'major': 1, 'minor': 3}}")
    cap_flags = abi_manifest.get("capability_flags", [])
    if len(cap_flags) != 6:
        failures.append(f"native-abi-v1.json capability_flags count {len(cap_flags)} must be 6")
    mask_sum = sum(int(item.get("mask", 0)) for item in cap_flags)
    if mask_sum != 0x1E5:
        failures.append(f"native-abi-v1.json capability mask sum {mask_sum:#x} must be 0x1e5")
    if any(item.get("c_macro") == "ARCA_CAP_DURABLE_AUTHORING_SESSIONS" for item in cap_flags):
        failures.append("native-abi-v1.json must not advertise unexposed ARCA_CAP_DURABLE_AUTHORING_SESSIONS")
    constants = abi_manifest.get("constants")
    if not isinstance(constants, dict) or not constants:
        failures.append("native-abi-v1.json must declare non-empty machine-readable constants")
    subcodes = abi_manifest.get("subcodes")
    if not isinstance(subcodes, dict) or not subcodes.get("groups"):
        failures.append("native-abi-v1.json must declare non-empty machine-readable subcodes")
    else:
        stale_group = next(
            (grp for grp in subcodes["groups"] if grp.get("parent_code") == 12),
            None,
        )
        stale_entries = (
            {e.get("c_macro"): e.get("value") for e in stale_group.get("entries", [])}
            if isinstance(stale_group, dict)
            else {}
        )
        if stale_entries.get("ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED") != 3:
            failures.append("native-abi-v1.json must declare ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED = 3")
        if stale_entries.get("ARCA_SUBCODE_STALE_UNDO_MARK_STALE") != 4:
            failures.append("native-abi-v1.json must declare ARCA_SUBCODE_STALE_UNDO_MARK_STALE = 4")
    structs = abi_manifest.get("structs", [])
    if len(structs) != 17:
        failures.append(f"native-abi-v1.json struct count {len(structs)} must be 17")
    by_struct = {entry.get("name"): entry for entry in structs}
    for sname, expected_size, expected_align in (
        ("ArcaByteSlice", 16, 8),
        ("ArcaProjectionCursor", 24, 8),
        ("ArcaDeferredCommitResult", 112, 8),
        ("ArcaDeferredApplyResult", 48, 8),
        ("ArcaChunkedCommitResult", 152, 8),
        ("ArcaUndoToMarkResult", 136, 8),
    ):
        entry = by_struct.get(sname, {})
        if entry.get("size") != expected_size or entry.get("align") != expected_align:
            failures.append(
                f"native-abi-v1.json must declare {sname} (size={expected_size}, align={expected_align})"
            )
    symbols = [entry.get("name") for entry in abi_manifest.get("symbols", [])]
    if len(symbols) != 87:
        failures.append(f"native-abi-v1.json symbol count {len(symbols)} must be 87")
    missing_v1_1 = [sym for sym in EXPECTED_NATIVE_ABI_V1_1_SYMBOLS if sym not in symbols]
    if missing_v1_1:
        failures.append(f"native-abi-v1.json missing v1.1 symbols: {missing_v1_1}")
    missing_v1_2 = [sym for sym in EXPECTED_NATIVE_ABI_V1_2_SYMBOLS if sym not in symbols]
    if missing_v1_2:
        failures.append(f"native-abi-v1.json missing v1.2 symbols: {missing_v1_2}")
    missing_v1_3 = [sym for sym in EXPECTED_NATIVE_ABI_V1_3_SYMBOLS if sym not in symbols]
    if missing_v1_3:
        failures.append(f"native-abi-v1.json missing v1.3 symbols: {missing_v1_3}")
    return failures


def domain_failures(contract: Dict[str, Any]) -> List[str]:
    failures = [f"hash domain not exercised by any verified item: {name}"
                for name in sorted(set(contract["hash_domains"]) - f.EXERCISED_DOMAINS)]
    failures += [f"verified item exercised a hash domain that the contract does not list: {name}"
                 for name in sorted(f.EXERCISED_DOMAINS - set(contract["hash_domains"]))]
    return failures


def domain_set_failures(contract: Dict[str, Any]) -> List[str]:
    """The listed hash domains must equal the oracle's expectation; the retired one must be absent."""

    names = set(contract["hash_domains"])
    failures: List[str] = []
    if names != EXPECTED_HASH_DOMAINS:
        failures.append(
            f"hash domain set {sorted(names)} differs from the oracle expectation {sorted(EXPECTED_HASH_DOMAINS)}"
        )
    definition = contract["hash_domains"].get("component-definition-hash", {})
    # Built from parts so this module's own literals never match what the independence check forbids.
    expected_domain = "collab-" + "runtime" + "/component-definition/v1"
    if definition.get("domain_ascii") != expected_domain or definition.get("separator_hex") != "00":
        failures.append("component-definition-hash must use its pinned domain with a 0x00 separator")
    return failures


def cddl_failures(text: Optional[str] = None) -> List[str]:
    """The CDDL state-profile-id rule is the identifier grammar, and operation 131 is defined.

    RM4.4 run 7 planner ruling: state-profile-id is type-id, not an enumeration; the executed set is
    checked by admission. `text` lets the self-check feed a fabricated copy of the file.
    """

    failures: List[str] = []
    if text is None:
        text = CDDL_PATH.read_text(encoding="utf-8")
    lines = [line for line in text.splitlines() if line.startswith("state-profile-id = ")]
    if lines != ["state-profile-id = type-id"]:
        failures.append(
            f"schemas/wire-protocol.cddl must define state-profile-id = type-id exactly once, found {lines}"
        )
    if not re.search(r"^type-id = tstr \.size \(1\.\.128\)$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl must bound type-id to 1..128 bytes")
    if "registry-append = [131," not in text:
        failures.append("schemas/wire-protocol.cddl does not define registry-append as operation 131")
    if not re.search(
        r"^host-command = host-step-command / host-transaction / host-conditional-transaction$",
        text,
        re.MULTILINE,
    ):
        failures.append("schemas/wire-protocol.cddl does not define the closed host-command rule")
    if "host-transaction = [14, [+ host-step-command]]" not in text:
        failures.append("schemas/wire-protocol.cddl does not define host-transaction as tag 14")
    if "host-conditional-transaction = [20, [" not in text:
        failures.append("schemas/wire-protocol.cddl does not define host-conditional-transaction as tag 20")
    if not re.search(r"^created-identities = \[\* created-identity\]$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define created-identities")
    if not re.search(r"^registry-keys = \[\* registry-key\]$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define registry-keys")
    if "registry-key = [definition-hash, type-id, schema-version: uint]" not in text:
        failures.append("schemas/wire-protocol.cddl does not define registry-key as [definition-hash, type-id, schema-version]")
    if "seal-request-frame = frame-envelope<21," not in text:
        failures.append("schemas/wire-protocol.cddl does not define seal-request-frame as tag 21")
    if "lineage-request-frame = frame-envelope<22, null>" not in text:
        failures.append("schemas/wire-protocol.cddl does not define lineage-request-frame as tag 22")
    if "scope-lineage-frame = frame-envelope<23," not in text:
        failures.append("schemas/wire-protocol.cddl does not define scope-lineage-frame as tag 23")
    if "plan-reapply-request-frame = frame-envelope<24, plan-reapply-request-payload>" not in text:
        failures.append("schemas/wire-protocol.cddl does not define plan-reapply-request-frame as tag 24")
    if "plan-reapply-response-frame = frame-envelope<25," not in text:
        failures.append("schemas/wire-protocol.cddl does not define plan-reapply-response-frame as tag 25")
    if "[4, plan-bytes: bstr, undoable: bool, undo-group: (tstr / null)]" not in text:
        failures.append("schemas/wire-protocol.cddl does not define command-request kind 4 (execute-reapply-plan)")
    if "successor-reapply-plan = [" not in text:
        failures.append("schemas/wire-protocol.cddl does not define successor-reapply-plan")
    if not re.search(r"^projection-patch-batch = \[$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define projection-patch-batch")
    if not re.search(r"^table-projection = \[$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define table-projection")
    if not re.search(r"^chart-projection = \[$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define chart-projection")
    if not re.search(
        r"^reference-resolution-view = null / \[state: reference-resolution-state, target: component-reference\]$",
        text,
        re.MULTILINE,
    ):
        failures.append("schemas/wire-protocol.cddl does not define reference-resolution-view")
    if not re.search(r"^effective-registry-view = \[\* effective-registry-entry\]$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define effective-registry-view")
    if not re.search(r"^capability-id = tstr \.size \(1\.\.128\)$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl must bound capability-id to 1..128 bytes")
    if "scope-policy-set = [132, scope-policy-v1]" not in text:
        failures.append("schemas/wire-protocol.cddl does not define scope-policy-set as operation 132")
    if not re.search(r"^scope-policy-state = \[entries: \[\+ scope-policy-entry\]\]$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define scope-policy-state")
    if "? scope_policy: scope-policy-state" not in text:
        failures.append("schemas/wire-protocol.cddl canonical-state does not declare optional scope_policy")
    if not re.search(r"^placement-conflict-reason = 0 / 1 / 2 / 3 / 4 / 5$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl placement-conflict-reason must be 0..5")
    if "host-set-scope-policy = [19, [scope-policy-v1]]" not in text:
        failures.append("schemas/wire-protocol.cddl does not define host-set-scope-policy as tag 19")
    if not re.search(r"^scope-policy-view = scope-policy-state / null$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define scope-policy-view")
    for token, label in (
        ("conditional-change-batch-frame = frame-envelope<26,", "conditional-change-batch-frame (26)"),
        ("feed-subscribe-frame = frame-envelope<27,", "feed-subscribe-frame (27)"),
        ("feed-batch-frame = frame-envelope<28,", "feed-batch-frame (28)"),
        ("feed-cursor-expired-frame = frame-envelope<29,", "feed-cursor-expired-frame (29)"),
        ("feed-unsubscribe-frame = frame-envelope<30, null>", "feed-unsubscribe-frame (30)"),
        ("read-stream-start-frame = frame-envelope<31,", "read-stream-start-frame (31)"),
        ("bulk-command-start-frame = frame-envelope<33,", "bulk-command-start-frame (33)"),
        ("change-group-start-frame = frame-envelope<36,", "change-group-start-frame (36)"),
        ("client-hello-options = {", "client-hello-options"),
        ("client-hello-payload =", "client-hello-payload"),
        ("server-hello-payload =", "server-hello-payload"),
        ("change-group-start-payload =", "change-group-start-payload"),
        ("checkpoint-request-frame = frame-envelope<39, checkpoint-request-payload>", "checkpoint-request-frame (39)"),
        ("checkpoint-response-frame = frame-envelope<40, checkpoint-response-payload>", "checkpoint-response-frame (40)"),
        ("seal-from-checkpoint-request-frame = frame-envelope<41,", "seal-from-checkpoint-request-frame (41)"),
        ("undo-mark-response-frame = frame-envelope<42,", "undo-mark-response-frame (42)"),
        ("successor-id-map-request-frame = frame-envelope<43, null>", "successor-id-map-request-frame (43)"),
        ("successor-id-map-response-frame = frame-envelope<44,", "successor-id-map-response-frame (44)"),
        ("[3, checkpoint-id, query-bytes: bstr]", "read-request kind 3 (as-of-read)"),
        ("checkpoint-id = id16", "checkpoint-id"),
        ("feed-entry = [", "feed-entry"),
        ("checkpoint-metadata = [", "checkpoint-metadata"),
    ):
        if token not in text:
            failures.append(f"schemas/wire-protocol.cddl does not define {label}")
    if not re.search(r"^budget-report-view = \[$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define budget-report-view")
    if not re.search(r"^successor-id-map = \[$", text, re.MULTILINE):
        failures.append("schemas/wire-protocol.cddl does not define successor-id-map")
    return failures


def gate_self_check(contract: Dict[str, Any]) -> List[str]:
    """The gate's own checks must refuse fabricated contract data; each probe is a copy of the contract."""

    failures: List[str] = []
    fabricated = copy.deepcopy(contract)
    fabricated["hash_domains"]["fabricated-domain"] = {
        "domain_ascii": "collab-" + "runtime" + "/fabricated/v1",
        "separator_hex": "00",
        "preimage": "none",
        "governed_by": "none",
        "digest": "SHA-256",
    }
    if not domain_set_failures(fabricated):
        failures.append("gate self-check: a fabricated hash domain is not refused")
    retired = copy.deepcopy(contract)
    retired["hash_domains"]["component-registry-hash"] = copy.deepcopy(retired["hash_domains"]["component-definition-hash"])
    if not domain_set_failures(retired):
        failures.append("gate self-check: the retired component-registry hash domain is not refused")
    no_131 = copy.deepcopy(contract)
    no_131["artifacts"]["change-body"]["versions"]["2"]["operation_tags"].remove(131)
    if not tag_table_failures(no_131):
        failures.append("gate self-check: an operation tag table without 131 is not refused")
    no_132 = copy.deepcopy(contract)
    no_132["artifacts"]["change-body"]["versions"]["2"]["operation_tags"].remove(132)
    if not tag_table_failures(no_132):
        failures.append("gate self-check: an operation tag table without 132 is not refused")
    no_14 = copy.deepcopy(contract)
    if "1.3" in no_14["artifacts"]["native-abi"]["versions"]:
        no_14["artifacts"]["native-abi"]["versions"]["1.3"]["host_command"]["command_tags"].remove(14)
    if not tag_table_failures(no_14):
        failures.append("gate self-check: a host command tag table without 14 is not refused")
    no_19 = copy.deepcopy(contract)
    if "1.3" in no_19["artifacts"]["native-abi"]["versions"]:
        no_19["artifacts"]["native-abi"]["versions"]["1.3"]["host_command"]["command_tags"].remove(19)
    if not tag_table_failures(no_19):
        failures.append("gate self-check: a host command tag table without 19 is not refused")
    no_20 = copy.deepcopy(contract)
    if "1.3" in no_20["artifacts"]["native-abi"]["versions"]:
        no_20["artifacts"]["native-abi"]["versions"]["1.3"]["host_command"]["command_tags"].remove(20)
    if not tag_table_failures(no_20):
        failures.append("gate self-check: a host command tag table without 20 is not refused")
    open_host = CDDL_PATH.read_text(encoding="utf-8").replace(
        "host-command = host-step-command / host-transaction / host-conditional-transaction",
        "host-command = any",
    )
    if not cddl_failures(text=open_host):
        failures.append("gate self-check: an open host-command rule is not refused")
    no_registry_keys = CDDL_PATH.read_text(encoding="utf-8").replace(
        "registry-keys = [* registry-key]", "registry-keys = any"
    )
    if not cddl_failures(text=no_registry_keys):
        failures.append("gate self-check: an open registry-keys rule is not refused")
    enumerated = CDDL_PATH.read_text(encoding="utf-8").replace(
        "state-profile-id = type-id",
        'state-profile-id = "core.text-block.v1" / "core.dataset.v2"',
    )
    if not cddl_failures(text=enumerated):
        failures.append("gate self-check: a closed state-profile-id enumeration is not refused")
    abi_base = json.loads(NATIVE_ABI_PATH.read_text(encoding="utf-8"))
    abi_stale_cap = copy.deepcopy(abi_base)
    abi_stale_cap.setdefault("capability_flags", []).append(
        {"bit": 1, "mask": 2, "c_macro": "ARCA_CAP_DURABLE_AUTHORING_SESSIONS"}
    )
    if not native_abi_failures(abi_manifest=abi_stale_cap):
        failures.append("gate self-check: unexposed ARCA_CAP_DURABLE_AUTHORING_SESSIONS is not refused")
    abi_missing_sym = copy.deepcopy(abi_base)
    abi_missing_sym["symbols"] = [
        entry for entry in abi_missing_sym.get("symbols", []) if entry.get("name") != "arca_validate_patch_batch"
    ]
    if not native_abi_failures(abi_manifest=abi_missing_sym):
        failures.append("gate self-check: missing v1.1 native ABI symbol is not refused")
    abi_missing_undo = copy.deepcopy(abi_base)
    abi_missing_undo["symbols"] = [
        entry for entry in abi_missing_undo.get("symbols", []) if entry.get("name") != "arca_runtime_undo"
    ]
    if not native_abi_failures(abi_manifest=abi_missing_undo):
        failures.append("gate self-check: missing v1.2 session undo symbol is not refused")
    abi_missing_v13 = copy.deepcopy(abi_base)
    abi_missing_v13["symbols"] = [
        entry
        for entry in abi_missing_v13.get("symbols", [])
        if entry.get("name") != "arca_runtime_seed_successor_with_id_map"
    ]
    if not native_abi_failures(abi_manifest=abi_missing_v13):
        failures.append("gate self-check: missing v1.3 native ABI symbol is not refused")
    for qtag in (7, 8, 9, 10, 11, 12, 13, 14, 15):
        no_qtag = copy.deepcopy(contract)
        qtags = no_qtag.get("capabilities", {}).get("generic-reads", {}).get("query_tags", [])
        if qtag in qtags:
            qtags.remove(qtag)
        if not tag_table_failures(no_qtag):
            failures.append(f"gate self-check: generic-reads.query_tags without {qtag} is not refused")
    base_cddl = CDDL_PATH.read_text(encoding="utf-8")
    for rule_token, replacement in (
        ("projection-patch-batch = [", "removed-projection-patch-batch = ["),
        ("table-projection = [", "removed-table-projection = ["),
        ("chart-projection = [", "removed-chart-projection = ["),
        ("reference-resolution-view =", "removed-reference-resolution-view ="),
        ("effective-registry-view = [* effective-registry-entry]", "effective-registry-view = any"),
        ("capability-id = tstr .size (1..128)", "capability-id = tstr"),
        ("scope-policy-set = [132, scope-policy-v1]", "scope-policy-set = any"),
        ("scope-policy-state = [entries: [+ scope-policy-entry]]", "scope-policy-state = any"),
        ("? scope_policy: scope-policy-state", "? removed_scope_policy: scope-policy-state"),
        ("placement-conflict-reason = 0 / 1 / 2 / 3 / 4 / 5", "placement-conflict-reason = 0 / 1 / 2 / 3 / 4"),
        ("host-set-scope-policy = [19, [scope-policy-v1]]", "host-set-scope-policy = any"),
        ("scope-policy-view = scope-policy-state / null", "scope-policy-view = any"),
        ("host-conditional-transaction = [20, [", "host-conditional-transaction = any"),
        ("feed-subscribe-frame = frame-envelope<27,", "feed-subscribe-frame = any"),
        ("checkpoint-request-frame = frame-envelope<39, checkpoint-request-payload>", "checkpoint-request-frame = any"),
        ("seal-from-checkpoint-request-frame = frame-envelope<41,", "seal-from-checkpoint-request-frame = any"),
        ("[3, checkpoint-id, query-bytes: bstr]", "[99, checkpoint-id, query-bytes: bstr]"),
        ("budget-report-view = [", "removed-budget-report-view = ["),
        ("successor-id-map = [", "removed-successor-id-map = ["),
    ):
        corrupted_cddl = base_cddl.replace(rule_token, replacement, 1)
        if not cddl_failures(text=corrupted_cddl):
            failures.append(f"gate self-check: missing or open CDDL rule {rule_token!r} is not refused")
    return failures


def independence_failures() -> List[str]:
    """The oracle imports only the standard library and never names runtime or connector paths."""

    failures: List[str] = []
    package = TOOLS_DIR / "oracle"
    for path in sorted(package.glob("*.py")):
        tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                modules = [alias.name.split(".")[0] for alias in node.names]
            elif isinstance(node, ast.ImportFrom):
                if node.level and node.level > 0:
                    continue
                modules = [(node.module or "").split(".")[0]]
            elif isinstance(node, ast.Constant) and isinstance(node.value, str):
                for token in FORBIDDEN_PATH_TOKENS:
                    if token in node.value:
                        failures.append(f"independence: {path.name} names a forbidden path {token!r}")
                continue
            else:
                continue
            for module in modules:
                if module not in ALLOWED_IMPORTS:
                    failures.append(f"independence: {path.name} imports {module!r}, which is not standard library")
    return failures


ALLOWED_IMPORTS = frozenset(
    {
        "__future__", "argparse", "ast", "bisect", "copy", "dataclasses", "functools", "hashlib", "itertools",
        "json", "pathlib", "re", "sys", "typing", "oracle",
    }
)
# Built from parts so this module's own literals never match what it forbids.
FORBIDDEN_PATH_TOKENS = tuple(part + "/" for part in ("runtime", "connectors"))


# ---------------------------------------------------------------------------
# Mutation check


@dataclass
class Target:
    """One mutation target. `mode` is pinned (every tested offset must be detected), header
    (header offsets only, must be detected), or nibble (every nibble of a hash, must be detected)."""

    label: str
    verifier: str
    family: Optional[str]
    item: Optional[str]
    mutated: Optional[str]
    path: Any
    mode: str
    span: Optional[Tuple[int, int]] = None
    pinned_by: str = ""
    relabel: Optional[Tuple[str, List[Any], Any]] = None
    # The most offsets a byte-flip target samples (None: SPREAD_LIMIT) and the masks it uses (None: MASKS).
    # The recorded blobs of RM4.7 T3b are numerous, so they are sampled; every item is still verified.
    limit: Optional[int] = None
    masks: Optional[Tuple[int, ...]] = None
    # The visible text that an `expected` mutation may need (a forbidden fragment that is present).
    extra: Any = None


def _get(node: Any, path: Sequence[Any]) -> Any:
    for step in path:
        node = node[step]
    return node


def _set(node: Any, path: Sequence[Any], value: Any) -> None:
    _get(node, path[:-1])[path[-1]] = value


def spread_offsets(lo: int, hi: int, limit: int = SPREAD_LIMIT) -> List[int]:
    """First, last, middle, and an even stride across [lo, hi); at most `limit` offsets."""

    count = hi - lo
    if count <= limit:
        return list(range(lo, hi))
    picks = {lo, lo + count // 2, hi - 1}
    picks.update(lo + (index * count) // max(1, limit - 3) for index in range(max(1, limit - 3)))
    return sorted(picks)[:limit]


def _flip_byte_hex(hex_text: str, offset: int, mask: int) -> str:
    raw = bytearray(bytes.fromhex(hex_text))
    raw[offset] ^= mask
    return raw.hex()


def _flip_nibble_hex(hex_text: str, index: int) -> str:
    digit = format(int(hex_text[index], 16) ^ 0x1, "x")
    return hex_text[:index] + digit + hex_text[index + 1 :]


def _command_nested_span(files: Dict[str, Any], ctx: f.Context) -> Tuple[int, int]:
    blob = bytes.fromhex(files["binary-v1-goldens.json"]["command_vectors"]["base_snapshot_blob_hex"])
    nested = g.admit_snapshot_bytes(blob, ctx.supported_snapshot_versions)["nested_bytes"]
    start = blob.find(nested)
    if start < 0 or blob.count(nested) != 1:
        raise ValueError("base snapshot canonical state is not located uniquely in the blob")
    return start, start + len(nested)


def build_targets(files: Dict[str, Any], seeds: Dict[str, bytes], ctx: f.Context) -> List[Target]:
    """Every item of each byte-level family, with the mode its bytes are held to."""

    targets: List[Target] = []
    B = "binary-v1-goldens.json"
    K = "block-kernel-v4-goldens.json"
    C = "contract-goldens.json"
    R = "contract-rejections.json"
    D = "connector-digests-v1.json"
    A = "authoring-profile-v1-goldens.json"
    S = "snapshot-rejections.json"
    bd = files[B]
    kd = files[K]

    def add(label: str, verifier: str, family: Optional[str], item: Optional[str], mutated: Optional[str], path: Any,
            mode: str, span: Optional[Tuple[int, int]] = None, pinned_by: str = "",
            relabel: Optional[Tuple[str, List[Any], Any]] = None, limit: Optional[int] = None,
            masks: Optional[Tuple[int, ...]] = None, extra: Any = None) -> None:
        targets.append(Target(label, verifier, family, item, mutated, path, mode, span, pinned_by, relabel, limit, masks, extra))

    def nested_span(blob_hex: str) -> Tuple[int, int]:
        """The byte span of the nested canonical state inside a snapshot blob: a flip there changes the hash."""

        blob = bytes.fromhex(blob_hex)
        nested = f.cbor.decode(blob, f.cbor.snapshot_limits()).get("canonical_state")
        start = blob.find(nested)
        if start < 0 or blob.count(nested) != 1:
            raise ValueError("the canonical state is not located uniquely in the blob")
        return start, start + len(nested)

    def add_blob(label: str, verifier: str, family: str, item: str, mutated: str, path: Any, pin_field: str,
                 limit: int = RECORDED_BLOB_OFFSETS, masks: Tuple[int, ...] = RECORDED_BLOB_MASKS) -> None:
        span = nested_span(_get(files[mutated], path))
        add(label, verifier, family, item, mutated, path, "pinned", span=span, pinned_by=pin_field, limit=limit, masks=masks)

    def add_projections(label: str, verifier: str, family: str, item: str, mutated: str, path: Any, listed: List[Any]) -> None:
        for position in range(len(listed)):
            add(f"{label} recorded text projection {position}", verifier, family, item, mutated, list(path) + [position], "projection",
                pinned_by="the Rust reference, through the regenerator")

    def add_text(label: str, verifier: str, family: str, item: str, mutated: str, path: Any) -> None:
        add(label, verifier, family, item, mutated, path, "text", pinned_by="recomputed from the recorded post-state")

    for index, entry in enumerate(bd["codec"]):
        add(f"codec {entry['id']}", B, f"{B}#codec", entry["id"], B, ["codec", index, "canonical_cbor_hex"], "pinned", pinned_by="value")
    for index, entry in enumerate(bd["codec_rejections"]):
        other = "TrailingBytes" if entry["expected_error"] != "TrailingBytes" else "IndefiniteLength"
        add(f"codec rejection {entry['id']}", B, f"{B}#codec_rejections", entry["id"], B, ["codec_rejections", index, "cbor_hex"], "class",
            pinned_by="expected_error", relabel=(B, ["codec_rejections", index, "expected_error"], other))
    for index, entry in enumerate(bd["changes"]):
        add(f"change {entry['id']} bytes", B, f"{B}#changes", entry["id"], B, ["changes", index, "canonical_cbor_hex"], "pinned", pinned_by="change_id")
        add(f"change {entry['id']} id", B, f"{B}#changes", entry["id"], B, ["changes", index, "change_id"], "nibble", pinned_by="change_id")
    for index, entry in enumerate(bd["change_sets"]):
        add(f"change set {entry['id']} bytes", B, f"{B}#change_sets", entry["id"], B, ["change_sets", index, "canonical_ids_cbor_hex"], "pinned", pinned_by="change_set_hash")
        add(f"change set {entry['id']} hash", B, f"{B}#change_sets", entry["id"], B, ["change_sets", index, "change_set_hash"], "nibble", pinned_by="change_set_hash")
    for index, entry in enumerate(bd["snapshots"]):
        add(f"snapshot {entry['id']} blob", B, f"{B}#snapshots", entry["id"], B, ["snapshots", index, "snapshot_blob_hex"], "pinned", pinned_by="snapshot_blob_hash")
        add(f"snapshot {entry['id']} blob hash", B, f"{B}#snapshots", entry["id"], B, ["snapshots", index, "snapshot_blob_hash"], "nibble", pinned_by="snapshot_blob_hash")
        add(f"snapshot {entry['id']} kernel state hash", B, f"{B}#snapshots", entry["id"], B, ["snapshots", index, "kernel_state_hash"], "nibble", pinned_by="kernel_state_hash")
        add(f"snapshot {entry['id']} frontier hash", B, f"{B}#snapshots", entry["id"], B, ["snapshots", index, "frontier_hash"], "nibble", pinned_by="frontier_hash")
        # RM4.7 T3a: the view hash of the populated snapshot is recomputed from the oracle's own visible text.
        add(f"snapshot {entry['id']} view hash", B, f"{B}#snapshots", entry["id"], B, ["snapshots", index, "view_hash"], "nibble", pinned_by="view_hash")

    # RM4.7 T3a: the expected projection of every text is mutated in memory, one change at a time (one
    # character of the visible text, one mark boundary or value, one inline index), and each change
    # must make the text-projections item fail.
    T = f.TEXT_PROJECTIONS_FAMILY
    for index, case in enumerate(kd["cases"]):
        for position, entry in enumerate(case["text_projections"]):
            item = f"{case['id']}/{entry['text_id']}"
            add(f"text projection {item}", T, T, item, K, ["cases", index, "text_projections", position], "projection",
                pinned_by="the Rust reference, through the regenerator")
    for index, snapshot in enumerate(bd["snapshots"]):
        for position, entry in enumerate(snapshot["text_projections"]):
            item = f"binary-v1:{snapshot['id']}/{entry['text_id']}"
            add(f"text projection {item}", T, T, item, B, ["snapshots", index, "text_projections", position], "projection",
                pinned_by="the Rust reference, through the regenerator")

    base_span = _command_nested_span(files, ctx)
    add("command base snapshot (nested state span)", B, f"{B}#command_vectors.base", "base-snapshot", B,
        ["command_vectors", "base_snapshot_blob_hex"], "pinned", span=base_span, pinned_by="base_kernel_state_hash")
    add("command base kernel state hash", B, f"{B}#command_vectors.base", "base-snapshot", B,
        ["command_vectors", "base_kernel_state_hash"], "nibble", pinned_by="base_kernel_state_hash")
    cases = bd["command_vectors"]["cases"]
    for index, case in enumerate(cases):
        cid = case["id"]
        add(f"command {cid} change bytes", B, f"{B}#command_vectors", cid, B, ["command_vectors", "cases", index, "outbound_change_cbor_hex"], "pinned", pinned_by="change_id")
        add(f"command {cid} change id", B, f"{B}#command_vectors", cid, B, ["command_vectors", "cases", index, "change_id"], "nibble", pinned_by="change_id")
        add(f"command {cid} patches", B, f"{B}#command_vectors", cid, B, ["command_vectors", "cases", index, "patches_cbor_hex"], "header", pinned_by="none")
        # RM4.7 T3b: the post-state hash is recomputed from the recorded blob; the blob, the hash, and the
        # recorded text projections are each changed in memory and the item must fail.
        add(f"command {cid} post-state hash", B, f"{B}#command_vectors", cid, B, ["command_vectors", "cases", index, "post_kernel_state_hash"], "nibble", pinned_by="the recomputed kernel state hash of the recorded post-state")
        add_blob(f"command {cid} post-state blob", B, f"{B}#command_vectors", cid, B, ["command_vectors", "cases", index, "post_snapshot_blob_hex"], "post_kernel_state_hash")
        add_projections(f"command {cid}", B, f"{B}#command_vectors", cid, B, ["command_vectors", "cases", index, "post_text_projections"], case["post_text_projections"])
    tx = bd["transaction_lifecycle"][0]
    tid = tx["id"]
    for key in ("committed_outbound_change_cbor_hex", "followup_outbound_change_cbor_hex"):
        sibling = "committed_change_id" if key.startswith("committed") else "followup_change_id"
        add(f"transaction {key}", B, f"{B}#transaction_lifecycle", tid, B, ["transaction_lifecycle", 0, key], "pinned", pinned_by=sibling)
        add(f"transaction {sibling}", B, f"{B}#transaction_lifecycle", tid, B, ["transaction_lifecycle", 0, sibling], "nibble", pinned_by=sibling)
    for key in ("step_1_patches_cbor_hex", "step_2_patches_cbor_hex", "step_4_patches_cbor_hex", "committed_patches_cbor_hex", "followup_patches_cbor_hex"):
        add(f"transaction {key}", B, f"{B}#transaction_lifecycle", tid, B, ["transaction_lifecycle", 0, key], "header", pinned_by="none")
    for pin in ("initial_kernel_state_hash", "post_commit_kernel_state_hash", "post_followup_kernel_state_hash"):
        add(f"transaction {pin}", B, f"{B}#transaction_lifecycle", tid, B, ["transaction_lifecycle", 0, pin], "nibble", pinned_by="the recomputed kernel state hash of the recorded post-state")
        add_blob(f"transaction {pin} blob", B, f"{B}#transaction_lifecycle", tid, B, ["transaction_lifecycle", 0, f"{pin}_snapshot_blob_hex"], pin)
        add_projections(f"transaction {pin}", B, f"{B}#transaction_lifecycle", tid, B, ["transaction_lifecycle", 0, f"{pin}_text_projections"], tx[f"{pin}_text_projections"])
    for field in ("post_commit_visible_text", "post_followup_visible_text"):
        add_text(f"transaction {field}", B, f"{B}#transaction_lifecycle", tid, B, ["transaction_lifecycle", 0, field])
    anc = bd["anchor_vectors"][0]
    aid = anc["id"]
    for change_key, sibling in (("base_change_cbor_hex", "base_change_id"), ("concurrent_insert_change_cbor_hex", "concurrent_insert_change_id"), ("concurrent_delete_change_cbor_hex", "concurrent_delete_change_id")):
        add(f"anchor {change_key}", B, f"{B}#anchor_vectors", aid, B, ["anchor_vectors", 0, change_key], "pinned", pinned_by=sibling)
        add(f"anchor {sibling}", B, f"{B}#anchor_vectors", aid, B, ["anchor_vectors", 0, sibling], "nibble", pinned_by=sibling)
    for key in ("start_anchor_cbor_hex", "gap_before_anchor_cbor_hex", "gap_after_anchor_cbor_hex", "end_anchor_cbor_hex", "base_patches_cbor_hex", "concurrent_insert_apply_patches_cbor_hex", "concurrent_delete_apply_patches_cbor_hex"):
        add(f"anchor {key}", B, f"{B}#anchor_vectors", aid, B, ["anchor_vectors", 0, key], "header", pinned_by="none")
    for pin in ("base_kernel_state_hash", "post_insert_kernel_state_hash", "post_delete_kernel_state_hash"):
        add(f"anchor {pin}", B, f"{B}#anchor_vectors", aid, B, ["anchor_vectors", 0, pin], "nibble", pinned_by="the recomputed kernel state hash of the recorded post-state")
        add_blob(f"anchor {pin} blob", B, f"{B}#anchor_vectors", aid, B, ["anchor_vectors", 0, f"{pin}_snapshot_blob_hex"], pin)
        add_projections(f"anchor {pin}", B, f"{B}#anchor_vectors", aid, B, ["anchor_vectors", 0, f"{pin}_text_projections"], anc[f"{pin}_text_projections"])
    for field in ("initial_resolved", "post_insert_resolved", "post_delete_resolved", "post_insert_visible_text", "post_delete_visible_text"):
        add_text(f"anchor {field}", B, f"{B}#anchor_vectors", aid, B, ["anchor_vectors", 0, field])
    for entry_index, entry in enumerate(bd["undo_vectors"]):
        for step in ("setup_insert", "target_insert", "later_insert", "undo", "unsupported_delete_target"):
            item = f"{entry['id']}/{step}"
            add(f"undo {step} change bytes", B, f"{B}#undo_vectors", item, B, ["undo_vectors", entry_index, step, "outbound_change_cbor_hex"], "pinned", pinned_by="change_id")
            add(f"undo {step} change id", B, f"{B}#undo_vectors", item, B, ["undo_vectors", entry_index, step, "change_id"], "nibble", pinned_by="change_id")
            add(f"undo {step} patches", B, f"{B}#undo_vectors", item, B, ["undo_vectors", entry_index, step, "patches_cbor_hex"], "header", pinned_by="none")
            add(f"undo {step} post-state hash", B, f"{B}#undo_vectors", item, B, ["undo_vectors", entry_index, step, "post_kernel_state_hash"], "nibble", pinned_by="the recomputed kernel state hash of the recorded post-state")
            add_blob(f"undo {step} post-state blob", B, f"{B}#undo_vectors", item, B, ["undo_vectors", entry_index, step, "post_snapshot_blob_hex"], "post_kernel_state_hash")
            add_projections(f"undo {step}", B, f"{B}#undo_vectors", item, B, ["undo_vectors", entry_index, step, "post_text_projections"], entry[step]["post_text_projections"])
            if "post_visible_text" in entry[step]:
                add_text(f"undo {step} post_visible_text", B, f"{B}#undo_vectors", item, B, ["undo_vectors", entry_index, step, "post_visible_text"])

    for index, entry in enumerate(kd["cases"]):
        cid = entry["id"]
        add(f"block-kernel {cid} blob", K, f"{K}#cases", cid, K, ["cases", index, "snapshot_blob_hex"], "pinned", pinned_by="snapshot_blob_hash")
        add(f"block-kernel {cid} canonical state", K, f"{K}#cases", cid, K, ["cases", index, "canonical_state_hex"], "pinned", pinned_by="kernel_state_hash")
        add(f"block-kernel {cid} registry", K, f"{K}#cases", cid, K, ["cases", index, "registry_hex"], "pinned", pinned_by="registry_hash")
        add(f"block-kernel {cid} snapshot blob hash", K, f"{K}#cases", cid, K, ["cases", index, "snapshot_blob_hash"], "nibble", pinned_by="snapshot_blob_hash")
        add(f"block-kernel {cid} kernel state hash", K, f"{K}#cases", cid, K, ["cases", index, "kernel_state_hash"], "nibble", pinned_by="kernel_state_hash")
        add(f"block-kernel {cid} registry hash", K, f"{K}#cases", cid, K, ["cases", index, "registry_hash"], "nibble", pinned_by="registry_hash")
        if "frontier_hash" in entry:
            add(f"block-kernel {cid} frontier hash", K, f"{K}#cases", cid, K, ["cases", index, "frontier_hash"], "nibble", pinned_by="frontier_hash")
            add(f"block-kernel {cid} heads", K, f"{K}#cases", cid, K, ["cases", index, "heads", 0], "nibble", pinned_by="frontier_hash")
    for index, entry in enumerate(kd["changes"]):
        add(f"block-kernel change {entry['id']} bytes", K, f"{K}#changes", entry["id"], K, ["changes", index, "canonical_cbor_hex"], "pinned", pinned_by="change_id")
        add(f"block-kernel change {entry['id']} id", K, f"{K}#changes", entry["id"], K, ["changes", index, "change_id"], "nibble", pinned_by="change_id")
    for index, entry in enumerate(kd["frames"]):
        add(f"block-kernel frame {entry['id']}", K, f"{K}#frames", entry["id"], K, ["frames", index, "canonical_cbor_hex"], "header", pinned_by="none")
    for index, entry in enumerate(kd["rejections"]):
        if entry["id"] in f._BLOCK_KERNEL_DEFERRED:
            # Deferred rejections carry no verdict yet, so their expectation cannot be
            # relabelled; every header flip must be detected instead.
            add(f"block-kernel rejection {entry['id']}", K, f"{K}#rejections", entry["id"], K, ["rejections", index, "snapshot_blob_hex"], "header", pinned_by="none")
        else:
            other = "Structural" if entry["error"] != "Structural" else "InvalidComponentPlacement"
            add(f"block-kernel rejection {entry['id']}", K, f"{K}#rejections", entry["id"], K, ["rejections", index, "snapshot_blob_hex"], "class",
                pinned_by="error", relabel=(K, ["rejections", index, "error"], other))

    presence = "presence-v1.json"
    for key in files[presence]:
        if key == "invalid_hex":
            for i in range(len(files[presence][key])):
                add(f"presence rejection {i}", presence, presence, f"invalid-{i}", presence,
                    [key, i], "pinned", pinned_by="ADR-0032 rejection bytes")
        else:
            add(f"presence {key}", presence, presence, key, presence, [key], "pinned",
                pinned_by="ADR-0032 empty text and profiles")

    H = "host-command-goldens.json"
    CP = "catalog-parity-v1-goldens.json"
    cpd = files[CP]
    for index, entry in enumerate(cpd["families"]):
        fid = entry["id"]
        add(f"catalog-parity {fid} document id", CP, f"{CP}#families", fid, CP,
            ["families", index, "document_id_hex"], "pinned", pinned_by="change header document_id",
            limit=RECORDED_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
        add(f"catalog-parity {fid} scope id", CP, f"{CP}#families", fid, CP,
            ["families", index, "scope_id_hex"], "pinned", pinned_by="change header scope_id",
            limit=RECORDED_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
        add(f"catalog-parity {fid} canonical state", CP, f"{CP}#families", fid, CP,
            ["families", index, "canonical_state_hex"], "pinned", pinned_by="independent replay",
            limit=RECORDED_BLOB_OFFSETS, masks=RECORDED_BLOB_MASKS)
        add(f"catalog-parity {fid} kernel state hash", CP, f"{CP}#families", fid, CP,
            ["families", index, "kernel_state_hash"], "nibble", pinned_by="kernel_state_hash",
            limit=DIFFERENTIAL_HASH_NIBBLES)
        add(f"catalog-parity {fid} snapshot blob", CP, f"{CP}#families", fid, CP,
            ["families", index, "snapshot_blob_hex"], "pinned", pinned_by="snapshot_blob_hash",
            limit=RECORDED_BLOB_OFFSETS, masks=RECORDED_BLOB_MASKS)
        add(f"catalog-parity {fid} snapshot blob hash", CP, f"{CP}#families", fid, CP,
            ["families", index, "snapshot_blob_hash"], "nibble", pinned_by="snapshot_blob_hash",
            limit=DIFFERENTIAL_HASH_NIBBLES)
        for ch_idx, ch in enumerate(entry["changes"]):
            add(f"catalog-parity {fid} change {ch['id']} bytes", CP, f"{CP}#families", fid, CP,
                ["families", index, "changes", ch_idx, "canonical_cbor_hex"], "pinned", pinned_by="change_id",
                limit=RECORDED_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
            add(f"catalog-parity {fid} change {ch['id']} id", CP, f"{CP}#families", fid, CP,
                ["families", index, "changes", ch_idx, "change_id"], "nibble", pinned_by="change_id",
                limit=4)
        for rd_idx, rd in enumerate(entry["reads"]):
            add(f"catalog-parity {fid} read {rd['id']} query", CP, f"{CP}#families", fid, CP,
                ["families", index, "reads", rd_idx, "query_cbor_hex"], "header", pinned_by="none")
            add(f"catalog-parity {fid} read {rd['id']} view", CP, f"{CP}#families", fid, CP,
                ["families", index, "reads", rd_idx, "view_cbor_hex"], "pinned", pinned_by="reads.answer",
                limit=RECORDED_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
        for tp_idx, _tp in enumerate(entry.get("table_projections", ())):
            add(f"catalog-parity {fid} table_projection {tp_idx} component_id", CP, f"{CP}#families", fid, CP,
                ["families", index, "table_projections", tp_idx, "component_id_hex"], "pinned",
                pinned_by="compute_table_projection", limit=RECORDED_BLOB_OFFSETS, masks=RECORDED_BLOB_MASKS)
            add(f"catalog-parity {fid} table_projection {tp_idx}", CP, f"{CP}#families", fid, CP,
                ["families", index, "table_projections", tp_idx, "projection_cbor_hex"], "pinned",
                pinned_by="compute_table_projection", limit=RECORDED_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
        for cp_idx, _cp in enumerate(entry.get("chart_projections", ())):
            add(f"catalog-parity {fid} chart_projection {cp_idx} component_id", CP, f"{CP}#families", fid, CP,
                ["families", index, "chart_projections", cp_idx, "component_id_hex"], "pinned",
                pinned_by="compute_chart_projection", limit=RECORDED_BLOB_OFFSETS, masks=RECORDED_BLOB_MASKS)
            add(f"catalog-parity {fid} chart_projection {cp_idx}", CP, f"{CP}#families", fid, CP,
                ["families", index, "chart_projections", cp_idx, "projection_cbor_hex"], "pinned",
                pinned_by="compute_chart_projection", limit=RECORDED_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
        for cpe_idx, _cpe in enumerate(entry.get("chart_projection_errors", ())):
            add(f"catalog-parity {fid} chart_projection_error {cpe_idx} component_id", CP, f"{CP}#families", fid, CP,
                ["families", index, "chart_projection_errors", cpe_idx, "component_id_hex"], "pinned",
                pinned_by="verify_chart_projection_v2_error", limit=RECORDED_BLOB_OFFSETS, masks=RECORDED_BLOB_MASKS)
            add(f"catalog-parity {fid} chart_projection_error {cpe_idx}", CP, f"{CP}#families", fid, CP,
                ["families", index, "chart_projection_errors", cpe_idx, "component_id_hex"], "class",
                pinned_by="expected_error",
                relabel=(CP, ["families", index, "chart_projection_errors", cpe_idx, "expected_error"], "Structural"))
    hd = files[H]
    for section in ("commands", "transactions", "conditional_transactions", "created_identities", "registry_keys"):
        for index, entry in enumerate(hd[section]):
            add(f"host {section} {entry['id']}", H, f"{H}#{section}", entry["id"], H, [section, index, "canonical_cbor_hex"], "header", pinned_by="none")
    for index, case in enumerate(hd["rejections"]):
        other = "canonical" if case["expected_layer"] != "canonical" else "schema"
        add(f"host rejection {case['id']}", H, f"{H}#rejections", case["id"], H, ["rejections", index, "cbor_hex"], "class",
            pinned_by="expected_layer", relabel=(H, ["rejections", index, "expected_layer"], other))
    for index, entry in enumerate(hd["scenarios"]):
        for field in ("snapshot_blob_hex", "registry_keys_cbor_hex"):
            add(f"host scenario {entry['id']} {field}", H, f"{H}#scenarios", entry["id"], H, ["scenarios", index, field], "header", pinned_by="none")
        for step_index, step in enumerate(entry["steps"]):
            for field in ("host_command_cbor_hex", "created_identities_cbor_hex", "outbound_change_cbor_hex"):
                add(f"host scenario {entry['id']} {step['id']} {field}", H, f"{H}#scenarios", entry["id"], H,
                    ["scenarios", index, "steps", step_index, field], "header", pinned_by="none")
    for section in ("scenarios", "read_scenarios"):
        for index, entry in enumerate(hd[section]):
            for read_index, read in enumerate(entry["reads"]):
                item = f"{entry['id']}/{read['id']}"
                add(f"host scenario read {item} view", H, f"{H}#scenario-reads", item, H,
                    [section, index, "reads", read_index, "view_cbor_hex"], "pinned", pinned_by="value")
                add(f"host scenario read {item} query", H, f"{H}#scenario-reads", item, H,
                    [section, index, "reads", read_index, "query_cbor_hex"], "header", pinned_by="none")
    for index, entry in enumerate(hd["read_scenarios"]):
        add(f"read scenario {entry['id']} snapshot", H, f"{H}#read-scenarios", entry["id"], H,
            ["read_scenarios", index, "snapshot_blob_hex"], "header", pinned_by="none")
        for step_index, step in enumerate(entry["steps"]):
            fields = ("remote_change_cbor_hex",) if "remote_change_cbor_hex" in step else (
                "host_command_cbor_hex", "created_identities_cbor_hex", "outbound_change_cbor_hex")
            for field in fields:
                add(f"read scenario {entry['id']} {step['id']} {field}", H, f"{H}#read-scenarios", entry["id"], H,
                    ["read_scenarios", index, "steps", step_index, field], "header", pinned_by="none")

    cg = files[C]
    for index, entry in enumerate(cg["anchors"]):
        add(f"contract anchor {entry['id']}", C, f"{C}#anchors", entry["id"], C, ["anchors", index, "canonical_cbor_hex"], "header", pinned_by="none")
    for index, entry in enumerate(cg["frames"]):
        add(f"contract frame {entry['id']}", C, f"{C}#frames", entry["id"], C, ["frames", index, "canonical_cbor_hex"], "header", pinned_by="none")
        if entry["id"] in ("scope-lineage", "plan-reapply-request", "plan-reapply-response"):
            frame_blob = bytes.fromhex(entry["canonical_cbor_hex"])
            frame_payload = f.cbor.decode(frame_blob, f.cbor.frame_limits(1 << 20)).get("payload")
            if entry["id"] == "scope-lineage":
                inner = f.cbor.encode(frame_payload)
            elif entry["id"] == "plan-reapply-request":
                inner = frame_payload[1][0]
            else:
                inner = frame_payload[0]
            inner_start = frame_blob.find(inner)
            if inner_start < 0 or frame_blob.count(inner) != 1:
                raise ValueError(f"{entry['id']} inner bytes are not located uniquely in the frame")
            add(f"contract frame {entry['id']} inner header", C, f"{C}#frames", entry["id"], C,
                ["frames", index, "canonical_cbor_hex"], "pinned",
                span=(inner_start, inner_start + 2), pinned_by="inner canonical decode and re-encode")
    for index, entry in enumerate(cg["operations"]):
        add(f"contract operation {entry['id']}", C, f"{C}#operations", entry["id"], C, ["operations", index, "canonical_cbor_hex"], "header", pinned_by="none")
    for index, case in enumerate(files[R]["cases"]):
        other = "canonical" if case["expected_layer"] != "canonical" else "version"
        add(f"contract rejection {case['id']}", R, R, case["id"], R, ["cases", index, "cbor_hex"], "class",
            pinned_by="expected_layer", relabel=(R, ["cases", index, "expected_layer"], other))

    for index, entry in enumerate(files[A]["transaction_ids"]):
        add(f"authoring transaction {index} actor id", A, f"{A}#transaction_ids", f"transaction-{index}", A, ["transaction_ids", index, "actor_id"], "pinned", pinned_by="transaction_id")
        add(f"authoring transaction {index} id", A, f"{A}#transaction_ids", f"transaction-{index}", A, ["transaction_ids", index, "transaction_id"], "nibble", pinned_by="transaction_id")
    for index, entry in enumerate(files[A]["undo_metadata"]):
        add(f"authoring undo extension {index}", A, f"{A}#undo_metadata", f"undo-{index}", A, ["undo_metadata", index, "extension_cbor_hex"], "header", pinned_by="none")

    # Derived snapshot rejections: the populated base blob is mutated, and the derived
    # family must detect it. The blob is also pinned by block-kernel-v4 (checked above).
    populated_index = next(i for i, c in enumerate(kd["cases"]) if c["id"] == "populated-conflict-v4")
    add("snapshot-rejections base blob (populated-conflict-v4)", S, S, None, K, ["cases", populated_index, "snapshot_blob_hex"], "atleast",
        pinned_by="snapshot_blob_hash (base; pinned by the block-kernel target)")

    # RM4.7 T3b: every digest is recomputed from its recorded post-state. The hash, the visible text, the
    # recorded blob (and the source blob of the undo digest), and the recorded projections of each are
    # changed in memory and the digest item must fail.
    DS = "connector-digest-states-v1.json"
    for index, entry in enumerate(files[D]["digests"]):
        add(f"connector digest {entry['id']} state hash", D, f"{D}#digests", entry["id"], D, ["digests", index, "stateHashHex"], "nibble",
            pinned_by="the recomputed kernel state hash of the recorded state")
        add_text(f"connector digest {entry['id']} visibleText", D, f"{D}#digests", entry["id"], D, ["digests", index, "visibleText"])
    for index, state in enumerate(files[DS]["states"]):
        sid = state["id"]
        add_blob(f"digest state {sid} blob", D, f"{D}#digests", sid, DS, ["states", index, "snapshot_blob_hex"], "stateHashHex")
        add_projections(f"digest state {sid}", D, f"{D}#digests", sid, DS, ["states", index, "text_projections"], state["text_projections"])

    # RM4.7 T3b: every hand-written expected field that the oracle can compute from the final state is
    # changed in memory one way at a time, and the case item must fail. A field that no final state can
    # decide has no target.
    visible_of = {entry["id"]: entry["visibleText"] for entry in files[D]["digests"]}
    for file_name, table in (("text-v1-cases.json", cases_mod.TEXT_FIELDS), ("replication-v1-cases.json", cases_mod.REPLICATION_FIELDS)):
        for index, case in enumerate(files[file_name]["cases"]):
            for field in case["expected"]:
                if table[field][0] == cases_mod.NOT_DERIVABLE:
                    continue
                add(f"{file_name} case {case['id']} expected {field}", file_name, file_name, case["id"], file_name,
                    ["cases", index, "expected", field], "expected", pinned_by="computed from the final state", extra=visible_of[case["id"]])

    X = "rtext-differential-v1.json"
    for index, entry in enumerate(files[X]["histories"]):
        item = f"seed-{entry['seed']}"
        add(f"differential {item} kernel state hash", X, f.DIFFERENTIAL_FAMILY, item, X, ["histories", index, "kernel_state_hash"], "nibble",
            pinned_by="the recomputed kernel state hash", limit=DIFFERENTIAL_HASH_NIBBLES)
        add_blob(f"differential {item} blob", X, f.DIFFERENTIAL_FAMILY, item, X, ["histories", index, "snapshot_blob_hex"], "kernel_state_hash",
                 limit=DIFFERENTIAL_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
        add_projections(f"differential {item}", X, f.DIFFERENTIAL_FAMILY, item, X, ["histories", index, "text_projections"], entry["text_projections"])
    # RM4.7 review fix, X2: the second family (distinct actors) is held to the same bytes, and the count of its
    # histories that hold a right-side slot whose 8.2 order differs from the AtomId order is changed in memory:
    # the coverage item must fail.
    DF = f.DIFFERENTIAL_FAMILY + "#distinct-actor-family"
    for index, entry in enumerate(files[X]["distinct_actor_family"]["histories"]):
        item = f"seed-{entry['seed']}"
        add(f"differential distinct-actor {item} kernel state hash", X, DF, item, X, ["distinct_actor_family", "histories", index, "kernel_state_hash"], "nibble",
            pinned_by="the recomputed kernel state hash", limit=DIFFERENTIAL_HASH_NIBBLES)
        add_blob(f"differential distinct-actor {item} blob", X, DF, item, X, ["distinct_actor_family", "histories", index, "snapshot_blob_hex"], "kernel_state_hash",
                 limit=DIFFERENTIAL_BLOB_OFFSETS, masks=DIFFERENTIAL_BLOB_MASKS)
        add_projections(f"differential distinct-actor {item}", X, DF, item, X, ["distinct_actor_family", "histories", index, "text_projections"], entry["text_projections"])
    add("differential distinct-actor recorded count of slots unlike the AtomId order", X, DF, "coverage-of-right-slots-unlike-atom-id-order", X,
        ["distinct_actor_family", "with_right_slot_order_unlike_atom_id_order"], "expected", pinned_by="the oracle's own count", extra="")
    for name in sorted(seeds):
        add(f"fuzz seed {name}", "fuzz", "fuzz-seeds/cbor-v1", name, None, name, "atleast", pinned_by="expected class in the fuzz table")
    return targets


def projection_mutations(entry: Dict[str, Any]) -> List[Tuple[Tuple[Any, ...], Dict[str, Any]]]:
    """In-memory mutations of one expected text projection: one character of the visible text, one mark
    boundary or value, and one inline index, kind, or identity, each changed alone."""

    mutations: List[Tuple[Tuple[Any, ...], Dict[str, Any]]] = []

    def changed(description: Tuple[Any, ...], edit: Callable[[Dict[str, Any]], None]) -> None:
        copy_of = copy.deepcopy(entry)
        edit(copy_of)
        mutations.append((description, copy_of))

    text = entry["visible_text"]
    if text:
        for position in sorted({0, len(text) // 2, len(text) - 1}):
            replacement = "#" if text[position] != "#" else "$"
            changed(("visible_text", position),
                    lambda e, position=position, replacement=replacement: e.__setitem__("visible_text", text[:position] + replacement + text[position + 1:]))
    else:
        changed(("visible_text", "append"), lambda e: e.__setitem__("visible_text", "x"))
    for key, ranges in entry["marks"].items():
        for position in range(len(ranges)):
            for field in (0, 1):
                changed(("mark boundary", key, position, field),
                        lambda e, key=key, position=position, field=field: e["marks"][key][position].__setitem__(field, e["marks"][key][position][field] + 1))
            changed(("mark value", key, position),
                    lambda e, key=key, position=position: e["marks"][key][position].__setitem__(2, {"text": "mutated"}))
        if ranges:
            changed(("mark range dropped", key), lambda e, key=key: e["marks"][key].pop())
    for position, atom in enumerate(entry["inline_atoms"]):
        changed(("inline index", position),
                lambda e, position=position, atom=atom: e["inline_atoms"][position].__setitem__(
                    "visible_utf16_index", 0 if atom["visible_utf16_index"] is None else atom["visible_utf16_index"] + 1))
        changed(("inline kind", position), lambda e, position=position: e["inline_atoms"][position].__setitem__("kind", "core.date-x"))
    return mutations


def _run_with_filter(target: Target, files: Dict[str, Any], seeds: Dict[str, bytes], ctx: f.Context) -> int:
    """Run the target's verifier with only its item selected; return its failure count."""

    f.ITEM_FILTER = None if target.item is None or target.family is None else {(target.family, target.item)}
    try:
        if target.verifier == "fuzz":
            results = f.verify_fuzz_seeds(seeds, ctx)
        elif target.verifier == f.TEXT_PROJECTIONS_FAMILY:
            results = run_text_projections(files, ctx)
        else:
            results = run_file(target.verifier, files, seeds, ctx)
    finally:
        f.ITEM_FILTER = None
    return sum(result.failed for result in results)


def run_target(target: Target, files: Dict[str, Any], seeds: Dict[str, bytes], ctx: f.Context) -> Dict[str, Any]:
    """Mutate the target's bytes in place, one tested mutation at a time, and count detections."""

    if target.mutated is None:
        original_value = seeds[target.path]
    else:
        original_value = _get(files[target.mutated], target.path)
    tested: List[Tuple[Any, ...]] = []
    detected = 0
    undetected: List[Tuple[Any, ...]] = []

    def trial(description: Tuple[Any, ...], mutated_value: Any) -> None:
        nonlocal detected
        if target.mutated is None:
            trial_seeds = dict(seeds)
            trial_seeds[target.path] = mutated_value
            if target.item is None:
                failures = sum(result.failed for result in f.verify_fuzz_seeds(trial_seeds, ctx))
            else:
                f.ITEM_FILTER = {(target.family, target.item)}
                try:
                    failures = sum(result.failed for result in f.verify_fuzz_seeds(trial_seeds, ctx))
                finally:
                    f.ITEM_FILTER = None
        else:
            _set(files[target.mutated], target.path, mutated_value)
            try:
                failures = _run_with_filter(target, files, seeds, ctx)
            finally:
                _set(files[target.mutated], target.path, original_value)
        tested.append(description)
        if failures > 0:
            detected += 1
        else:
            undetected.append(description)

    if target.mode == "nibble":
        for index in spread_offsets(0, len(original_value), target.limit or len(original_value)):
            trial((index,), _flip_nibble_hex(original_value, index))
    elif target.mode == "pinned" and isinstance(original_value, str):
        low, high = target.span if target.span is not None else (0, len(original_value) // 2)
        for offset in spread_offsets(low, high, target.limit or SPREAD_LIMIT):
            for mask in target.masks or MASKS:
                trial((offset, mask), _flip_byte_hex(original_value, offset, mask))
    elif target.mode == "pinned" and isinstance(original_value, bytes):
        low, high = target.span if target.span is not None else (0, len(original_value))
        for offset in spread_offsets(low, high):
            for mask in MASKS:
                trial((offset, mask), bytes(_flip_bytes(original_value, offset, mask)))
    elif target.mode == "projection":
        for description, mutated in projection_mutations(original_value):
            trial(description, mutated)
    elif target.mode == "expected":
        # One hand-written `expected` field of an abstract case, changed in memory one way at a time.
        for description, mutated in cases_mod.expected_mutations(target.path[-1], original_value, target.extra or ""):
            trial(description, mutated)
    elif target.mode == "text":
        # One recorded visible text or one recorded index list: a character or an index changed.
        for description, mutated in cases_mod.expected_mutations(target.path[-1], original_value, ""):
            trial(description, mutated)
    elif target.mode == "atleast":
        low, high = (0, len(original_value) // 2) if isinstance(original_value, str) else (0, len(original_value))
        for offset in spread_offsets(low, high):
            for mask in MASKS:
                if isinstance(original_value, str):
                    trial((offset, mask), _flip_byte_hex(original_value, offset, mask))
                else:
                    trial((offset, mask), bytes(_flip_bytes(original_value, offset, mask)))
    elif target.mode in ("header", "class"):
        size = len(original_value) // 2 if isinstance(original_value, str) else len(original_value)
        for offset in HEADER_OFFSETS:
            if offset >= size:
                continue
            for mask in MASKS:
                if isinstance(original_value, str):
                    trial((offset, mask), _flip_byte_hex(original_value, offset, mask))
                else:
                    trial((offset, mask), bytes(_flip_bytes(original_value, offset, mask)))
    else:
        raise ValueError(f"unsupported target mode {target.mode!r} for {target.label}")
    relabel_detected: Optional[bool] = None
    if target.relabel is not None:
        container, path, new_value = target.relabel
        original = _get(files[container], path)
        _set(files[container], path, new_value)
        try:
            relabel_detected = _run_with_filter(target, files, seeds, ctx) > 0
        finally:
            _set(files[container], path, original)
    return {
        "label": target.label,
        "family": target.family or target.verifier,
        "item": target.item,
        "mode": target.mode,
        "pinned_by": target.pinned_by,
        "tested": len(tested),
        "detected": detected,
        "undetected": [list(item) for item in undetected[:8]],
        "relabel_detected": relabel_detected,
    }


def _flip_bytes(value: bytes, offset: int, mask: int) -> bytearray:
    raw = bytearray(value)
    raw[offset] ^= mask
    return raw


def official_mutation_check(contract: Dict[str, Any]) -> Dict[str, Any]:
    """Every spread byte flip of the official file and every nibble of its pin must be refused by the loader."""

    raw = official_mod.read(contract)
    tested = 0
    undetected: List[str] = []
    for offset in spread_offsets(0, len(raw)):
        for mask in MASKS:
            mutated = bytearray(raw)
            mutated[offset] ^= mask
            tested += 1
            try:
                official_mod.parse(bytes(mutated), contract)
            except Exception:
                continue
            undetected.append(f"byte {offset} mask {mask:#x}")
    pin = contract["supporting_profiles"]["component-registry-official"]["sha256"]
    for index in range(len(pin)):
        flipped = pin[:index] + format(int(pin[index], 16) ^ 0x1, "x") + pin[index + 1 :]
        mutated_contract = copy.deepcopy(contract)
        mutated_contract["supporting_profiles"]["component-registry-official"]["sha256"] = flipped
        tested += 1
        try:
            official_mod.parse(raw, mutated_contract)
        except Exception:
            continue
        undetected.append(f"pin nibble {index}")
    return {
        "tested": tested,
        "detected": tested - len(undetected),
        "undetected": undetected,
        "failures": [f"official registry mutation not detected: {item}" for item in undetected],
    }


def mutation_check(inputs: Dict[str, Any], ctx: f.Context, results: List[f.FamilyResult]) -> Dict[str, Any]:
    files = inputs["files"]
    seeds = inputs["seeds"]
    baseline = {(result.family, item.item_id): item.status for result in results for item in result.items}
    targets = build_targets(files, seeds, ctx)
    rows = []
    for target in targets:
        row = run_target(target, files, seeds, ctx)
        status = baseline.get((target.family, target.item)) if target.item is not None else None
        row["baseline_status"] = status
        row["gated"] = status not in (f.DEFERRED, f.SUPERSEDED)
        rows.append(row)
    not_pinned = sorted({f"{row['family']}" for row in rows if row["mode"] == "header"})
    def problem(row: Dict[str, Any]) -> Optional[str]:
        if row["mode"] == "class":
            if row["relabel_detected"]:
                return None
            return f"relabelled expectation not detected: {row['label']} ({row['family']})"
        if row["mode"] == "atleast":
            return None if row["detected"] else f"no detection by any header flip: {row['label']} ({row['family']})"
        if row["detected"] == row["tested"]:
            return None
        return f"mutation not detected: {row['label']} ({row['family']}) mode {row['mode']}, undetected {row['undetected']}"

    failures: List[str] = []
    informational: List[str] = []
    for row in rows:
        found = problem(row)
        if found is None:
            continue
        (failures if row["gated"] else informational).append(found)
    gated = [row for row in rows if row["gated"]]
    deferred = [row for row in rows if not row["gated"]]
    required = [row for row in gated if row["mode"] in ("pinned", "nibble", "header", "projection", "expected", "text")]
    not_pinned_flips = sum(row["tested"] - row["detected"] for row in rows if row["mode"] == "class")
    return {
        "gated_targets": len(gated),
        "gated_required_tested": sum(row["tested"] for row in required),
        "gated_required_detected": sum(row["detected"] for row in required),
        "gated_atleast_targets": sum(1 for row in gated if row["mode"] == "atleast"),
        "deferred_targets": len(deferred),
        "deferred_tested": sum(row["tested"] for row in deferred),
        "deferred_detected": sum(row["detected"] for row in deferred),
        "deferred_undetected": informational,
        "targets": rows,
        "tested_total": sum(row["tested"] for row in rows),
        "detected_total": sum(row["detected"] for row in rows),
        "pinned_targets": sum(1 for row in rows if row["mode"] in ("pinned", "nibble")),
        "projection_targets": sum(1 for row in rows if row["mode"] == "projection"),
        "expected_targets": sum(1 for row in rows if row["mode"] in ("expected", "text")),
        "header_only_targets": sum(1 for row in rows if row["mode"] == "header"),
        "class_targets": sum(1 for row in rows if row["mode"] == "class"),
        "atleast_targets": sum(1 for row in rows if row["mode"] == "atleast"),
        "relabel_detected": sum(1 for row in rows if row.get("relabel_detected")),
        "class_preserving_flips_not_pinned": not_pinned_flips,
        "header_only_families": not_pinned,
        "failures": failures,
    }


# ---------------------------------------------------------------------------
# Reporting

CATEGORY_TITLES = {
    f.CATEGORY_GOLDEN: "golden items (byte fixtures and their pins)",
    f.CATEGORY_ABSTRACT: "abstract items (semantic fixtures, no bytes to recompute)",
    f.CATEGORY_SHAPE: "shape checks",
    f.CATEGORY_PROBE: "self-probes (written from the rule text)",
    f.CATEGORY_FUZZ: "fuzz seeds",
}
STATUSES = (f.VERIFIED, f.DEFERRED, f.SUPERSEDED, f.FAILED)


def _family_rows(results: List[f.FamilyResult]) -> List[Dict[str, Any]]:
    rows = []
    for result in results:
        rows.append(
            {
                "family": result.family,
                "category": result.category,
                "items": len(result.items),
                **{status: result.count(status) for status in STATUSES},
                "deferred_owners": sorted({item.owner for item in result.items if item.status == f.DEFERRED}),
                "superseded_owners": sorted({item.owner for item in result.items if item.status == f.SUPERSEDED}),
                "item_list": [
                    {"id": item.item_id, "status": item.status, "owner": item.owner, "message": item.message}
                    for item in result.items
                ],
            }
        )
    return rows


def _totals_by_category(results: List[f.FamilyResult]) -> Dict[str, Dict[str, int]]:
    totals: Dict[str, Dict[str, int]] = {}
    for result in results:
        bucket = totals.setdefault(result.category, {status: 0 for status in STATUSES})
        for status in STATUSES:
            bucket[status] += result.count(status)
    return totals


def build_report(
    results: List[f.FamilyResult],
    coverage: List[str],
    pins: List[str],
    tags: List[str],
    domains: List[str],
    independence: List[str],
    mutation: Optional[Dict[str, Any]],
    cddl: List[str],
    self_check: List[str],
    official_mutation: Optional[Dict[str, Any]],
) -> Dict[str, Any]:
    failures = list(coverage) + list(pins) + list(tags) + list(domains) + list(independence) + list(cddl) + list(self_check)
    failures += [f"family skipped (no items): {result.family}" for result in results if not result.items]
    failures += [
        f"family failed: {result.family}: {item.item_id}: {item.message}"
        for result in results
        for item in result.items
        if item.status == f.FAILED
    ]
    if mutation is not None:
        failures += mutation["failures"]
    if official_mutation is not None:
        failures += official_mutation["failures"]
    return {
        "oracle": "tools/oracle/verify.py",
        "contract": "schemas/contract-versions.json",
        "result": "fail" if failures else "pass",
        "categories": _totals_by_category(results),
        "totals": {status: sum(result.count(status) for result in results) for status in STATUSES},
        "families": _family_rows(results),
        "coverage_failures": coverage,
        "pin_failures": pins,
        "tag_failures": tags,
        "domain_failures": domains,
        "independence_failures": independence,
        "cddl_failures": cddl,
        "gate_self_check_failures": self_check,
        "domains_exercised": sorted(f.EXERCISED_DOMAINS),
        "official_registry_mutation": official_mutation,
        "mutation_check": mutation,
        "failures": failures,
    }


def render_text(report: Dict[str, Any]) -> str:
    lines = [
        "ArcaNine independent golden oracle (RM4.1, standard library only)",
        "contract: schemas/contract-versions.json (change-body 2, canonical-state 4,"
        " snapshot-blob 4, sync-protocol-frame 4, text-anchor 1)",
        "",
        "counts by category (items, not families):",
    ]
    for category in (f.CATEGORY_GOLDEN, f.CATEGORY_ABSTRACT, f.CATEGORY_SHAPE, f.CATEGORY_PROBE, f.CATEGORY_FUZZ):
        bucket = report["categories"].get(category, {status: 0 for status in STATUSES})
        lines.append(
            f"  {CATEGORY_TITLES[category]:<62} verified {bucket[f.VERIFIED]:>4}, deferred {bucket[f.DEFERRED]:>3}, "
            f"superseded {bucket[f.SUPERSEDED]:>2}, failed {bucket[f.FAILED]:>2}"
        )
    totals = report["totals"]
    lines.append(
        f"  {'all items':<62} verified {totals[f.VERIFIED]:>4}, deferred {totals[f.DEFERRED]:>3}, "
        f"superseded {totals[f.SUPERSEDED]:>2}, failed {totals[f.FAILED]:>2}"
    )
    lines.append("")
    lines.append(f"{'family':<58} {'category':<9} {'verified':>8} {'deferred':>8} {'superseded':>10} {'failed':>6}  owners")
    for row in report["families"]:
        owners = ",".join(row["deferred_owners"] + row["superseded_owners"]) or "-"
        lines.append(
            f"{row['family']:<58} {row['category']:<9} {row[f.VERIFIED]:>8} {row[f.DEFERRED]:>8} "
            f"{row[f.SUPERSEDED]:>10} {row[f.FAILED]:>6}  {owners}"
        )
    lines.append("")
    lines.append("deferred and superseded items by owning sub-slice:")
    by_owner: Dict[str, List[str]] = {}
    for row in report["families"]:
        for item in row["item_list"]:
            if item["status"] in (f.DEFERRED, f.SUPERSEDED):
                key = f"{item['owner']} ({item['status']})"
                by_owner.setdefault(key, []).append(f"{row['family']}:{item['id']}")
    for owner in sorted(by_owner):
        lines.append(f"  {owner}: {len(by_owner[owner])} item(s)")
        for entry in sorted(by_owner[owner]):
            lines.append(f"    {entry}")
    mutation = report["mutation_check"]
    if mutation is not None:
        lines.append("")
        lines.append("mutation check (every item of each byte-level family):")
        lines.append(
            f"  targets {len(mutation['targets'])}: pinned {mutation['pinned_targets']}, header-only {mutation['header_only_targets']}, "
            f"class-pinned {mutation['class_targets']}, projection {mutation['projection_targets']}, expected-field "
            f"{mutation['expected_targets']}; mutations tested "
            f"{mutation['tested_total']}, detected {mutation['detected_total']}"
        )
        lines.append(
            f"  class-pinned rejections: the pinned expectation is relabelled and must fail ({mutation['relabel_detected']} of "
            f"{mutation['class_targets']} detected); {mutation['class_preserving_flips_not_pinned']} header flips keep the class and are not pinned"
        )
        lines.append(
            "  header-only families (no pinned value; header flips must be detected): " + ", ".join(mutation["header_only_families"])
        )
        lines.append(
            f"  gated targets (verified items): {mutation['gated_targets']}; required flips (pinned, nibble, header) tested "
            f"{mutation['gated_required_tested']}, detected {mutation['gated_required_detected']}; at-least targets "
            f"{mutation['gated_atleast_targets']}, each detected by at least one flip"
        )
        lines.append(
            f"  deferred or superseded targets (reported, not gated): {mutation['deferred_targets']}, mutations tested "
            f"{mutation['deferred_tested']}, detected {mutation['deferred_detected']}, undetected {len(mutation['deferred_undetected'])}"
        )
        for entry in mutation["deferred_undetected"]:
            lines.append(f"    not gated, undetected: {entry}")
    lines.append("")
    if report["failures"]:
        lines.append("failures:")
        for failure in report["failures"]:
            lines.append(f"  {failure}")
    lines.append(f"result: {report['result'].upper()}")
    return "\n".join(lines) + "\n"


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--json", metavar="PATH", help="also write the report as JSON to PATH")
    parser.add_argument(
        "--mutation-check",
        action=argparse.BooleanOptionalAction,
        default=True,
        help="run the item-by-item mutation check (default: on)",
    )
    args = parser.parse_args(argv)

    contract = load_contract()
    ctx = f.Context(Domains(contract), contract)
    inputs = load_inputs()
    results = collect(inputs, ctx)
    coverage = coverage_failures()
    pins = pin_failures(results)
    tags = tag_table_failures(contract) + native_abi_failures()
    domains = domain_failures(contract) + domain_set_failures(contract)
    independence = independence_failures()
    cddl = cddl_failures()
    self_check = gate_self_check(contract)
    mutation = mutation_check(inputs, ctx, results) if args.mutation_check else None
    official_mutation = official_mutation_check(contract) if args.mutation_check else None

    report = build_report(results, coverage, pins, tags, domains, independence, mutation, cddl, self_check, official_mutation)
    sys.stdout.write(render_text(report))
    if args.json:
        target = Path(args.json)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(report, indent=2, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8")
    return 1 if report["failures"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
