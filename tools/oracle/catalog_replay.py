"""Independent pure-Python change-history reducer for catalog-parity-v1-goldens.json (RM8a, Rule G2).

Standard library only. Given ONLY (document_id, scope_id, [change_bytes...]) -- never reading
snapshot_blob_hex or canonical_state_hex to build state -- this module replays every N! delivery
permutation of the changes with pending-dependency buffering, reduces:
  - the causal change graph (actor_clock, actor_max, heads),
  - appended component registry definitions (op 131),
  - document scope policy genesis entries and effective policy selection (op 132, ADR-0027),
  - generic components, derived identities, owned texts, references, and causal register antichains (ops 129, 130),
  - component placement log, lifecycle states, and conflict diagnostics via reducer.py (op 128, ADR-0027/ADR-0028),
  - root texts (op 36) and RText runs, SPEC-005 §6.1 head sides, coalesced deletions, marks, and inlines (ops 32..=35),
  - comment threads, replies, and status antichains (ops 80..=82),
constructs the canonical state CborMap from scratch, encodes it canonically, and verifies:
  - exact byte equality with canonical_state_hex across every permutation,
  - kernel-state-hash and snapshot-blob-hash recomputation + snapshot admission,
  - every ReadQuery (tags 1..=9) view via reads.py,
  - every TableProjection v1, ChartProjection v1, and V2 chart projection error,
  - deterministic TOC heading-outline, ADR-0023 Decision 3 L1-L3 flat-list ordinal, plain-text
    policy, local-field omission, and slot-constraint / table F3-F4 / M1-M3 probes.
"""

from __future__ import annotations

import hashlib
import itertools
from typing import Any, Callable, Dict, List, Optional, Sequence, Set, Tuple

from . import cbor
from . import grammar as g
from . import reads as _reads
from . import reducer as _reducer
from . import rtext as _rtext
from .cbor import CborMap
from .domains import Domains

Op = Tuple[bytes, int, int]

# Keyed by SHA-256 of (document_id, scope_id, change_blobs) so repeated mutation checks on
# expected hashes/blobs/reads/projections reuse the exact replayed state without ever caching
# expected outputs; any mutation to a change blob produces a new key and runs a fresh replay.
_REPLAY_CACHE: Dict[bytes, Tuple[bytes, Dict[str, Any], int]] = {}


def _canon_map(entries: Dict[Any, Any]) -> CborMap:
    """Build a CborMap whose keys are strictly ordered by their canonical CBOR bytes."""

    ordered = sorted(entries.items(), key=lambda pair: cbor.encode(pair[0]))
    return CborMap(ordered)


def _op_tuple(op_id: Any) -> Op:
    return (bytes(op_id[0]), int(op_id[1]), int(op_id[2]))


def _op_list(op_id: Op) -> List[Any]:
    return [op_id[0], op_id[1], op_id[2]]


def _norm_atom_ref(ref: Any) -> Any:
    tag = int(ref[0])
    if tag in (0, 1):
        return [tag]
    if tag == 2:
        op, off = ref[1]
        return [2, [[bytes(op[0]), int(op[1]), int(op[2])], int(off)]]
    raise ValueError(f"unknown atom-ref tag {tag}")


def _pack_placement_diagnostics(diagnostics: Sequence[Tuple[Op, bytes, int]]) -> List[Any]:
    """Pack diagnostics `[(op_tuple, comp_id, reason), ...]` into `[actors, count, entries_bstr]`."""

    actor_set: Set[bytes] = {op[0] for op, _, _ in diagnostics}
    actors = sorted(actor_set)
    actor_index = {actor: idx for idx, actor in enumerate(actors)}
    buf = bytearray()
    for op, comp_id, reason in diagnostics:
        buf += cbor.encode_uvarint(actor_index[op[0]])
        buf += cbor.encode_uvarint(op[1])
        buf += cbor.encode_uvarint(op[2])
        buf += bytes(comp_id)
        buf.append(int(reason))
    return [actors, len(diagnostics), bytes(buf)]


def _lifecycle_to_cbor(lifecycle: Tuple[Any, ...]) -> List[Any]:
    if lifecycle[0] == "attached":
        target = lifecycle[1]
        target_cbor = [0] if target[0] == "root" else [1, target[1], target[2]]
        return [0, target_cbor, int(lifecycle[2])]
    if lifecycle[0] == "detached":
        return [1]
    if lifecycle[0] == "tombstoned":
        return [2]
    raise ValueError(f"unknown lifecycle {lifecycle!r}")


def _merge_register(
    candidates: List[List[Any]],
    new_op: List[Any],
    new_val: Any,
    hb: Callable[[Op, Op], bool],
) -> List[List[Any]]:
    """ADR-0022 rules R1-R3 causal antichain register update."""

    cur_key = _op_tuple(new_op)
    surviving = [entry for entry in candidates if not hb(_op_tuple(entry[0]), cur_key)]
    dominated = any(
        _op_tuple(entry[0]) == cur_key or hb(cur_key, _op_tuple(entry[0]))
        for entry in surviving
    )
    if not dominated:
        surviving.append([new_op, new_val])
    surviving.sort(key=lambda entry: _op_tuple(entry[0]))
    return surviving


def _coalesce_deletions(raw_deletions: Sequence[Tuple[Op, int, int]]) -> List[List[Any]]:
    """Merge overlapping and adjacent deletion intervals per run_id, sorted canonically."""

    by_run: Dict[Op, List[Tuple[int, int]]] = {}
    for run_key, start, count in raw_deletions:
        by_run.setdefault(run_key, []).append((start, start + count))
    out: List[List[Any]] = []
    for run_key in sorted(by_run):
        merged: List[List[int]] = []
        for start, end in sorted(by_run[run_key]):
            if merged and start <= merged[-1][1]:
                merged[-1][1] = max(merged[-1][1], end)
            else:
                merged.append([start, end])
        for start, end in merged:
            out.append([_op_list(run_key), start, end - start])
    return out


def _definition_meta(admitted: Dict[str, Any]) -> Dict[str, Any]:
    return {
        "hash": admitted["hash"],
        "type_id": admitted["type_id"],
        "version": int(admitted["version"]),
        "profile": admitted["profile"],
        "fields": admitted["fields"],
        "slots": admitted["slots"],
        "capabilities": list(admitted.get("capabilities", ())),
        "root_placeable": bool(admitted["root_placeable"]),
    }


