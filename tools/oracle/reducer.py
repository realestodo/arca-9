"""Independent naive batch reducer of the placement log (RM4.6 P2, standard library only).

It is written from ADR-0022 decision 8 (sections 8.1 to 8.4 and the table of 8.2), ADR-0018 section
3, and ADR-0023 decision 2 (rules F1 to F4), and shares no code and no algorithm with the incremental
reducer of the runtime. The runtime keeps an ordered log and updates it entry by entry, undoing and
redoing a suffix. This module does the opposite on purpose:

* it orders the whole log at once with Kahn's algorithm, popping the ready entry with the minimum
  OperationId, over a happens-before relation that it computes for every pair of entries by a
  breadth-first search over the direct dependencies of the changes (no version vectors, no depth);
* it replays the ordered entries on a fresh state, and decides the Restore cascade rules from the
  ordered list itself (rule 2.2 asks whether an entry for the descendant lies between the tombstone
  and the restore, and the list answers by slicing), not from a running record.

Plain tuples are the data model. The caller (grammar.py) converts the snapshot's CBOR:

* an entry is `(op, component, action)`; `op` is `(actor, sequence, index)`;
* an action is `("attach" | "move" | "restore", target, before, after)`, `("detach",)`, or
  `("tombstone",)`;
* a target is `("root",)` or `("slot", parent, slot_name)`; a block reference is `("start",)`,
  `("end",)`, or `("component", id)`;
* a component is `{"created_by": op, "key": (type_id, version), "slots": {...}, "root_placeable": bool}`
  where each slot is `{"allowed": [(type_id, version)], "min": int, "max": int | None,
  "family": None | {"prefix": str, "key_slot": str, "key_definition": (type_id, version)}}`.

The result is `(states, diagnostics)`: `states` maps each component to `("attached", target, index)`,
`("detached",)`, or `("tombstoned",)`, and each diagnostic is `(op, component, reason)` with the
reason codes of the canonical state (0 cycle, 1 target unavailable, 2 slot constraint violation, 3
invalid anchor order, 4 invalid lifecycle transition).
"""

from typing import Any, Callable, Dict, List, Optional, Sequence, Set, Tuple

CYCLE = 0
UNAVAILABLE = 1
SLOT = 2
ANCHOR = 3
LIFECYCLE = 4

Op = Tuple[bytes, int, int]
Entry = Tuple[Op, bytes, Tuple[Any, ...]]

_HEX = set("0123456789abcdef")


def make_happens_before(
    change_of: Dict[Tuple[bytes, int], bytes], dependencies: Dict[bytes, Sequence[bytes]]
) -> Callable[[Op, Op], bool]:
    """Happens-before over OperationIds, by breadth-first search over direct dependencies.

    One actor is a chain ordered by (sequence, index). Two operations of different actors are
    related when the change of the first is reachable from the change of the second through
    dependencies. An operation whose change is not in the clock is related to nothing.
    """

    def happens_before(first: Op, second: Op) -> bool:
        if first[0] == second[0]:
            return (first[1], first[2]) < (second[1], second[2])
        source = change_of.get((first[0], first[1]))
        target = change_of.get((second[0], second[1]))
        if source is None or target is None:
            return False
        seen = {target}
        queue = [target]
        head = 0
        while head < len(queue):
            current = queue[head]
            head += 1
            for dependency in dependencies.get(current, ()):
                if dependency == source:
                    return True
                if dependency not in seen:
                    seen.add(dependency)
                    queue.append(dependency)
        return False

    return happens_before


def kahn_min(entries: Sequence[Entry], happens_before: Callable[[Op, Op], bool]) -> List[Entry]:
    """Kahn's algorithm with minimum-OperationId tie-breaking over happens-before between entries."""

    count = len(entries)
    precedes = [[i != j and happens_before(entries[i][0], entries[j][0]) for j in range(count)] for i in range(count)]
    done = [False] * count
    ordered: List[Entry] = []
    while len(ordered) < count:
        ready = [
            j
            for j in range(count)
            if not done[j] and all(done[i] or not precedes[i][j] for i in range(count))
        ]
        if not ready:
            raise ValueError("the happens-before relation of the placement log is cyclic")
        chosen = min(ready, key=lambda j: entries[j][0])
        done[chosen] = True
        ordered.append(entries[chosen])
    return ordered


def family_member(name: str) -> Optional[Tuple[str, bytes]]:
    """`prefix:<32 lowercase hexadecimal digits>` as (prefix, key component identity), else None."""

    prefix, separator, digits = name.partition(":")
    if not separator or len(digits) != 32 or not set(digits) <= _HEX:
        return None
    return prefix, bytes.fromhex(digits)


