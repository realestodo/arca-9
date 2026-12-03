"""The read surface (roadmap step 2, RM6), recomputed from a snapshot.

A read view is a pure function of the canonical state. This module computes the view that a read
query names from an admitted snapshot alone: the envelopes and the definitions for a component, the
claimed lifecycle states (which admission already compared with the oracle's replay of the
placement log) for placement and children, the oracle's RText model for a text, and the canonical
thread for a comment. It never reads a view that a runtime produced.

Grammar (schemas/wire-protocol.cddl): read-query, component-view, component-lifecycle-view,
field-view, component-children, text-view, comment-ids, comment-view, root-texts.
"""

from typing import Any, Callable, Dict, List, Sequence, Tuple

from . import grammar as g
from . import reducer as _reducer
from . import rtext as _rtext
from .cbor import CborMap

Op = Tuple[bytes, int, int]


class ReadRefused(Exception):
    """The query is outside the grammar, or it names an identity that the state does not hold."""


def _op(value: Any) -> Op:
    return (bytes(value[0]), int(value[1]), int(value[2]))


def _text_map(entries: Dict[str, Any]) -> CborMap:
    """A CBOR map with text keys in canonical order: shorter keys first, then bytewise."""

    ordered = sorted(entries.items(), key=lambda item: (len(item[0].encode("utf-8")), item[0].encode("utf-8")))
    return CborMap(ordered)


READ_QUERY_TAGS: Tuple[int, ...] = (1, 2, 3, 4, 5, 6, 7, 8)


def check_read_query(value: Any) -> int:
    """read-query = [1, component-id] / [2, placement-target] / [3, text-id] / [4]
    / [5, comment-id] / [6] / [7, component-id, field-name] / [8]."""

    if not isinstance(value, list) or not value or type(value[0]) is not int:
        raise ReadRefused("a read query is an array that starts with its tag")
    tag = value[0]
    if tag in (4, 6, 8):
        if len(value) != 1:
            raise ReadRefused(f"read query {tag} takes no argument")
        return tag
    if tag in (1, 3, 5):
        if len(value) != 2 or not isinstance(value[1], bytes) or len(value[1]) != 16:
            raise ReadRefused(f"read query {tag} takes one 16-byte identity")
        return tag
    if tag == 2:
        if len(value) != 2 or not isinstance(value[1], list):
            raise ReadRefused("read query 2 takes one placement target")
        target = value[1]
        root = len(target) == 1 and target[0] == 0
        slot = (
            len(target) == 3 and target[0] == 1 and isinstance(target[1], bytes) and len(target[1]) == 16
            and isinstance(target[2], str) and target[2] != ""
        )
        if not (root or slot):
            raise ReadRefused("a placement target is [0] or [1, parent, slot]")
        return tag
    if tag == 7:
        if (
            len(value) != 3
            or not isinstance(value[1], bytes)
            or len(value[1]) != 16
            or not isinstance(value[2], str)
        ):
            raise ReadRefused("read query 7 takes [component-id, field-name]")
        field_bytes = len(value[2].encode("utf-8"))
        if field_bytes == 0 or field_bytes > 64:
            raise ReadRefused("read query 7 field-name must be 1..=64 UTF-8 bytes")
        return tag
    raise ReadRefused(f"read query tag {tag} is outside the closed set")