def _build_reducer_component_meta(
    comp: Dict[str, Any],
    defn: Dict[str, Any],
) -> Dict[str, Any]:
    slots_meta: Dict[str, Any] = {}
    for slot_name, slot_spec in defn["slots"].items():
        family = slot_spec.get("family")
        family_meta = None
        if family is not None:
            family_meta = {
                "prefix": family["prefix"],
                "key_slot": family["key_slot"],
                "key_definition": (family["key_definition"][0], int(family["key_definition"][1])),
            }
        slots_meta[slot_name] = {
            "allowed": [(t, int(v)) for t, v in slot_spec["allowed"]],
            "allowed_capabilities": list(slot_spec.get("allowed_capabilities", ())),
            "min": int(slot_spec["min"]),
            "max": None if slot_spec["max"] is None else int(slot_spec["max"]),
            "family": family_meta,
        }
    unique_fields: Dict[str, bytes] = {}
    immutable_fields: Dict[str, bytes] = {}
    immutable_field_names: Set[str] = set()
    for fname, fspec in g._map_items(defn["fields"], "definition.fields"):
        if g._schema_get(fspec, "kind") == "profile_state":
            is_imm = g._schema_get(fspec, "immutable") is True
            is_uniq = g._schema_get(fspec, "unique_among_siblings") is True
            if is_imm:
                immutable_field_names.add(fname)
            if (is_imm or is_uniq) and fname in comp["durable"]:
                reg = comp["durable"][fname]
                if reg and reg[0][1][0] == 1:
                    val_bytes = cbor.encode(reg[0][1][1])
                    if is_imm:
                        immutable_fields[fname] = val_bytes
                    if is_uniq:
                        unique_fields[fname] = val_bytes
    return {
        "created_by": _op_tuple(comp["created_by"]),
        "key": (comp["type_id"], int(comp["version"])),
        "slots": slots_meta,
        "capabilities": set(defn.get("capabilities", ())),
        "unique_fields": unique_fields,
        "immutable_fields": immutable_fields,
        "immutable_field_names": immutable_field_names,
        "root_placeable": bool(defn["root_placeable"]),
    }