def slot_rules(component: Dict[str, Any], slot: str) -> Optional[Dict[str, Any]]:
    """The rules of a slot of `component`: a static slot, or a member of a slot family. A family
    entry declares no static slot (ADR-0023 rule F1)."""

    declared = component["slots"].get(slot)
    if declared is not None and declared["family"] is None:
        return {"allowed": declared["allowed"], "max": declared["max"], "family_key": None, "rule": None}
    member = family_member(slot)
    if member is None:
        return None
    prefix, key = member
    entry = component["slots"].get(prefix)
    if entry is None or entry["family"] is None:
        return None
    return {"allowed": entry["allowed"], "max": entry["max"], "family_key": key, "rule": entry["family"]}


class _State:
    """The replay state, as plain collections."""

    def __init__(self) -> None:
        self.where: Dict[bytes, Tuple[Any, ...]] = {}
        self.kids: Dict[Tuple[Any, ...], List[bytes]] = {}
        self.tombstoned: Set[bytes] = set()
        self.ever_tombstoned: Set[bytes] = set()
        self.ever_placed: Dict[Tuple[Any, ...], Set[bytes]] = {}
        self.diagnostics: List[Tuple[Op, bytes, int]] = []

    def slots_of(self, parent: bytes) -> List[Tuple[Any, ...]]:
        """The non-empty slots of `parent`, in slot-name order: static slots and family members."""

        return sorted(
            (
                target
                for target, children in self.kids.items()
                if children and target[0] == "slot" and target[1] == parent
            ),
            key=lambda target: target[2],
        )

    def descendants(self, root: bytes) -> List[Tuple[bytes, Tuple[Any, ...], List[bytes]]]:
        """The attached descendants of `root` in pre-order: for each, its slot and the order of the
        children of that slot at this moment."""

        found: List[Tuple[bytes, Tuple[Any, ...], List[bytes]]] = []

        def visit(parent: bytes) -> None:
            for slot in self.slots_of(parent):
                order = list(self.kids[slot])
                for child in order:
                    found.append((child, slot, order))
                    visit(child)

        visit(root)
        return found

    def detach(self, component: bytes) -> None:
        slot = self.where.pop(component, None)
        if slot is not None:
            self.kids[slot].remove(component)
            if not self.kids[slot]:
                del self.kids[slot]

    def attach(self, component: bytes, slot: Tuple[Any, ...], index: int) -> None:
        self.kids.setdefault(slot, []).insert(index, component)
        self.where[component] = slot


def _block_component(reference: Tuple[Any, ...]) -> Optional[bytes]:
    return reference[1] if reference[0] == "component" else None