class State:
    """What the views are computed from: one admitted snapshot."""

    def __init__(self, parsed: Dict[str, Any], models: Dict[bytes, Any]) -> None:
        self.state = parsed["state"]
        self.components: Dict[bytes, Dict[str, Any]] = {
            bytes(envelope["component_id"]): envelope for envelope in parsed["components"]
        }
        self.models = models
        change_of = {clock_key: change_id for clock_key, change_id, _ in parsed["entries"]}
        dependencies = {change_id: listed for _, change_id, listed in parsed["entries"]}
        self.happens_before: Callable[[Op, Op], bool] = _reducer.make_happens_before(change_of, dependencies)
        placement = g.check_placement_state(self.state.get("component_placement"))
        # The claimed states equal the oracle's replay of the placement log: admission refused the
        # snapshot otherwise.
        self.lifecycles: Dict[bytes, Tuple[Any, ...]] = {
            bytes(item[0]): g._lifecycle_tuple(item[1]) for item in placement["states"]
        }

    def lifecycle(self, component_id: bytes) -> Tuple[Any, ...]:
        # A canonical state claims the lifecycle of every component that it holds, and admission
        # compared the claims with the replay. A component without a claim is not a state the
        # oracle can answer for.
        if component_id not in self.lifecycles:
            raise ReadRefused("the state claims no lifecycle for this component")
        return self.lifecycles[component_id]

    def children(self, target: Tuple[Any, ...]) -> List[bytes]:
        """The attached children of a target, in index order."""

        placed = [
            (state[2], component_id)
            for component_id, state in self.lifecycles.items()
            if state[0] == "attached" and state[1] == target
        ]
        return [component_id for _, component_id in sorted(placed)]

    def slots_of(self, parent: bytes) -> List[Tuple[str, List[bytes]]]:
        """The slots of `parent` that have children, by slot name."""

        names = sorted(
            {
                state[1][2]
                for state in self.lifecycles.values()
                if state[0] == "attached" and state[1][0] == "slot" and state[1][1] == parent
            }
        )
        return [(name, self.children(("slot", parent, name))) for name in names]


def _target_cbor(target: Tuple[Any, ...]) -> List[Any]:
    return [0] if target[0] == "root" else [1, target[1], target[2]]


def _visible(candidates: Sequence[Any]) -> Tuple[bool, Any]:
    """The visible value of a register (ADR-0022 rule R3): the candidate with the greatest
    OperationId wins, and a Clear has no value. Returns (is set, value); a set value may be null."""

    winner = max(candidates, key=lambda candidate: _op(candidate[0]))
    mark = winner[1]
    return (False, None) if mark[0] == 0 else (True, mark[1])


def component_view(state: State, component_id: bytes) -> List[Any]:
    envelope = state.components.get(component_id)
    if envelope is None:
        raise ReadRefused("the state holds no such component")
    durable = {name: value for name, value in g._map_items(envelope["durable"], "durable-state")}
    fields: Dict[str, Any] = {}
    for name, spec in g._map_items(envelope["fields"], "definition fields"):
        kind = g._schema_get(spec, "kind")
        if kind == "profile_state":
            is_set, value = _visible(durable[name]) if name in durable else (False, None)
            fields[name] = [0, value] if is_set else [0]
        elif kind == "profile_map":
            entries: Dict[str, Any] = {}
            if name in durable:
                for key, register in g._map_items(durable[name], f"durable-state.{name}"):
                    is_set, value = _visible(register)
                    if is_set:
                        entries[key] = value
            fields[name] = [1, _text_map(entries)]
        elif kind == "owned_resource":
            if name in envelope["owned"]:
                fields[name] = [2, envelope["owned"][name]]
        elif kind == "reference":
            if name in envelope["references"]:
                scope, target = envelope["references"][name]
                fields[name] = [3, [scope, target]]
        # A local field is never canonical state.
    lifecycle = state.lifecycle(component_id)
    if lifecycle[0] == "attached":
        lifecycle_cbor: List[Any] = [0, _target_cbor(lifecycle[1]), lifecycle[2]]
    else:
        lifecycle_cbor = [1] if lifecycle[0] == "detached" else [2]
    return [
        component_id,
        [envelope["type_id"], envelope["version"], envelope["definition_hash"]],
        lifecycle_cbor,
        _text_map(fields),
        [[name, children] for name, children in state.slots_of(component_id)],
    ]


def children_view(state: State, target: Sequence[Any]) -> List[bytes]:
    if target[0] == 0:
        return state.children(("root",))
    parent = bytes(target[1])
    if parent not in state.components:
        raise ReadRefused("the state holds no such parent component")
    return state.children(("slot", parent, target[2]))


def text_view(state: State, text_id: bytes) -> List[Any]:
    model = state.models.get(text_id)
    if model is None:
        raise ReadRefused("the state holds no such text")
    marks: List[List[Any]] = []
    for key in model.mark_keys():
        for start, end, value in sorted(model.mark_ranges(key), key=lambda item: (item[0], item[1])):
            marks.append([key, start, end, value])
    inlines = sorted(
        ([index, kind, value] for _, kind, value, index in model.inline_atoms() if index is not None),
        key=lambda item: item[0],
    )
    return [text_id, model.visible_text(), marks, inlines]