def _replay_one_order(
    document_id: bytes,
    scope_id: bytes,
    decoded_changes: Sequence[Dict[str, Any]],
    order: Sequence[int],
    domains: Domains,
) -> Tuple[bytes, Dict[str, Any], bool]:
    """Replay `decoded_changes` in `order` with pending-dependency buffering from scratch.

    Returns `(canonical_state_bytes, replay_summary, saw_pending)`.
    """

    official = g.official_state()
    official_by_hash: Dict[bytes, Dict[str, Any]] = {}
    for entry in g._official_entries():
        official_by_hash[entry["hash"]] = entry

    custom_defs: Dict[bytes, Dict[str, Any]] = {}
    custom_raw_manifests: Dict[bytes, CborMap] = {}
    custom_introduced_by: Dict[bytes, List[List[Any]]] = {}

    accepted_by_id: Dict[bytes, Dict[str, Any]] = {}
    clock_change_of: Dict[Tuple[bytes, int], bytes] = {}
    deps_of: Dict[bytes, List[bytes]] = {}
    actor_max: Dict[bytes, int] = {}

    components: Dict[bytes, Dict[str, Any]] = {}
    root_texts: Dict[bytes, List[Any]] = {}
    texts: Dict[bytes, Dict[str, Any]] = {}
    owned_text_specs: Dict[bytes, Any] = {}
    comments: Dict[bytes, List[Any]] = {}
    placement_log: Dict[Op, List[Any]] = {}
    scope_policy_entries: Dict[Op, CborMap] = {}

    pending: List[Dict[str, Any]] = []
    saw_pending = False

    def make_hb() -> Callable[[Op, Op], bool]:
        return _reducer.make_happens_before(clock_change_of, deps_of)

    def ensure_text(text_id: bytes) -> Dict[str, Any]:
        slot = texts.get(text_id)
        if slot is None:
            slot = {
                "runs": {},        # Op -> dict(op_id, left_ref, right_ref, utf8, scalar_count, head_side)
                "deletions": [],   # list of (run_op_tuple, start, count)
                "marks": {},       # Op -> [op_id, key, start, end, val, mode, exp_s, exp_e]
                "inlines": {},     # Op -> [op_id, kind, value]
            }
            texts[text_id] = slot
        return slot

    def lookup_def(def_hash: bytes) -> Dict[str, Any]:
        entry = official_by_hash.get(def_hash)
        if entry is not None:
            return entry
        entry = custom_defs.get(def_hash)
        if entry is not None:
            return entry
        raise ValueError(f"component references unknown definition hash {def_hash.hex()}")

    def is_ready(change: Dict[str, Any]) -> bool:
        for dep in change["dependencies"]:
            if dep not in accepted_by_id:
                return False
        seq = change["actor_sequence"]
        if seq > 1 and (change["actor_id"], seq - 1) not in clock_change_of:
            return False
        return True

    def apply_ready(change: Dict[str, Any]) -> None:
        cid = change["change_id"]
        if cid in accepted_by_id:
            return
        actor = change["actor_id"]
        seq = change["actor_sequence"]
        accepted_by_id[cid] = change
        clock_change_of[(actor, seq)] = cid
        deps_of[cid] = list(change["dependencies"])
        if seq > actor_max.get(actor, 0):
            actor_max[actor] = seq

        hb = make_hb()

        for op_index, operation in enumerate(change["operations"]):
            tag, payload = operation[0], operation[1]
            op_id = [actor, seq, op_index]
            cur_key = (actor, seq, op_index)

            if tag == 0:
                continue
            elif tag == 36:
                tid = g.derive_root_text_id(op_id)
                root_texts[tid] = op_id
                ensure_text(tid)
            elif tag == 131:
                for defn in payload[0]:
                    admitted = g.admit_definition(defn, "registry-append.definition")
                    digest = domains.sha256("component-definition-hash", cbor.encode(defn))
                    if digest in official_by_hash:
                        continue
                    custom_defs[digest] = _definition_meta(admitted)
                    custom_raw_manifests[digest] = defn
                    intro = custom_introduced_by.setdefault(digest, [])
                    if not any(_op_tuple(item) == cur_key for item in intro):
                        intro.append(op_id)
                        intro.sort(key=_op_tuple)
            elif tag == 132:
                # ADR-0027 SP1-SP3: pure causal-past genesis admission; concurrent genesis
                # entries from distinct actors are all retained, sorted by OperationId.
                g.admit_scope_policy(payload, "replay op 132")
                for prev_key in scope_policy_entries:
                    if hb(prev_key, cur_key):
                        raise ValueError("op 132 violates SP2: prior op 132 exists in causal past")
                for pl_key, pl_entry in placement_log.items():
                    pl_action = pl_entry[2]
                    if pl_action[0] in (0, 1, 4) and pl_action[1][0] == 0 and hb(pl_key, cur_key):
                        raise ValueError("op 132 violates SP2: ScopeRoot placement exists in causal past")
                if cur_key in scope_policy_entries:
                    if cbor.encode(scope_policy_entries[cur_key]) != cbor.encode(payload):
                        raise ValueError("conflicting op 132 payload for identical OperationId")
                else:
                    scope_policy_entries[cur_key] = payload
            elif tag == 129:
                pinned_key, initial_fields, references = payload[0], payload[1], payload[2]
                type_id, version, def_hash = str(pinned_key[0]), int(pinned_key[1]), bytes(pinned_key[2])
                defn = lookup_def(def_hash)
                comp_id = g.derive_component_id(op_id)
                owned: Dict[str, List[Any]] = {}
                for fname, fspec in g._map_items(defn["fields"], "definition.fields"):
                    if g._schema_get(fspec, "kind") == "owned_resource":
                        tid = g.derive_owned_text_id(op_id, fname)
                        owned[fname] = [0, tid]
                        owned_text_specs[tid] = fspec
                        ensure_text(tid)
                refs: Dict[str, List[bytes]] = {}
                for rname, rpair in references.items:
                    refs[str(rname)] = [bytes(rpair[0]), bytes(rpair[1])]
                durable: Dict[str, Any] = {}
                for fname, val in initial_fields.items:
                    durable[str(fname)] = [[op_id, [1, val]]]
                components[comp_id] = {
                    "component_id": comp_id,
                    "type_id": type_id,
                    "version": version,
                    "created_by": op_id,
                    "definition_hash": def_hash,
                    "durable": durable,
                    "owned": owned,
                    "references": refs,
                }
            elif tag == 130:
                comp_id = bytes(payload[0])
                field_name = str(payload[1])
                map_key = payload[2]
                mark_val = payload[3]
                comp = components[comp_id]
                durable = comp["durable"]
                if map_key is None:
                    existing = durable.get(field_name, [])
                    durable[field_name] = _merge_register(existing, op_id, mark_val, hb)
                else:
                    key_str = str(map_key)
                    map_entries = durable.setdefault(field_name, {})
                    existing = map_entries.get(key_str, [])
                    map_entries[key_str] = _merge_register(existing, op_id, mark_val, hb)
            elif tag == 128:
                comp_id = bytes(payload[0])
                action = payload[1]
                placement_log[cur_key] = [op_id, comp_id, action]
            elif tag in (32, 35):
                tid = bytes(payload[0])
                left_ref = _norm_atom_ref(payload[1])
                right_ref = _norm_atom_ref(payload[2])
                if tag == 32:
                    utf8_bytes = bytes(payload[3])
                    scalar_count = len(utf8_bytes.decode("utf-8"))
                else:
                    utf8_bytes = g.INLINE_UTF8
                    scalar_count = 1
                tstate = ensure_text(tid)
                # SPEC-005 section 6.1: head_side derivation from causal prepare version.
                head_side = 1  # RIGHT
                if left_ref[0] == 2:
                    holder_key = _op_tuple(left_ref[1][0])
                    holder_off = int(left_ref[1][1])
                    if holder_off + 1 < tstate["runs"][holder_key]["scalar_count"]:
                        head_side = 0  # LEFT (implicit chain child is always in prepare version)
                if head_side == 1:
                    for other_key, other in tstate["runs"].items():
                        if other["head_side"] == 1 and other["left_ref"] == left_ref and hb(other_key, cur_key):
                            head_side = 0
                            break
                tstate["runs"][cur_key] = {
                    "op_id": op_id,
                    "left_ref": left_ref,
                    "right_ref": right_ref,
                    "utf8": utf8_bytes,
                    "scalar_count": scalar_count,
                    "head_side": head_side,
                }
                if tag == 35:
                    spec = owned_text_specs.get(tid)
                    if spec is not None:
                        g._check_owned_text_inline_policy(spec, str(payload[3]), "replay op 35")
                    tstate["inlines"][cur_key] = [op_id, str(payload[3]), payload[4]]
            elif tag == 33:
                tid = bytes(payload[0])
                tstate = ensure_text(tid)
                for interval in payload[1]:
                    run_key = _op_tuple(interval[0])
                    start_s = int(interval[1])
                    count_s = int(interval[2])
                    tstate["deletions"].append((run_key, start_s, count_s))
            elif tag == 34:
                tid = bytes(payload[0])
                spec = owned_text_specs.get(tid)
                if spec is not None:
                    g._check_owned_text_mark_policy(spec, str(payload[3]), "replay op 34")
                tstate = ensure_text(tid)
                tstate["marks"][cur_key] = [
                    op_id,
                    str(payload[3]),
                    payload[1],
                    payload[2],
                    payload[4],
                    int(payload[5]),
                    payload[6],
                    payload[7],
                ]
            elif tag == 80:
                comment_id = g.derive_comment_id(op_id)
                comments[comment_id] = [
                    comment_id,
                    payload[0],
                    [[op_id, int(payload[1])]],
                    [[op_id, payload[2]]],
                    payload[3],
                    payload[4],
                ]
            elif tag == 81:
                comment_id = bytes(payload[0])
                thread = comments[comment_id]
                if not any(_op_tuple(entry[0]) == cur_key for entry in thread[3]):
                    thread[3].append([op_id, payload[1]])
                    thread[3].sort(key=lambda entry: _op_tuple(entry[0]))
            elif tag == 82:
                comment_id = bytes(payload[0])
                thread = comments[comment_id]
                thread[2] = _merge_register(thread[2], op_id, int(payload[1]), hb)
            else:
                raise ValueError(f"unsupported operation tag {tag}")

    for idx in order:
        change = decoded_changes[idx]
        if is_ready(change):
            apply_ready(change)
        else:
            pending.append(change)
        # Drain any pending changes whose dependencies are now satisfied.
        progressed = True
        while progressed and pending:
            progressed = False
            still_pending: List[Dict[str, Any]] = []
            # Sort ready candidates deterministically by change_id.
            ready_now = [c for c in pending if is_ready(c)]
            if ready_now:
                ready_now.sort(key=lambda c: c["change_id"])
                ready_ids = {c["change_id"] for c in ready_now}
                still_pending = [c for c in pending if c["change_id"] not in ready_ids]
                pending = still_pending
                for ready_change in ready_now:
                    apply_ready(ready_change)
                progressed = True
        if pending:
            saw_pending = True

    if pending:
        raise ValueError(f"{len(pending)} change(s) remained pending after permutation {list(order)}")

    # Compute heads (accepted changes with no accepted dependents).
    depended_on: Set[bytes] = set()
    for cid, deps in deps_of.items():
        depended_on.update(deps)
    heads = sorted(cid for cid in accepted_by_id if cid not in depended_on)

    # Assemble component_registry.
    custom_entries_cbor = [
        [digest, custom_raw_manifests[digest], custom_introduced_by[digest]]
        for digest in sorted(custom_defs)
    ]
    effective_defs: List[Tuple[bytes, str, int]] = [
        (entry["hash"], entry["type_id"], int(entry["version"]))
        for entry in official_by_hash.values()
    ] + [
        (digest, defn["type_id"], int(defn["version"]))
        for digest, defn in custom_defs.items()
    ]
    effective_defs.sort(key=lambda item: item[0])
    key_counts: Dict[Tuple[str, int], int] = {}
    for _, t_id, ver in effective_defs:
        key_counts[(t_id, ver)] = key_counts.get((t_id, ver), 0) + 1
    reg_diagnostics = [
        [digest, 0]
        for digest, t_id, ver in effective_defs
        if key_counts[(t_id, ver)] > 1
    ]
    component_registry_cbor = [bytes.fromhex(official["sha256"]), custom_entries_cbor, reg_diagnostics]

    # Resolve effective scope_policy (ADR-0027 SP3: entries sorted ascending by OperationId; entries[0] wins).
    effective_scope_policy: Optional[Dict[str, Any]] = None
    scope_policy_cbor: Optional[List[Any]] = None
    if scope_policy_entries:
        sorted_sp_keys = sorted(scope_policy_entries)
        effective_scope_policy = g.admit_scope_policy(
            scope_policy_entries[sorted_sp_keys[0]], "effective scope_policy"
        )
        scope_policy_cbor = [[[_op_list(key), scope_policy_entries[key]] for key in sorted_sp_keys]]

    # Reduce placement log via independent batch reducer.
    hb_final = make_hb()
    sorted_log = [placement_log[key] for key in sorted(placement_log)]
    packed_log = g.pack_placement_log(sorted_log)
    reducer_components = {
        comp_id: _build_reducer_component_meta(comp, lookup_def(comp["definition_hash"]))
        for comp_id, comp in components.items()
    }
    reducer_entries = [
        (_op_tuple(entry[0]), bytes(entry[1]), g._action_tuple(entry[2]))
        for entry in sorted_log
    ]
    states_map, diagnostics = _reducer.reduce_log(
        reducer_entries, reducer_components, hb_final, effective_scope_policy=effective_scope_policy
    )
    placement_states_cbor = [
        [comp_id, _lifecycle_to_cbor(states_map[comp_id])]
        for comp_id in sorted(components)
    ]
    packed_diagnostics = _pack_placement_diagnostics(diagnostics)
    component_placement_cbor = [packed_log, placement_states_cbor, packed_diagnostics]

    # Assemble components list.
    components_cbor: List[List[Any]] = []
    for comp_id in sorted(components):
        comp = components[comp_id]
        defn = lookup_def(comp["definition_hash"])
        field_specs = dict(g._map_items(defn["fields"], "definition.fields"))
        durable_out: Dict[str, Any] = {}
        for fname, val in comp["durable"].items():
            fkind = g._schema_get(field_specs[fname], "kind")
            if fkind == "profile_map":
                if val:
                    durable_out[fname] = _canon_map(val)
            else:
                durable_out[fname] = val
        components_cbor.append([
            1,
            comp_id,
            comp["type_id"],
            comp["version"],
            scope_id,
            comp["created_by"],
            comp["definition_hash"],
            _canon_map(durable_out),
            _canon_map(comp["owned"]),
            _canon_map(comp["references"]),
            CborMap([]),
        ])

    # Assemble texts list.
    texts_cbor: List[CborMap] = []
    for tid in sorted(texts):
        tstate = texts[tid]
        unpacked_runs = [
            [
                r["op_id"],
                r["left_ref"],
                r["right_ref"],
                r["utf8"],
                r["scalar_count"],
                r["head_side"],
            ]
            for key in sorted(tstate["runs"])
            for r in (tstate["runs"][key],)
        ]
        coalesced_dels = _coalesce_deletions(tstate["deletions"])
        actors, packed_runs, packed_dels = g.pack_snapshot_text(unpacked_runs, coalesced_dels)
        marks_sorted = sorted(tstate["marks"].values(), key=cbor.encode)
        inlines_sorted = [tstate["inlines"][key] for key in sorted(tstate["inlines"])]
        texts_cbor.append(
            _canon_map(
                {
                    "text_id": tid,
                    "actors": actors,
                    "runs": packed_runs,
                    "deletions": packed_dels,
                    "marks": marks_sorted,
                    "inlines": inlines_sorted,
                }
            )
        )

    state_fields: Dict[str, Any] = {
        "canonical_state_epoch": g.CANONICAL_STATE_EPOCH,
        "document_id": document_id,
        "scope_id": scope_id,
        "actor_max": [[actor, seq] for actor, seq in sorted(actor_max.items())],
        "heads": heads,
        "quarantined": [],
        "texts": texts_cbor,
        "comments": [comments[cid] for cid in sorted(comments)],
        "component_registry": component_registry_cbor,
        "components": components_cbor,
        "root_owned_resources": [[0, tid, root_texts[tid]] for tid in sorted(root_texts)],
        "component_placement": component_placement_cbor,
    }
    if scope_policy_cbor is not None:
        state_fields["scope_policy"] = scope_policy_cbor
    state_map = _canon_map(state_fields)
    state_bytes = cbor.encode(state_map)
    summary = {
        "diagnostics": diagnostics,
        "states_map": states_map,
        "components": components,
        "clock_change_of": clock_change_of,
        "deps_of": deps_of,
        "scope_policy_entries": scope_policy_entries,
        "effective_scope_policy": effective_scope_policy,
    }
    return state_bytes, summary, saw_pending


