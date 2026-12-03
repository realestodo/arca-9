"""The hand-written `expected` fields of the abstract cases, computed from a final state (RM4.7 T3b).

text-v1-cases.json and replication-v1-cases.json hold hand-written expectations. Every case has a digest of
the same id in connector-digests-v1.json, and the digest has a recorded post-state (the snapshot blob that
the regenerator took from the runner that computes the digest). The oracle admits that blob and computes,
from the state alone and with tools/oracle/rtext.py, every quantity that an `expected` field names:

* the visible text, the deleted text, the runs of the text and their contiguity in the complete order;
* the resolution of an anchor, from the origins that the case description implies on its initial text
  (the scalar before and the scalar after the gap of the initial run) and `rtext.resolve_anchor`;
* the projected ranges of a mark key, with `rtext.mark_ranges`;
* the accepted changes, the heads, and the quarantined changes, from the actor clock of the snapshot;
* the index units of the visible text.

A field that no final state can decide (an outcome of one delivery, a comparison across delivery orders,
the name of a diagnostic) is classed "outcome not derivable from the final state"; a flag that states a
non-rule is classed "documentary". A field that is not in the tables below is an error, so a new field
cannot pass unchecked. The recorded text projections are never the source of an expected value.

This module imports only the standard library and the oracle's own RText reference.
"""

from __future__ import annotations

from typing import Any, Callable, Dict, List, Optional, Tuple

from . import rtext as rt

DERIVED = "derived"
NOT_DERIVABLE = "outcome not derivable from the final state"
DOCUMENTARY = "documentary flag"


class StateView:
    """What a case check may read: the admitted state, and the text of the digest."""

    def __init__(self, parsed: Dict[str, Any], model: Optional[rt.RText]) -> None:
        self.parsed = parsed
        self.model = model
        self.visible = model.visible_text() if model is not None else ""
        self.entries: List[Tuple[Any, bytes, List[bytes]]] = [
            (clock_key, change_id, list(listed)) for clock_key, change_id, listed in parsed["entries"]
        ]
        self.heads: List[bytes] = list(parsed["heads"])
        self.quarantined: List[bytes] = list(parsed["quarantined"])

    def text(self) -> rt.RText:
        if self.model is None:
            raise ValueError("the digest names no text")
        return self.model


def _fail(message: str) -> None:
    raise ValueError(message)


def _equal(actual: Any, expected: Any, what: str) -> None:
    if actual != expected:
        _fail(f"{what}: the state gives {actual!r}, the case expects {expected!r}")


def actor_bytes(text: str) -> bytes:
    """A case actor, `01` or a 32-digit identifier, as the 16 bytes of an ActorId."""

    return int(text, 16).to_bytes(16, "big")


# ---------------------------------------------------------------------------
# text-v1-cases.json


def _initial_run(view: StateView, case: Dict[str, Any]) -> Optional[Tuple[Any, ...]]:
    """The run that holds the initial text of the case: the only run of that payload that hangs from START
    with the right origin END."""

    initial = case.get("initial", "")
    if initial == "":
        return None
    model = view.text()
    found = [
        run_id
        for run_id in model.run_ids()
        if model.run_text(run_id) == initial and model.run_origins(run_id) == (rt.START, rt.END)
    ]
    if len(found) != 1:
        _fail(f"the state holds {len(found)} runs that can be the initial text {initial!r}")
    return found[0]


def _initial_gap(case: Dict[str, Any], run_id: Any, scalar_index: int) -> Tuple[Any, Any]:
    """The left and right atoms of the gap at `scalar_index` of the initial text, as the author of an anchor
    saw them (the initial text had no tombstone)."""

    length = len(case["initial"])
    if not 0 <= scalar_index <= length:
        _fail(f"anchor index {scalar_index} lies outside the initial text of {length} scalars")
    left = rt.START if scalar_index == 0 else (run_id, scalar_index - 1)
    right = rt.END if scalar_index == length else (run_id, scalar_index)
    return left, right