def reduce_log(
    entries: Sequence[Entry],
    components: Dict[bytes, Dict[str, Any]],
    happens_before: Callable[[Op, Op], bool],
) -> Tuple[Dict[bytes, Tuple[Any, ...]], List[Tuple[Op, bytes, int]]]:
    """Orders the log by Kahn-min and replays it. Returns (states, diagnostics)."""

    ordered = kahn_min(entries, happens_before)
    state = _State()
    # The accepted tombstones: component -> (index in `ordered`, cascade as (descendant, slot, order)).
    tombstones: Dict[bytes, Tuple[int, List[Tuple[bytes, Tuple[Any, ...], List[bytes]]]]] = {}

    def refuse(op: Op, component: bytes, reason: int) -> None:
        state.diagnostics.append((op, component, reason))

    def leaving_breaks_minimum(component: bytes, new_slot: Optional[Tuple[Any, ...]]) -> bool:
        current = state.where.get(component)
        if current is None or current == new_slot or current[0] != "slot":
            return False
        owner = components.get(current[1])
        declared = owner["slots"].get(current[2]) if owner else None
        if declared is None or declared["family"] is not None or declared["min"] <= 0:
            return False
        return len(state.kids.get(current, [])) <= declared["min"]

    def is_family_key_live(op: Op, parent: bytes, rules: Dict[str, Any]) -> bool:
        """ADR-0023 rule F2: the key exists, has the key definition, its 129 happens before this
        entry (rule O4), and it is attached in the key slot of the owner's parent."""

        key = components.get(rules["family_key"])
        if key is None or key["key"] != rules["rule"]["key_definition"]:
            return False
        if not happens_before(key["created_by"], op):
            return False
        owner_slot = state.where.get(parent)
        if owner_slot is None or owner_slot[0] != "slot":
            return False
        return state.where.get(rules["family_key"]) == ("slot", owner_slot[1], rules["rule"]["key_slot"])

    for position, (op, component, action) in enumerate(ordered):
        kind = action[0]
        if component not in components:
            raise ValueError("the placement log names a component that the snapshot does not hold")
        if kind in ("tombstone", "detach"):
            if component in state.tombstoned:
                refuse(op, component, LIFECYCLE)
                continue
            if leaving_breaks_minimum(component, None):
                refuse(op, component, SLOT)
                continue
            state.detach(component)
            cascade = state.descendants(component)
            for slot in {slot for _, slot, _ in cascade}:
                for child in list(state.kids.get(slot, [])):
                    state.where.pop(child, None)
                state.kids.pop(slot, None)
            if kind == "tombstone":
                state.tombstoned.add(component)
                state.ever_tombstoned.add(component)
                tombstones[component] = (position, cascade)
            continue

        _, target, before, after = action
        if kind == "restore":
            if component not in state.tombstoned and component not in state.ever_tombstoned:
                refuse(op, component, LIFECYCLE)
                continue
        elif component in state.tombstoned:
            refuse(op, component, LIFECYCLE)
            continue

        slot_key: Tuple[Any, ...]
        if target[0] == "root":
            slot_key = ("root",)
            if not components[component]["root_placeable"]:
                refuse(op, component, SLOT)
                continue
        else:
            _, parent, slot = target
            slot_key = ("slot", parent, slot)
            if parent == component:
                refuse(op, component, CYCLE)
                continue
            owner = components.get(parent)
            if owner is None or parent in state.tombstoned:
                refuse(op, component, UNAVAILABLE)
                continue
            rules = slot_rules(owner, slot)
            if rules is None or components[component]["key"] not in rules["allowed"]:
                refuse(op, component, SLOT)
                continue
            # The ancestors of the parent: this component among them is a cycle, and the chain
            # must end at the scope root.
            cursor = parent
            rooted = False
            cycle = False
            while cursor in state.where:
                above = state.where[cursor]
                if above[0] == "root":
                    rooted = True
                    break
                if above[1] == component:
                    cycle = True
                    break
                cursor = above[1]
            if cycle:
                refuse(op, component, CYCLE)
                continue
            if not rooted:
                refuse(op, component, UNAVAILABLE)
                continue
            if rules["family_key"] is not None and not is_family_key_live(op, parent, rules):
                refuse(op, component, UNAVAILABLE)
                continue
            if rules["max"] is not None:
                if state.where.get(component) != slot_key and len(state.kids.get(slot_key, [])) >= rules["max"]:
                    refuse(op, component, SLOT)
                    continue
        if leaving_breaks_minimum(component, slot_key):
            refuse(op, component, SLOT)
            continue

        # Rows 2 to 5 of the table of ADR-0022 decision 8.2.
        named = [_block_component(before), _block_component(after)]
        if (
            (before[0] == "end" and after[0] == "start")
            or (named[0] is not None and named[0] == named[1])
            or component in named
            or any(anchor is not None and anchor not in state.ever_placed.get(slot_key, set()) for anchor in named)
        ):
            refuse(op, component, ANCHOR)
            continue
        # Rows 6 to 9.
        siblings = [child for child in state.kids.get(slot_key, []) if child != component]

        def place_of(reference: Tuple[Any, ...], edge: str, edge_value: int) -> Optional[int]:
            if reference[0] == edge:
                return edge_value
            if reference[0] == "component" and reference[1] in siblings:
                return siblings.index(reference[1]) + 1
            return None

        left = place_of(before, "start", 0)
        right = place_of(after, "end", len(siblings) + 1)
        if left is not None and right is not None and left < right:
            index = right - 1
        elif left is not None:
            index = left
        elif right is not None:
            index = right - 1
        else:
            index = len(siblings)
        state.detach(component)
        state.tombstoned.discard(component)
        state.attach(component, slot_key, index)
        state.ever_placed.setdefault(slot_key, set()).add(component)

        if kind != "restore" or component not in tombstones:
            continue
        # ADR-0022 decision 8.3, steps 2 and 3, from the ordered list.
        tombstone_position, cascade = tombstones[component]
        between = ordered[tombstone_position + 1 : position]
        for descendant, prior_slot, prior_order in cascade:
            if descendant in state.where or descendant in state.tombstoned:
                continue
            if any(other[1] == descendant for other in between):
                continue
            prior_parent = prior_slot[1]
            if prior_parent not in state.where:
                refuse(op, descendant, UNAVAILABLE)
                continue
            parent_rules = slot_rules(components[prior_parent], prior_slot[2])
            full = parent_rules is not None and parent_rules["max"] is not None and len(
                state.kids.get(prior_slot, [])
            ) >= parent_rules["max"]
            if parent_rules is None or components[descendant]["key"] not in parent_rules["allowed"] or full:
                refuse(op, descendant, SLOT)
                continue
            earlier = prior_order[: prior_order.index(descendant)]
            anchor = next((sibling for sibling in reversed(earlier) if state.where.get(sibling) == prior_slot), None)
            at = 0 if anchor is None else state.kids[prior_slot].index(anchor) + 1
            state.attach(descendant, prior_slot, at)

    states: Dict[bytes, Tuple[Any, ...]] = {}
    for component in components:
        states[component] = ("tombstoned",) if component in state.tombstoned else ("detached",)
    for slot, children in state.kids.items():
        target = ("root",) if slot[0] == "root" else slot
        for index, child in enumerate(children):
            states[child] = ("attached", target, index)
    return states, state.diagnostics