def replay_all_permutations(
    document_id: bytes,
    scope_id: bytes,
    change_blobs: Sequence[bytes],
    domains: Domains,
    require_pending: bool = True,
) -> Tuple[bytes, Dict[str, Any], int]:
    """Replay every N! permutation of `change_blobs` and assert convergence and pending buffering."""

    cache_hasher = hashlib.sha256()
    cache_hasher.update(document_id)
    cache_hasher.update(scope_id)
    cache_hasher.update(b"\x01" if require_pending else b"\x00")
    for blob in change_blobs:
        cache_hasher.update(len(blob).to_bytes(4, "big"))
        cache_hasher.update(blob)
    cache_key = cache_hasher.digest()
    cached = _REPLAY_CACHE.get(cache_key)
    if cached is not None:
        return cached

    decoded_changes: List[Dict[str, Any]] = []
    for raw in change_blobs:
        value = cbor.decode(raw, cbor.change_limits(1 << 20))
        fields = g.check_change_body(value, (2,))
        if cbor.encode(value) != raw:
            raise ValueError("change bytes are not canonical CBOR")
        if bytes(value[1]) != document_id or bytes(value[2]) != scope_id:
            raise ValueError("change document_id/scope_id differs from family header")
        fields["change_id"] = domains.sha256("change-id", raw)
        decoded_changes.append(fields)

    canonical_bytes: Optional[bytes] = None
    final_summary: Optional[Dict[str, Any]] = None
    any_pending = False
    perm_count = 0
    for order in itertools.permutations(range(len(decoded_changes))):
        state_bytes, summary, saw_pending = _replay_one_order(
            document_id, scope_id, decoded_changes, order, domains
        )
        perm_count += 1
        if saw_pending:
            any_pending = True
        if canonical_bytes is None:
            canonical_bytes = state_bytes
            final_summary = summary
        elif state_bytes != canonical_bytes:
            raise ValueError(f"delivery permutation {list(order)} diverged from canonical state")

    if canonical_bytes is None or final_summary is None:
        raise ValueError("family has no changes")
    if require_pending and not any_pending:
        raise ValueError("family never exercised out-of-order pending-dependency buffering")
    result = (canonical_bytes, final_summary, perm_count)
    _REPLAY_CACHE[cache_key] = result
    return result