def _text_visible(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(view.visible, value, "visible text")


def _text_forbidden(case: Dict[str, Any], view: StateView, value: Any) -> None:
    for fragment in value:
        if fragment in view.visible:
            _fail(f"the visible text {view.visible!r} contains the forbidden fragment {fragment!r}")


def _text_contiguous(case: Dict[str, Any], view: StateView, value: Any) -> None:
    model = view.text()
    order = model.complete_order()
    # The runs whose contiguity the case states are the texts that its branches insert, all of them.
    _equal(sorted(value), sorted(text for _, text in _branch_inserts(case)), "the runs that the case names")
    for fragment in value:
        runs = [run_id for run_id in model.run_ids() if model.run_text(run_id) == fragment]
        if len(runs) != 1:
            _fail(f"the state holds {len(runs)} runs with the payload {fragment!r}")
        first = order.index((runs[0], 0))
        if order[first : first + len(fragment)] != [(runs[0], offset) for offset in range(len(fragment))]:
            _fail(f"the scalars of the run {fragment!r} are not consecutive in the complete order")
        if fragment not in view.visible:
            _fail(f"the run {fragment!r} is not contiguous in the visible text")


def _text_deleted(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(view.text().deleted_text(), value, "deleted text")


def _branch_inserts(case: Dict[str, Any]) -> List[Tuple[bytes, str]]:
    inserts: List[Tuple[bytes, str]] = []
    for branch in case.get("branches", []):
        for command in branch["commands"]:
            if "insert" in command:
                inserts.append((actor_bytes(branch["actor"]), command["insert"]["text"]))
    return inserts


def _text_insert_survives(case: Dict[str, Any], view: StateView, value: Any) -> None:
    model = view.text()
    inserts = _branch_inserts(case)
    if not inserts:
        _fail("the case has no insert command")
    survives = all(
        any(
            run_id[0] == actor and model.run_text(run_id) == text and model.run_is_visible(run_id)
            for run_id in model.run_ids()
        )
        for actor, text in inserts
    )
    _equal(survives, value, "every inserted text survives")


def _text_resolved(case: Dict[str, Any], view: StateView, value: Any) -> None:
    run_id = _initial_run(view, case)
    model = view.text()
    described = {item["name"]: item for item in case.get("anchors", [])}
    _equal(sorted(value), sorted(described), "the anchors that the case names")
    for name, expected in value.items():
        anchor = described[name]
        association = {"BeforeConcurrent": rt.BEFORE_CONCURRENT, "AfterConcurrent": rt.AFTER_CONCURRENT}[anchor["association"]]
        left, right = _initial_gap(case, run_id, anchor["scalar_index"])
        _equal(model.resolve_anchor(left, right, association), expected, f"anchor {name}")


def _text_bold(case: Dict[str, Any], view: StateView, value: Any) -> None:
    ranges = view.text().mark_ranges("core.bold")
    setups = [step["mark"] for step in case.get("setup", []) if "mark" in step and step["mark"]["key"] == "core.bold"]
    if len(setups) != 1:
        _fail("the case does not describe exactly one core.bold mark")
    _equal([[start, end] for start, end, _ in ranges], value, "core.bold ranges in scalars")
    _equal([item for _, _, item in ranges], [setups[0]["value"]] * len(ranges), "core.bold values")


def _text_utf8(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(rt.utf8_len(view.visible), value, "UTF-8 bytes of the visible text")


def _text_utf16(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(rt.utf16_len(view.visible), value, "UTF-16 code units of the visible text")


def _text_scalars(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(len(view.visible), value, "Unicode scalars of the visible text")


def _text_boundaries(case: Dict[str, Any], view: StateView, value: Any) -> None:
    text = view.visible
    derived = [
        {"scalar": index, "utf8": rt.utf8_len(text[:index]), "utf16": rt.utf16_len(text[:index])}
        for index in range(len(text) + 1)
    ]
    _equal(derived, value, "scalar boundaries")


def _text_grapheme_flag(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(value, True, "the statement that the grapheme count is not normative")


def _text_applied_count(case: Dict[str, Any], view: StateView, value: Any) -> None:
    actors = {actor_bytes(branch["actor"]) for branch in case.get("branches", [])}
    accepted = sum(1 for clock_key, _, _ in view.entries if clock_key[0] in actors)
    _equal(accepted, value, "changes of the branch actors in the actor clock")


TEXT_FIELDS: Dict[str, Tuple[str, Callable[[Dict[str, Any], StateView, Any], None]]] = {
    "visible_text": (DERIVED, _text_visible),
    "forbidden_substrings": (DERIVED, _text_forbidden),
    "contiguous_runs": (DERIVED, _text_contiguous),
    "deleted_text": (DERIVED, _text_deleted),
    "insert_survives": (DERIVED, _text_insert_survives),
    "resolved_scalar_indexes": (DERIVED, _text_resolved),
    "bold_ranges_scalars": (DERIVED, _text_bold),
    "utf8_bytes": (DERIVED, _text_utf8),
    "utf16_code_units": (DERIVED, _text_utf16),
    "unicode_scalars": (DERIVED, _text_scalars),
    "scalar_boundaries": (DERIVED, _text_boundaries),
    "grapheme_count_is_not_normative": (DOCUMENTARY, _text_grapheme_flag),
    "change_applied_count": (DERIVED, _text_applied_count),
}


# ---------------------------------------------------------------------------
# replication-v1-cases.json


def _labelled_changes(case: Dict[str, Any], view: StateView) -> Dict[str, bytes]:
    """The change identity of each label of `changes`, from the actor clock."""

    ids: Dict[str, bytes] = {}
    for label, change in case["changes"].items():
        key = (actor_bytes(change["actor"]), change["sequence"])
        found = [change_id for clock_key, change_id, _ in view.entries if tuple(clock_key) == key]
        if len(found) != 1:
            _fail(f"the actor clock holds {len(found)} changes for {label} {key!r}")
        ids[label] = found[0]
    return ids


def _replication_final_applied(case: Dict[str, Any], view: StateView, value: Any) -> None:
    ids = _labelled_changes(case, view)
    by_id = {change_id: label for label, change_id in ids.items()}
    for label, change in case["changes"].items():
        listed = next(listed for _, change_id, listed in view.entries if change_id == ids[label])
        _equal(sorted(by_id.get(dependency, dependency.hex()) for dependency in listed), sorted(change["dependencies"]), f"dependencies of {label}")
    ordered = sorted(case["changes"], key=lambda label: case["changes"][label]["sequence"])
    _equal(ordered, value, "the changes of the actor clock in causal order")


def _replication_accepted_once(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(len(view.entries) == 1, value, "the actor clock holds exactly one accepted change")


def _fork_winner(case: Dict[str, Any], view: StateView) -> Tuple[str, str]:
    labels = case["same_actor_clock"]
    if len(labels) != 2 or len(view.quarantined) != 1 or len(view.entries) != 1:
        _fail("a fork case holds one accepted change and one quarantined change of one clock key")
    # The labels are named by hash order: the first is the lower hash. The accepted change is the one
    # with the lower ChangeId when the winner is the first label.
    accepted = view.entries[0][1]
    winner = labels[0] if accepted < view.quarantined[0] else labels[1]
    loser = labels[1] if winner == labels[0] else labels[0]
    return winner, loser


def _replication_canonical(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(_fork_winner(case, view)[0], value, "the accepted change of the forked clock key")


def _replication_quarantined(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal([_fork_winner(case, view)[1]], value, "the quarantined change")


def _replication_frontier_size(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(len(view.heads), value, "the number of heads")


def _replication_frontier(case: Dict[str, Any], view: StateView, value: Any) -> None:
    """The frontier of the state, derived from the snapshot heads (RM4.7 review fix, X8). A head is named by the
    role that the case gives to the change that depends on the former frontier (the case calls its dependencies
    `<role>_dependencies`): the head is such a change when it lists exactly as many dependencies as the former
    frontier held, every one of them accepted and none depending on another (they were concurrent heads). The
    names that the state yields, one per head, must be the frontier that the case expects."""

    former = case["initial_frontier"]
    roles = [key[: -len("_dependencies")] for key in case if key.endswith("_dependencies")]
    if len(roles) != 1:
        _fail("the case names the dependencies of exactly one role")
    _equal(sorted(case[roles[0] + "_dependencies"]), sorted(former), "the dependencies of the role are the former frontier")
    accepted = {change_id for _, change_id, _ in view.entries}
    names: List[str] = []
    for head in view.heads:
        listed = next((listed for _, change_id, listed in view.entries if change_id == head), None)
        if listed is None:
            _fail("a head is not in the actor clock")
        if len(listed) != len(former) or not set(listed) <= accepted:
            _fail("a head is not the change that depends on the former frontier")
        # The collapsed frontier was a set of concurrent heads: no dependency of the head depends on another.
        for _, change_id, other in view.entries:
            if change_id in listed and set(other) & set(listed):
                _fail("a dependency of the head change depends on another dependency, so it was not a head")
        names.append(roles[0])
    _equal(sorted(names), sorted(value), "the names of the heads of the state and the frontier of the case")


def _replication_components_unchanged(case: Dict[str, Any], view: StateView, value: Any) -> None:
    _equal(len(view.parsed["components"]) == 0, value, "the state holds no component, so none was changed")


REPLICATION_FIELDS: Dict[str, Tuple[str, Optional[Callable[[Dict[str, Any], StateView, Any], None]]]] = {
    "after_first_arrival": (NOT_DERIVABLE, None),
    "final_applied": (DERIVED, _replication_final_applied),
    "accepted_once": (DERIVED, _replication_accepted_once),
    "duplicate_is_noop": (NOT_DERIVABLE, None),
    "canonical": (DERIVED, _replication_canonical),
    "quarantined": (DERIVED, _replication_quarantined),
    "diagnostic": (NOT_DERIVABLE, None),
    "same_canonical_state_hash": (NOT_DERIVABLE, None),
    "frontier_size": (DERIVED, _replication_frontier_size),
    "frontier": (DERIVED, _replication_frontier),
    "component_state_unchanged": (DERIVED, _replication_components_unchanged),
}


# ---------------------------------------------------------------------------
# The checks


def check_expected(
    table: Dict[str, Tuple[str, Optional[Callable[[Dict[str, Any], StateView, Any], None]]]],
    case: Dict[str, Any],
    view: StateView,
) -> List[Tuple[str, str]]:
    """Compare every `expected` field of `case` with the quantity computed from `view`. Returns the class of
    each field. A field outside the table, a case with no derivable field, and a case none of whose derivable
    fields is the visible text or the accepted set are errors."""

    expected = case.get("expected")
    if not isinstance(expected, dict) or not expected:
        _fail("the case has no expected object")
    classes: List[Tuple[str, str]] = []
    for field, value in expected.items():
        if field not in table:
            _fail(f"the expected field {field!r} has no derivation and no classification")
        kind, derive = table[field]
        if kind == NOT_DERIVABLE:
            classes.append((field, kind))
            continue
        assert derive is not None
        derive(case, view, value)
        classes.append((field, kind))
    # A documentary flag is reported as documentary and decides nothing: it does not count as derived.
    derived = {field for field, kind in classes if kind == DERIVED}
    anchors = {"visible_text", "final_applied", "accepted_once", "canonical", "quarantined", "frontier_size", "frontier", "change_applied_count", "unicode_scalars"}
    if not derived & anchors:
        _fail("no expected field that decides the visible text or the accepted set could be derived")
    return classes


# ---------------------------------------------------------------------------
# In-memory mutations of the expected fields (the mutation check)


def _flip(text: str, position: int) -> str:
    replacement = "#" if text[position] != "#" else "$"
    return text[:position] + replacement + text[position + 1 :]


def expected_mutations(field: str, value: Any, visible: str) -> List[Tuple[Tuple[Any, ...], Any]]:
    """Changed copies of one expected value, each of which a derivable check must reject."""

    out: List[Tuple[Tuple[Any, ...], Any]] = []
    if field == "forbidden_substrings":
        # A flipped character of an absent fragment would stay absent: replace it with a present one.
        if value and visible:
            out.append((("present fragment",), [visible[:1]] + list(value[1:])))
        return out
    if isinstance(value, bool):
        return [(("negated",), not value)]
    if isinstance(value, int):
        return [(("plus one",), value + 1)]
    if isinstance(value, str):
        if not value:
            return [(("append",), "x")]
        return [(("first character",), _flip(value, 0)), (("last character",), _flip(value, len(value) - 1))]
    if isinstance(value, list):
        if not value:
            return [(("append",), ["x"])]
        for index in sorted({0, len(value) - 1}):
            item = value[index]
            for description, changed in expected_mutations(field, item, visible):
                copy = list(value)
                copy[index] = changed
                out.append((("item", index) + description, copy))
        out.append((("dropped last",), list(value[:-1])))
        return out
    if isinstance(value, dict):
        for key in sorted(value):
            for description, changed in expected_mutations(field, value[key], visible)[:1]:
                copy = dict(value)
                copy[key] = changed
                out.append((("key", key) + description, copy))
        return out
    return out