def _comments(state: State) -> Dict[bytes, Any]:
    return {bytes(thread[0]): thread for thread in state.state.get("comments")}


def comment_view(state: State, comment_id: bytes) -> List[Any]:
    thread = _comments(state).get(comment_id)
    if thread is None:
        raise ReadRefused("the state holds no such comment")
    start_anchor, end_anchor = thread[1]
    text_id = bytes(start_anchor[0])
    model = state.models.get(text_id)
    if model is None:
        raise ReadRefused("the anchor of the comment names a text that the state does not hold")

    def resolve(anchor: Any) -> int:
        return model.resolve_anchor(_rtext._reference(anchor[1]), _rtext._reference(anchor[2]), anchor[3])

    start, end = resolve(start_anchor), resolve(end_anchor)
    if start > end:
        # SPEC-005: a range whose anchors crossed collapses at its end only when both anchors name
        # the same gap; any other inversion has no range.
        if start_anchor[1] == end_anchor[1] and start_anchor[2] == end_anchor[2]:
            start = end
        else:
            raise ReadRefused("the anchors of the comment are inverted")
    status = max(thread[2], key=lambda candidate: _op(candidate[0]))[1]
    # Display order (ADR-0024 rule K6): Kahn's algorithm over happens-before, least OperationId first.
    entries = [(_op(message[0]), b"", (message,)) for message in thread[3]]
    ordered = _reducer.kahn_min(entries, state.happens_before)
    messages = [[entry[2][0][0], entry[2][0][1][0], entry[2][0][1][1]] for entry in ordered]
    return [comment_id, text_id, [start, end], status, messages, thread[4], thread[5]]


def comment_ids(state: State) -> List[bytes]:
    return sorted(_comments(state))


def root_texts(state: State) -> List[bytes]:
    return sorted(bytes(item[1]) for item in state.state.get("root_owned_resources"))


def resolve_reference_view(state: State, component_id: bytes, field_name: str) -> Any:
    envelope = state.components.get(component_id)
    if envelope is None:
        raise ReadRefused("the state holds no such component")
    fields = dict(g._map_items(envelope["fields"], "definition fields"))
    spec = fields.get(field_name)
    if spec is None or g._schema_get(spec, "kind") != "reference":
        raise ReadRefused("the component definition declares no such reference field")
    if field_name not in envelope["references"]:
        return None
    target_scope_raw, target_comp_raw = envelope["references"][field_name]
    target_scope, target_comp = bytes(target_scope_raw), bytes(target_comp_raw)
    if target_scope != bytes(state.state.get("scope_id")):
        code = 3
    elif target_comp not in state.components:
        code = 1
    elif state.lifecycle(target_comp)[0] == "tombstoned":
        code = 2
    else:
        target_env = state.components[target_comp]
        allowed = {
            (g._schema_get(item, "type_id"), int(g._schema_get(item, "schema_version")))
            for item in g._schema_get(spec, "target_definitions")
        }
        if (target_env["type_id"], int(target_env["version"])) not in allowed:
            code = 4
        else:
            code = 0
    return [code, [target_scope, target_comp]]


def effective_registry_view(state: State) -> List[List[Any]]:
    by_hash: Dict[bytes, Any] = {}
    for definition in g.official_state()["definitions"]:
        digest = g._DOMAINS.sha256("component-definition-hash", g.encode(definition))
        by_hash[digest] = definition
    for entry in state.state.get("component_registry")[1]:
        by_hash[bytes(entry[0])] = entry[1]
    return [[digest, by_hash[digest]] for digest in sorted(by_hash)]


def answer(state: State, query: Any) -> Any:
    """The view that `query` names, as a value to encode in canonical CBOR."""

    tag = check_read_query(query)
    if tag == 1:
        return component_view(state, bytes(query[1]))
    if tag == 2:
        return children_view(state, query[1])
    if tag == 3:
        return text_view(state, bytes(query[1]))
    if tag == 4:
        return comment_ids(state)
    if tag == 5:
        return comment_view(state, bytes(query[1]))
    if tag == 6:
        return root_texts(state)
    if tag == 7:
        return resolve_reference_view(state, bytes(query[1]), query[2])
    return effective_registry_view(state)