def _dataset_fields_ordered(durable: CborMap) -> List[Tuple[str, str]]:
    """Return `[(field_id, "text"|"int"), ...]` in dataset column declaration order."""

    register = None
    for name, value in g._map_items(durable, "durable-state"):
        if name == "columns":
            register = value
    if register is None or len(register) != 1 or register[0][1][0] != 1:
        raise ValueError("dataset lacks columns register")
    out: List[Tuple[str, str]] = []
    for record in register[0][1][1]:
        pairs = dict(g._map_items(record, "column"))
        out.append((str(pairs["field_id"]), str(pairs["type"])))
    return out


def _dataset_visible_rows(durable: CborMap) -> Dict[str, Dict[str, Any]]:
    """Return `{row_id: {field_id: visible_value}}` over all visible dataset cells (ADR-0023 D5)."""

    rows: Dict[str, Dict[str, Any]] = {}
    for name, value in g._map_items(durable, "durable-state"):
        if name != "cells":
            continue
        for key, register in g._map_items(value, "cells"):
            row_id, field_id = g.parse_dataset_cell_key(key)
            is_set, cell_val = _reads._visible(register)
            if is_set:
                rows.setdefault(row_id, {})[field_id] = cell_val
    return rows


def compute_table_projection(parsed: Dict[str, Any], component_id: bytes) -> List[Any]:
    """Recompute TableProjection v1 CBOR structure from admitted state."""

    by_id = {bytes(env["component_id"]): env for env in parsed["components"]}
    view = by_id.get(component_id)
    if view is None or view["type_id"] != "core.table-view":
        raise ValueError("component is not a core.table-view@1")
    _, dataset_id = view["references"]["source"]
    dataset = by_id.get(bytes(dataset_id))
    if dataset is None or dataset["profile"] != g.DATASET_PROFILE:
        raise ValueError("table-view source is not a core.dataset.v3 component")
    cols = _dataset_fields_ordered(dataset["durable"])
    rows_map = _dataset_visible_rows(dataset["durable"])
    fields_cbor = [[fid, 0 if ftype == "text" else 1] for fid, ftype in cols]
    rows_cbor: List[List[Any]] = []
    for row_id in sorted(rows_map):
        row_cells = rows_map[row_id]
        cells_cbor: List[List[Any]] = []
        for fid, ftype in cols:
            if fid not in row_cells:
                cells_cbor.append([fid, None])
            else:
                val = row_cells[fid]
                cells_cbor.append([fid, [0, val] if ftype == "text" else [1, val]])
        rows_cbor.append([row_id, cells_cbor])
    return [component_id, bytes(dataset_id), fields_cbor, rows_cbor]


def verify_chart_projection_v2_error(parsed: Dict[str, Any], component_id: bytes) -> None:
    """Verify that `component_id` is a live `core.chart-view@1` whose `core.dataset@1` source
    and configured `label_field`/`value_field` genuinely violate ADR-0023 rule V2.

    Raises ValueError if the component is missing, is not a `core.chart-view@1`, lacks a live
    `core.dataset@1` (`core.dataset.v3`) source, lacks visible string `label_field`/`value_field`,
    or satisfies rule V2 (meaning projection would succeed rather than error).
    """

    by_id = {bytes(env["component_id"]): env for env in parsed["components"]}
    view = by_id.get(component_id)
    if view is None or view["type_id"] != "core.chart-view" or int(view["version"]) != 1:
        raise ValueError(f"component {component_id.hex()} is not a core.chart-view@1")
    placement_states = {
        bytes(entry[0]): int(entry[1][0])
        for entry in parsed["state"].get("component_placement")[1]
    }
    if placement_states.get(component_id) == 2:
        raise ValueError(f"chart view {component_id.hex()} is tombstoned")
    durable = dict(g._map_items(view["durable"], "chart.durable"))
    lbl_ok, label_field = (
        _reads._visible(durable["label_field"]) if "label_field" in durable else (False, None)
    )
    val_ok, value_field = (
        _reads._visible(durable["value_field"]) if "value_field" in durable else (False, None)
    )
    if not (
        lbl_ok
        and val_ok
        and isinstance(label_field, str)
        and isinstance(value_field, str)
        and label_field
        and value_field
    ):
        raise ValueError(
            f"chart view {component_id.hex()} lacks visible non-empty string label_field/value_field"
        )
    source_ref = view["references"].get("source")
    if source_ref is None:
        raise ValueError(f"chart view {component_id.hex()} lacks source reference")
    _, dataset_id = source_ref
    dataset_id_bytes = bytes(dataset_id)
    dataset = by_id.get(dataset_id_bytes)
    if (
        dataset is None
        or dataset["type_id"] != "core.dataset"
        or int(dataset["version"]) != 1
        or dataset["profile"] != g.DATASET_PROFILE
    ):
        raise ValueError(
            f"chart view {component_id.hex()} source {dataset_id_bytes.hex()} is not a core.dataset@1"
        )
    if placement_states.get(dataset_id_bytes) == 2:
        raise ValueError(
            f"chart view {component_id.hex()} source dataset {dataset_id_bytes.hex()} is tombstoned"
        )
    cols = dict(_dataset_fields_ordered(dataset["durable"]))
    if cols.get(label_field) == "text" and cols.get(value_field) == "int":
        raise ValueError(
            f"chart view {component_id.hex()} satisfies ADR-0023 rule V2 "
            f"(label_field={label_field!r}:text, value_field={value_field!r}:int)"
        )


def compute_chart_projection(parsed: Dict[str, Any], component_id: bytes) -> Optional[List[Any]]:
    """Recompute ChartProjection v1 CBOR structure, or return None on rule V2 mismatch."""

    by_id = {bytes(env["component_id"]): env for env in parsed["components"]}
    view = by_id.get(component_id)
    if view is None or view["type_id"] != "core.chart-view":
        return None
    durable = dict(g._map_items(view["durable"], "chart.durable"))
    lbl_ok, label_field = _reads._visible(durable["label_field"]) if "label_field" in durable else (False, None)
    val_ok, value_field = _reads._visible(durable["value_field"]) if "value_field" in durable else (False, None)
    if not (lbl_ok and val_ok and isinstance(label_field, str) and isinstance(value_field, str)):
        return None
    _, dataset_id = view["references"]["source"]
    dataset = by_id.get(bytes(dataset_id))
    if dataset is None or dataset["profile"] != g.DATASET_PROFILE:
        return None
    cols = dict(_dataset_fields_ordered(dataset["durable"]))
    # ADR-0023 rule V2: label_field must be "text" and value_field must be "int".
    if cols.get(label_field) != "text" or cols.get(value_field) != "int":
        return None
    rows_map = _dataset_visible_rows(dataset["durable"])
    points: List[List[Any]] = []
    for row_id in sorted(rows_map):
        rc = rows_map[row_id]
        lbl = rc.get(label_field)
        val = rc.get(value_field)
        if isinstance(lbl, str) and type(val) is int:
            points.append([row_id, lbl, val])
    return [component_id, bytes(dataset_id), label_field, value_field, points]


def _derive_toc_outline(read_state: _reads.State) -> List[Tuple[int, str]]:
    """Derive heading outline `[(level, visible_text), ...]` in scope document order (ADR-0023 §1)."""

    outline: List[Tuple[int, str]] = []

    def walk(children: Sequence[bytes]) -> None:
        for cid in children:
            env = read_state.components[cid]
            if env["type_id"] == "core.heading":
                durable = dict(g._map_items(env["durable"], "heading.durable"))
                _, level = _reads._visible(durable["level"])
                text_id = env["owned"]["text"]
                outline.append((int(level), read_state.models[text_id].visible_text()))
            for _, sub_children in read_state.slots_of(cid):
                walk(sub_children)

    walk(read_state.children(("root",)))
    return outline


def _derive_flat_list_ordinals(read_state: _reads.State) -> List[Dict[str, Any]]:
    """Derive ADR-0023 Decision 3 L1-L3 flat-list projection over root children,
    honoring `list_start`, `list_restart`, and per-level `list_levels` (`start`, `restart_after`).
    """

    counters: Dict[Tuple[str, int], int] = {}
    level_configs: Dict[str, List[Dict[str, int]]] = {}
    items: List[Dict[str, Any]] = []
    for cid in read_state.children(("root",)):
        env = read_state.components[cid]
        durable = dict(g._map_items(env["durable"], "list.durable"))

        def vis(name: str) -> Any:
            if name not in durable:
                return None
            ok, val = _reads._visible(durable[name])
            return val if ok else None

        list_type = vis("list_type")
        indent = int(vis("indent") or 0)
        list_id = vis("list_id") or ""
        list_start = vis("list_start")
        list_restart = vis("list_restart")
        raw_levels = vis("list_levels")
        checked_raw = vis("checked")
        text_id = env["owned"]["text"]
        text_str = read_state.models[text_id].visible_text()

        # L1: no visible list_type => non-list item.
        if list_type is None:
            items.append({"text": text_str, "is_list": False, "ordinal": None, "checked": None})
            continue

        # Record per-level configuration when present on this list item.
        if isinstance(raw_levels, list):
            parsed_levels: List[Dict[str, int]] = []
            for entry in raw_levels:
                pairs = dict(g._map_items(entry, "list_levels.entry"))
                cfg: Dict[str, int] = {}
                if "start" in pairs and pairs["start"] is not None:
                    cfg["start"] = int(pairs["start"])
                if "restart_after" in pairs and pairs["restart_after"] is not None:
                    cfg["restart_after"] = int(pairs["restart_after"])
                parsed_levels.append(cfg)
            level_configs[list_id] = parsed_levels

        # L2: checked is ignored unless list_type == "task".
        effective_checked = checked_raw if list_type == "task" else None

        # L3: per-(list_id, indent) ordinal numbering for numbered lists with `list_levels`.
        levels_for_list = level_configs.get(list_id, [])
        for existing_list_id, other_level in list(counters):
            if existing_list_id != list_id or other_level <= indent:
                continue
            if other_level < len(levels_for_list):
                restart_after = levels_for_list[other_level].get("restart_after")
                if restart_after is not None and indent <= restart_after:
                    del counters[(existing_list_id, other_level)]

        ordinal: Optional[int] = None
        if list_type == "numbered":
            key = (list_id, indent)
            level_start = (
                levels_for_list[indent]["start"]
                if indent < len(levels_for_list) and "start" in levels_for_list[indent]
                else 1
            )
            if list_restart is not None:
                ordinal = int(list_restart)
            elif key in counters:
                ordinal = counters[key] + 1
            elif list_start is not None:
                ordinal = int(list_start)
            else:
                ordinal = level_start
            counters[key] = ordinal
        items.append(
            {
                "text": text_str,
                "is_list": True,
                "list_type": list_type,
                "indent": indent,
                "ordinal": ordinal,
                "checked": effective_checked,
            }
        )
    return items


def run_family_probes(
    family_id: str,
    summary: Dict[str, Any],
    read_state: _reads.State,
) -> None:
    """Assert definition-specific and cross-cutting semantic probes on the replayed state."""

    diagnostics: List[Tuple[Op, bytes, int]] = summary["diagnostics"]
    reasons = [r for _, _, r in diagnostics]

    if family_id in ("def-core-code-block-v1", "def-core-equation-v1"):
        for model in read_state.models.values():
            if model.mark_keys() or model.inline_atoms():
                raise ValueError(f"{family_id}: plain-text policy violated")
    elif family_id == "def-core-column-group-v1":
        if _reducer.SLOT not in reasons:
            raise ValueError("def-core-column-group-v1: expected SlotConstraintViolation for 6th column")
        cg = next(cid for cid, e in read_state.components.items() if e["type_id"] == "core.column-group")
        if len(read_state.children(("slot", cg, "columns"))) != 5:
            raise ValueError("def-core-column-group-v1: expected exactly 5 attached columns")
    elif family_id in ("def-core-column-v1", "def-core-table-row-v1"):
        if _reducer.SLOT not in reasons:
            raise ValueError(f"{family_id}: expected SlotConstraintViolation for root_placeable=false")
    elif family_id == "def-core-table-column-v1":
        if _reducer.SLOT not in reasons:
            raise ValueError("def-core-table-column-v1: expected SlotConstraintViolation for root_placeable=false")
        if _reducer.UNAVAILABLE not in reasons:
            raise ValueError("def-core-table-column-v1: expected TargetUnavailable for F3 tombstoned column cell attach")
    elif family_id == "def-core-details-v1":
        if _reducer.SLOT not in reasons:
            raise ValueError("def-core-details-v1: expected SlotConstraintViolation for 2nd summary")
        det = next(cid for cid, e in read_state.components.items() if e["type_id"] == "core.details")
        if len(read_state.children(("slot", det, "summary"))) != 1:
            raise ValueError("def-core-details-v1: expected exactly 1 attached summary")
        durable = dict(g._map_items(read_state.components[det]["durable"], "details.durable"))
        if "open" in durable:
            raise ValueError("def-core-details-v1: local field 'open' leaked into canonical state")
        cview = _reads.component_view(read_state, det)
        if cview[3].find("open") is not None:
            raise ValueError("def-core-details-v1: local field 'open' leaked into ComponentView")
    elif family_id == "def-core-table-v1":
        tbl = next(cid for cid, e in read_state.components.items() if e["type_id"] == "core.table")
        cols = read_state.children(("slot", tbl, "columns"))
        rows = read_state.children(("slot", tbl, "rows"))
        if len(cols) != 2 or len(rows) != 2:
            raise ValueError("def-core-table-v1: expected 2 columns and 2 rows")
        r1, r2 = rows[0], rows[1]
        c1, c2 = cols[0], cols[1]
        if len(read_state.children(("slot", r1, f"cell:{c1.hex()}"))) != 2:
            raise ValueError("def-core-table-v1: M1-M2 expected 2 blocks retained in top-left cell after merge+split")
        if len(read_state.children(("slot", r1, f"cell:{c2.hex()}"))) != 0:
            raise ValueError("def-core-table-v1: M1 expected covered cell to have 0 blocks")
        if len(read_state.children(("slot", r2, f"cell:{c1.hex()}"))) != 1:
            raise ValueError("def-core-table-v1: F4 expected row restore cascade to re-attach cell block")
    elif family_id == "def-core-toc-v1":
        outline = _derive_toc_outline(read_state)
        if len(outline) != 4:
            raise ValueError(f"def-core-toc-v1: expected 4 headings in TOC outline, got {outline!r}")
        if [lvl for lvl, _ in outline] != [2, 1, 2, 3]:
            raise ValueError(f"def-core-toc-v1: unexpected TOC heading levels {outline!r}")
    elif family_id == "cross-flat-list-ordinals-v1":
        derived = _derive_flat_list_ordinals(read_state)
        # Expected root order: i1 (num 1, checked ignored), i2 (num indent1=1), i7 (num indent1=2),
        # i3 (L1 non-list), i4 (num restart=10), i5 (num 11), i6 (task checked=True).
        if len(derived) != 7:
            raise ValueError(f"cross-flat-list-ordinals-v1: expected 7 root items, got {len(derived)}")
        if derived[0]["ordinal"] != 1 or derived[0]["checked"] is not None:
            raise ValueError(f"cross-flat-list-ordinals-v1: L2/L3 mismatch on i1: {derived[0]!r}")
        if derived[1]["ordinal"] != 1 or derived[2]["ordinal"] != 2:
            raise ValueError(f"cross-flat-list-ordinals-v1: L3 nested ordinal mismatch: {derived[1:3]!r}")
        if derived[3]["is_list"] is not False or derived[3]["ordinal"] is not None:
            raise ValueError(f"cross-flat-list-ordinals-v1: L1 non-list break failed: {derived[3]!r}")
        if derived[4]["ordinal"] != 10 or derived[5]["ordinal"] != 11:
            raise ValueError(f"cross-flat-list-ordinals-v1: L3 restart ordinal mismatch: {derived[4:6]!r}")
        if derived[6]["list_type"] != "task" or derived[6]["checked"] is not True:
            raise ValueError(f"cross-flat-list-ordinals-v1: task checked failed: {derived[6]!r}")
    elif family_id == "cross-wave1-scope-policy-and-uniqueness-v1":
        if _reducer.DUPLICATE_SIBLING_KEY not in reasons:
            raise ValueError(
                "cross-wave1-scope-policy-and-uniqueness-v1: expected DuplicateSiblingKey (5) diagnostic"
            )
        if summary.get("effective_scope_policy") is None:
            raise ValueError("cross-wave1-scope-policy-and-uniqueness-v1: expected active scope_policy")
        if _reads.answer(read_state, [9]) is None:
            raise ValueError("cross-wave1-scope-policy-and-uniqueness-v1: ReadQuery [9] must be non-null")
        root_children = read_state.children(("root",))
        root_types = [read_state.components[cid]["type_id"] for cid in root_children]
        if root_types != ["core.heading", "core.paragraph", "com.example.section", "com.example.section"]:
            raise ValueError(
                f"cross-wave1-scope-policy-and-uniqueness-v1: unexpected root child types {root_types!r}"
            )
        # Leading paragraph at index 1 must be empty.
        lead_p_tid = read_state.components[root_children[1]]["owned"]["text"]
        if read_state.models[lead_p_tid].visible_text() != "":
            raise ValueError("cross-wave1-scope-policy-and-uniqueness-v1: leading paragraph must be empty")
        # Attached sections at indices 2 and 3 must carry distinct keys {"intro", "outro"}.
        attached_sections = {}
        for cid in root_children[2:]:
            dur = dict(g._map_items(read_state.components[cid]["durable"], "section.durable"))
            ok, key_val = _reads._visible(dur["section_key"])
            if not ok or not isinstance(key_val, str):
                raise ValueError("cross-wave1-scope-policy-and-uniqueness-v1: attached section missing section_key")
            attached_sections[key_val] = cid
        if set(attached_sections) != {"intro", "outro"}:
            raise ValueError(
                f"cross-wave1-scope-policy-and-uniqueness-v1: expected section keys {{'intro', 'outro'}}, got {set(attached_sections)!r}"
            )
        sec_a = attached_sections["intro"]
        sec_a_title_tid = read_state.components[sec_a]["owned"]["title"]
        if read_state.models[sec_a_title_tid].mark_keys() != ["core.bold"]:
            raise ValueError("cross-wave1-scope-policy-and-uniqueness-v1: expected core.bold mark on section title")
        sec_a_kids = read_state.children(("slot", sec_a, "content"))
        if len(sec_a_kids) != 1:
            raise ValueError("cross-wave1-scope-policy-and-uniqueness-v1: expected 1 child in sec_a.content")
        p_a_tid = read_state.components[sec_a_kids[0]]["owned"]["text"]
        if read_state.models[p_a_tid].visible_text() != "Inside section!":
            raise ValueError("cross-wave1-scope-policy-and-uniqueness-v1: unexpected sec_a paragraph text")
        # Losing duplicate "intro" section must be detached.
        detached_sections = [
            cid for cid, env in read_state.components.items()
            if env["type_id"] == "com.example.section" and read_state.lifecycle(cid)[0] == "detached"
        ]
        if len(detached_sections) != 1:
            raise ValueError(
                f"cross-wave1-scope-policy-and-uniqueness-v1: expected 1 detached duplicate section, got {len(detached_sections)}"
            )
    elif family_id == "cross-wave1-capabilities-and-media-v1":
        if _reads.answer(read_state, [9]) is not None:
            raise ValueError("cross-wave1-capabilities-and-media-v1: ReadQuery [9] must be null")
        callout = next(cid for cid, e in read_state.components.items() if e["type_id"] == "core.callout")
        quote = next(cid for cid, e in read_state.components.items() if e["type_id"] == "core.blockquote")
        callout_kids = read_state.children(("slot", callout, "content"))
        callout_types = [read_state.components[cid]["type_id"] for cid in callout_kids]
        if callout_types != ["com.example.flow-card", "core.image"]:
            raise ValueError(
                f"cross-wave1-capabilities-and-media-v1: unexpected callout.content types {callout_types!r}"
            )
        img_durable = dict(g._map_items(read_state.components[callout_kids[1]]["durable"], "img.durable"))
        if (
            _reads._visible(img_durable["alt"]) != (True, "Hero diagram")
            or _reads._visible(img_durable["asset_ref"]) != (True, "asset://hero-1")
            or _reads._visible(img_durable["width"]) != (True, "50%")
        ):
            raise ValueError("cross-wave1-capabilities-and-media-v1: core.image Wave 1 fields mismatch")
        quote_kids = read_state.children(("slot", quote, "content"))
        quote_types = sorted(read_state.components[cid]["type_id"] for cid in quote_kids)
        if quote_types != ["com.example.flow-card", "core.audio", "core.video"]:
            raise ValueError(
                f"cross-wave1-capabilities-and-media-v1: unexpected quote.content types {quote_types!r}"
            )
        fil = next(cid for cid, e in read_state.components.items() if e["type_id"] == "core.file")
        fil_durable = dict(g._map_items(read_state.components[fil]["durable"], "fil.durable"))
        if (
            _reads._visible(fil_durable["alt"]) != (True, "Design spec PDF")
            or _reads._visible(fil_durable["asset_ref"]) != (True, "asset://spec-4")
            or _reads._visible(fil_durable["width"]) != (True, "75%")
        ):
            raise ValueError("cross-wave1-capabilities-and-media-v1: core.file Wave 1 fields mismatch")
