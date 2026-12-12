"""Independent RText reference of the oracle (RM4.7 T3a, standard library only).

Independence. This module is written from SPEC-005 (sections 3, 5.6, 6, 8, 10, 11, 12, and 13),
ADR-0010 (the run-compressed canonical text state and the encoding of `head_side`: 0 is Left and 1 is
Right), and ADR-0024 decisions 1 and 4 (inline atoms and the causal mark winner). It imports nothing from
the Rust reference and shares no code and no algorithm with it. If this module and the Rust reference
disagree on a golden, the disagreement is a finding to report; neither side is adjusted to agree.

What it computes. From the canonical state of one text (`runs`, `deletions`, `marks`, `inlines`, SPEC-005
section 13.5) it recomputes the complete order of the atoms, the visible text, the position of every
inline atom, the resolution of an anchor, and the projection of every mark key. It applies no operation:
the replay of changes is not part of this module.

Model (SPEC-005 section 6, ADR-0010). An atom is `(run_id, offset)` where `run_id` is the OperationId
`(actor_bytes, sequence, index)` of its run, and `START` and `END` are the two sentinels. The first atom of
a run has the side `head_side` and the parent `right_origin` when the side is Left and `left_origin` when it
is Right. The atom at offset k > 0 is the right child of the atom at offset k - 1, and its right origin is
the right origin of the run (section 6.2). The AtomId order is the tuple order of the atoms, which is the
order of section 3: actor bytes, sequence, index, offset.

The two roots. The first atom of a run whose parent is START is a right child of START. The permanent END
sentinel is the last right child of START, and a head whose parent is END is a left child of END; in the
in-order traversal those left children come after every other atom and before END. SPEC-005 section 6.1
never produces such a head (a gap whose right origin is END is the gap after the last atom, which has no
right child), so the case is defined only to keep the order total for any admitted state.

Sibling order (section 8). Left siblings ascend by AtomId. For two right siblings the one whose right origin
occurs later is traversed first, and equal right origins are broken by the lower AtomId. The order of the
two right origins is the same total order, so a comparison may need the comparison of older atoms; an origin
is causally older than the atom that names it, so the recursion ends. A pair that is revisited while it is
being decided is a cycle and raises the typed error `origin cycle`.

No recursion over text length. A run of n scalars is an implicit right-child chain, so the tree is kept per
run (a parent run, the offset of the atom it hangs from, its side, and its depth in runs), never per scalar,
and a path is the chain of parent runs. The comparison `precedes` is a generator that yields the questions it
needs and a loop with an explicit stack answers them, so its depth does not touch the Python stack. The
complete order is an iterative in-order traversal with an explicit stack in which a chain of atoms with no
child is one segment, so its cost follows the number of runs and attachments, not the number of scalars.
`atom_sorted_order` sorts every atom by `precedes` and serves as the cross-check of the traversal.

Anchors (section 11) resolve BeforeConcurrent immediately after the left atom and AfterConcurrent
immediately before the right atom, in visible scalar indexes. A range whose two endpoints were created in
one gap and have crossed is collapsed and covers nothing; crossed endpoints anchored in different gaps are an
invalid range (typed error).

Marks (section 13, ADR-0024 decision 4). Per key, a span resolves to `[start, end)` in visible scalar
indexes through its anchors (Fixed: start AfterConcurrent and end BeforeConcurrent; Expanding: start
BeforeConcurrent and end AfterConcurrent; Explicit: the two encoded associations). Per maximal interval
between span boundaries the winner is the causally maximal covering span with the greatest OperationId, and a
Clear winner leaves no value. Adjacent intervals with equal values are merged.

Index units (section 12). The functions `utf16_len` and `utf8_len` give the length of a prefix; the expected
projections are in UTF-16 code units.

Origin order (section 5.1, RM4.7 review fix, X3). The left origin of a run must occur before its right origin, by
`precedes`: `check_origin_order` raises the typed error `origin order` for the first run that breaks the rule.
START cannot be a right origin, END cannot be a left origin, and adjacency is not required.

Head sides (section 6.1, RM4.7 T3b). The side that a state stores for the head of a run is not trusted: it is
derived again from causality. The head is a right child of its left origin unless the left origin has an
ordinary right-side child in the causal prepare version of the run, in which case it is a left child of the
right origin. A right-side child of the left origin is a run whose stored side is Right and whose left origin
is that atom, and it is in the prepare version when the operation that created it happens before the
operation of the run; the implicit chain child of a left origin that is not the last scalar of its run is
always in the prepare version, because it belongs to the run that holds the origin. The terminal sentinel is
not a run, so it is never counted as a right child of START. `derive_head_side` answers for one run and
`check_head_sides` raises the typed error `head side mismatch` for the first run whose stored side differs;
a mismatch is a finding to report, not something to adjust.
"""

from __future__ import annotations

import bisect
import functools
from dataclasses import dataclass
from typing import Any, Callable, Dict, Generator, Iterable, List, Optional, Sequence, Tuple

from . import cbor

START = "START"
END = "END"

LEFT = 0
RIGHT = 1
BEFORE_CONCURRENT = 0
AFTER_CONCURRENT = 1
FIXED = 0
EXPANDING = 1
EXPLICIT = 2

OpId = Tuple[bytes, int, int]
Atom = Tuple[OpId, int]


class OracleError(Exception):
    """A typed failure of the reference: `kind` names the violated rule."""

    def __init__(self, kind: str, detail: str = "") -> None:
        super().__init__(kind if not detail else f"{kind}: {detail}")
        self.kind = kind
        self.detail = detail


class _Clear:
    """The value of a mark span that clears its key."""

    def __repr__(self) -> str:
        return "CLEAR"


CLEAR = _Clear()


@dataclass(frozen=True)
class Mark:
    """One mark span of a text: an anchor is `(left, right, association)`."""

    operation: OpId
    key: str
    start: Tuple[Any, Any, int]
    end: Tuple[Any, Any, int]
    value: Any
    mode: int
    start_association: Optional[int] = None
    end_association: Optional[int] = None


def utf16_len(prefix: str) -> int:
    """Length of `prefix` in UTF-16 code units (SPEC-005 section 12)."""

    return sum(2 if ord(character) > 0xFFFF else 1 for character in prefix)


def utf8_len(prefix: str) -> int:
    """Length of `prefix` in UTF-8 bytes (SPEC-005 section 12)."""

    return len(prefix.encode("utf-8"))


def _plain_key(value: Any) -> Any:
    """A hashable and comparable key that keeps the type, so that true and 1 differ."""

    if isinstance(value, (list, tuple)):
        return (type(value).__name__, tuple(_plain_key(item) for item in value))
    if isinstance(value, dict):
        return ("dict", tuple(sorted((_plain_key(k), _plain_key(v)) for k, v in value.items())))
    return (type(value).__name__, value)


class RText:
    """The reference model of one text, built from its canonical state."""

    def __init__(
        self,
        runs: Sequence[Any],
        deletions: Iterable[Any] = (),
        marks: Iterable[Mark] = (),
        inlines: Iterable[Any] = (),
        happens_before: Optional[Callable[[OpId, OpId], bool]] = None,
        value_key: Optional[Callable[[Any], Any]] = None,
    ) -> None:
        self._happens_before = happens_before
        self._value_key = value_key or _plain_key
        self._marks = list(marks)
        self._inlines = list(inlines)
        self._ids: List[OpId] = []
        self._chars: List[str] = []
        self._count: List[int] = []
        self._lo: List[Any] = []
        self._ro: List[Any] = []
        self._side: List[int] = []
        self._index: Dict[OpId, int] = {}
        for record in runs:
            self._add_run(record)
        self._resolve_parents()
        self._read_deletions(deletions)
        self._right_by_left: Dict[Any, List[int]] = {}
        for position in range(len(self._ids)):
            if self._side[position] == RIGHT:
                self._right_by_left.setdefault(self._lo[position], []).append(position)
        self._depth: Optional[List[int]] = None
        self._segments: Optional[List[Tuple[int, int, int]]] = None
        self._memo: Dict[Tuple[Any, Any], bool] = {}

    # ---- construction and validation ----

    def _add_run(self, record: Sequence[Any]) -> None:
        run_id, left, right, payload, count, side = record
        run_id = (bytes(run_id[0]), int(run_id[1]), int(run_id[2]))
        if run_id in self._index:
            raise OracleError("duplicate run", repr(run_id))
        if type(side) is not int or side not in (LEFT, RIGHT):
            raise OracleError("invalid head side", repr(side))
        try:
            text = bytes(payload).decode("utf-8")
        except UnicodeDecodeError as error:
            raise OracleError("invalid utf-8", str(error)) from None
        if count < 1:
            raise OracleError("empty run", repr(run_id))
        if len(text) != count:
            raise OracleError("scalar count", f"{len(text)} scalars, declared {count}")
        self._index[run_id] = len(self._ids)
        self._ids.append(run_id)
        self._chars.append(text)
        self._count.append(count)
        self._lo.append(left)
        self._ro.append(right)
        self._side.append(side)

    def _check_ref(self, ref: Any) -> None:
        if ref == START or ref == END:
            return
        run_id, offset = ref
        position = self._index.get(run_id)
        if position is None or not 0 <= offset < self._count[position]:
            raise OracleError("unknown atom", repr(ref))

    def _resolve_parents(self) -> None:
        total = len(self._ids)
        self._parent_run: List[Optional[int]] = [None] * total
        self._attach: List[Optional[int]] = [None] * total
        self._root_kind: List[Optional[str]] = [None] * total
        self._left_children: Dict[Tuple[int, int], List[int]] = {}
        self._right_children: Dict[Tuple[int, int], List[int]] = {}
        self._root_right: List[int] = []
        self._root_left_of_end: List[int] = []
        attach_sets: List[set] = [set() for _ in range(total)]
        for position in range(total):
            self._check_ref(self._lo[position])
            self._check_ref(self._ro[position])
            parent = self._ro[position] if self._side[position] == LEFT else self._lo[position]
            if parent == START:
                if self._side[position] == LEFT:
                    raise OracleError("invalid origin", "a left child of START")
                self._root_kind[position] = "S"
                self._root_right.append(position)
            elif parent == END:
                if self._side[position] == RIGHT:
                    raise OracleError("invalid origin", "a right child of END")
                self._root_kind[position] = "E"
                self._root_left_of_end.append(position)
            else:
                parent_position = self._index[parent[0]]
                self._parent_run[position] = parent_position
                self._attach[position] = parent[1]
                attach_sets[parent_position].add(parent[1])
                table = self._left_children if self._side[position] == LEFT else self._right_children
                table.setdefault((parent_position, parent[1]), []).append(position)
        self._attach_offsets = [sorted(offsets) for offsets in attach_sets]

    def _read_deletions(self, deletions: Iterable[Any]) -> None:
        per_run: Dict[int, List[Tuple[int, int]]] = {}
        for run_id, start, count in deletions:
            position = self._index.get((bytes(run_id[0]), int(run_id[1]), int(run_id[2])))
            if position is None:
                raise OracleError("unknown atom", f"deletion of an unknown run {run_id!r}")
            if count < 1:
                raise OracleError("empty interval", repr((run_id, start, count)))
            if start < 0 or start + count > self._count[position]:
                raise OracleError("unknown atom", f"deletion {start}+{count} outside a run of {self._count[position]}")
            per_run.setdefault(position, []).append((start, start + count))
        self._del: Dict[int, Tuple[List[int], List[int], List[int]]] = {}
        for position, intervals in per_run.items():
            merged: List[List[int]] = []
            for start, end in sorted(intervals):
                if merged and start <= merged[-1][1]:
                    merged[-1][1] = max(merged[-1][1], end)
                else:
                    merged.append([start, end])
            starts = [item[0] for item in merged]
            ends = [item[1] for item in merged]
            cumulative: List[int] = []
            running = 0
            for start, end in merged:
                cumulative.append(running)
                running += end - start
            self._del[position] = (starts, ends, cumulative)

    def _locate(self, atom: Any) -> Tuple[int, int]:
        position = self._index.get(atom[0])
        if position is None or not 0 <= atom[1] < self._count[position]:
            raise OracleError("unknown atom", repr(atom))
        return position, atom[1]

    def _ensure_depths(self) -> List[int]:
        if self._depth is not None:
            return self._depth
        total = len(self._ids)
        depth: List[Optional[int]] = [None] * total
        for start in range(total):
            if depth[start] is not None:
                continue
            path: List[int] = []
            seen: set = set()
            current: Optional[int] = start
            while current is not None and depth[current] is None:
                if current in seen:
                    raise OracleError("origin cycle", "the parents of the runs form a cycle")
                seen.add(current)
                path.append(current)
                current = self._parent_run[current]
            level = -1 if current is None else depth[current]
            for node in reversed(path):
                level += 1
                depth[node] = level
        self._depth = [int(item) for item in depth]  # type: ignore[arg-type]
        return self._depth

    # ---- the total order (SPEC-005 section 8) ----

    def _atom_id(self, position: int, offset: int) -> Tuple[OpId, int]:
        return (self._ids[position], offset)

    def _right_before(self, first: Tuple[int, int], second: Tuple[int, int]) -> Generator[Any, bool, bool]:
        """Section 8.2 for two right siblings given as (run position, offset): the sibling whose right
        origin occurs later is traversed first, and equal right origins fall back to the lower AtomId."""

        first_origin, second_origin = self._ro[first[0]], self._ro[second[0]]
        if first_origin == second_origin:
            return self._atom_id(*first) < self._atom_id(*second)
        later = yield (second_origin, first_origin)
        return later

    def _compare(self, a: Any, b: Any) -> Generator[Any, bool, bool]:
        if a == b:
            return False
        if a == START:
            return True
        if b == START:
            return False
        if b == END:
            return True
        if a == END:
            return False
        depth = self._ensure_depths()
        position_a, offset_a = self._locate(a)
        position_b, offset_b = self._locate(b)
        if position_a == position_b:
            return offset_a < offset_b
        run_a, run_b = position_a, position_b
        below_a: Optional[int] = None
        below_b: Optional[int] = None
        while depth[run_a] > depth[run_b]:
            below_a = run_a
            run_a = self._parent_run[run_a]  # type: ignore[assignment]
        while depth[run_b] > depth[run_a]:
            below_b = run_b
            run_b = self._parent_run[run_b]  # type: ignore[assignment]
        if run_a == run_b:
            # One atom lies in this run and the other one hangs below it through a run attached here.
            if below_b is not None:
                hang, side = self._attach[below_b], self._side[below_b]
                if offset_a == hang:
                    return side == RIGHT
                if offset_a < hang:
                    return True
                if side == LEFT:
                    return False
                x_first = yield from self._right_before((below_b, 0), (run_a, hang + 1))  # type: ignore[operator]
                return not x_first
            assert below_a is not None
            hang, side = self._attach[below_a], self._side[below_a]
            if offset_b == hang:
                return side == LEFT
            if offset_b < hang:
                return False
            if side == LEFT:
                return True
            x_first = yield from self._right_before((below_a, 0), (run_b, hang + 1))  # type: ignore[operator]
            return x_first
        while True:
            parent_a, parent_b = self._parent_run[run_a], self._parent_run[run_b]
            if parent_a is None or parent_b is None or parent_a == parent_b:
                break
            run_a, run_b = parent_a, parent_b
        if self._parent_run[run_a] is None:
            kind_a, kind_b = self._root_kind[run_a], self._root_kind[run_b]
            if kind_a != kind_b:
                return kind_a == "S"
            if kind_a == "S":
                x_first = yield from self._right_before((run_a, 0), (run_b, 0))
                return x_first
            return self._ids[run_a] < self._ids[run_b]
        parent = self._parent_run[run_a]
        hang_a, hang_b = self._attach[run_a], self._attach[run_b]
        side_a, side_b = self._side[run_a], self._side[run_b]
        if hang_a == hang_b:
            if side_a != side_b:
                return side_a == LEFT
            if side_a == LEFT:
                return self._ids[run_a] < self._ids[run_b]
            x_first = yield from self._right_before((run_a, 0), (run_b, 0))
            return x_first
        if hang_a < hang_b:
            if side_a == LEFT:
                return True
            x_first = yield from self._right_before((run_a, 0), (parent, hang_a + 1))  # type: ignore[operator,arg-type]
            return x_first
        if side_b == LEFT:
            return False
        x_first = yield from self._right_before((run_b, 0), (parent, hang_b + 1))  # type: ignore[operator,arg-type]
        return not x_first

    def _solve(self, a: Any, b: Any) -> bool:
        """Answer `precedes(a, b)` with an explicit stack of pending questions."""

        key = (a, b)
        if key in self._memo:
            return self._memo[key]
        pending = {key}
        stack: List[Tuple[Tuple[Any, Any], Generator[Any, bool, bool]]] = [(key, self._compare(a, b))]
        answer: Optional[bool] = None
        while stack:
            current, generator = stack[-1]
            try:
                request = generator.send(answer)
            except StopIteration as stop:
                self._memo[current] = bool(stop.value)
                pending.discard(current)
                stack.pop()
                answer = bool(stop.value)
                continue
            if request in self._memo:
                answer = self._memo[request]
                continue
            if request in pending:
                raise OracleError("origin cycle", f"the comparison of {request!r} depends on itself")
            pending.add(request)
            stack.append((request, self._compare(*request)))
            answer = None
        return bool(answer)

    def precedes(self, a: Any, b: Any) -> bool:
        """True when `a` is strictly before `b` in the complete order, tombstones included."""

        for atom in (a, b):
            if atom != START and atom != END:
                self._locate(atom)
        return self._solve(a, b)

    # ---- origin order (SPEC-005 section 5.1) ----

    def check_origin_order(self) -> None:
        """Admission of the origins of every run (SPEC-005 section 5.1, RM4.7 review fix, X3): the left origin
        of a run occurs before its right origin in the complete order, by `precedes`. START is the least
        reference and END the greatest, so START cannot be a right origin and END cannot be a left origin, and
        a run cannot name one atom as both origins. Adjacency is not required: the author chose the gap by
        section 7, and a receiver does not check it. The first run that breaks the rule raises the typed error
        `origin order`; the relative order of two existing atoms never changes, so the verdict does not depend
        on the order in which the runs were delivered."""

        for position, run_id in enumerate(self._ids):
            if not self.precedes(self._lo[position], self._ro[position]):
                raise OracleError(
                    "origin order",
                    f"run {run_id!r}: the left origin {self._lo[position]!r} does not precede the right origin "
                    f"{self._ro[position]!r}",
                )

    def has_right_slot_unlike_atom_id_order(self) -> bool:
        """True when some right-side slot holds right siblings whose order by SPEC-005 8.2 (`_sort_right`: the
        later right origin first, then the lower AtomId) differs from their order by ascending AtomId. The
        siblings of a slot are the right-side heads that hang from one atom (or from START) and, for an atom
        that is not the last of its run, the implicit chain child. This is the shape that an order which ranked
        right origins by AtomId, instead of by their places in the text, gets wrong."""

        slots: List[List[Tuple[int, int]]] = [[(position, 0) for position in self._root_right]]
        for (position, offset), heads in self._right_children.items():
            slot = [(head, 0) for head in heads]
            if offset + 1 < self._count[position]:
                slot.append((position, offset + 1))
            slots.append(slot)
        for slot in slots:
            if len(slot) < 2:
                continue
            by_atom_id = sorted(slot, key=lambda child: self._atom_id(*child))
            if by_atom_id != self._sort_right(list(slot)):
                return True
        return False

    # ---- head sides (SPEC-005 section 6.1) ----

    def derive_head_side(
        self, run_id: Any, happens_before: Optional[Callable[[OpId, OpId], bool]] = None
    ) -> int:
        """The side of the head of the run `run_id` that section 6.1 gives, from the left origin and the causal
        prepare version of the run, using only the stored sides of the other runs."""

        position = self._index.get((bytes(run_id[0]), int(run_id[1]), int(run_id[2])))
        if position is None:
            raise OracleError("unknown atom", f"no run {run_id!r}")
        left = self._lo[position]
        if left == END:
            raise OracleError("invalid origin", "END cannot be a left origin")
        if left != START:
            holder, offset = self._locate(left)
            if offset + 1 < self._count[holder]:
                return LEFT  # the implicit chain child of the origin is in every prepare version that holds the run
        before = happens_before if happens_before is not None else self._happens_before
        for other in self._right_by_left.get(left, ()):
            if other == position:
                continue
            if before is None:
                raise OracleError("no happens-before", "a candidate right child needs a causal relation")
            if before(self._ids[other], self._ids[position]):
                return LEFT
        return RIGHT

    def check_head_sides(self, happens_before: Optional[Callable[[OpId, OpId], bool]] = None) -> None:
        """Every stored head side must equal the derived one; the first difference is the typed error
        `head side mismatch`."""

        for position, run_id in enumerate(self._ids):
            derived = self.derive_head_side(run_id, happens_before)
            if derived != self._side[position]:
                raise OracleError(
                    "head side mismatch",
                    f"run {run_id!r} stores {'Left' if self._side[position] == LEFT else 'Right'}, "
                    f"SPEC-005 section 6.1 gives {'Left' if derived == LEFT else 'Right'}",
                )

    # ---- the complete order, visibility, and ranks ----

    def _sort_right(self, candidates: List[Tuple[int, int]]) -> List[Tuple[int, int]]:
        def compare(first: Tuple[int, int], second: Tuple[int, int]) -> int:
            first_origin, second_origin = self._ro[first[0]], self._ro[second[0]]
            if first_origin == second_origin:
                return -1 if self._atom_id(*first) < self._atom_id(*second) else 1
            return -1 if self._solve(second_origin, first_origin) else 1

        return sorted(candidates, key=functools.cmp_to_key(compare))

    def _order(self) -> List[Tuple[int, int, int]]:
        if self._segments is not None:
            return self._segments
        self._ensure_depths()
        stack: List[Tuple[Any, ...]] = []

        def push(items: List[Tuple[Any, ...]]) -> None:
            stack.extend(reversed(items))

        roots = [("node", position, 0) for position, _ in self._sort_right([(p, 0) for p in self._root_right])]
        ends = [("node", position, 0) for position in sorted(self._root_left_of_end, key=lambda p: self._ids[p])]
        push(roots + ends)
        segments: List[Tuple[int, int, int]] = []
        while stack:
            item = stack.pop()
            if item[0] == "seg":
                segments.append((item[1], item[2], item[3]))
                continue
            _, position, offset = item
            attached = self._attach_offsets[position]
            slot = bisect.bisect_left(attached, offset)
            if slot == len(attached):
                stack.append(("seg", position, offset, self._count[position]))
                continue
            hang = attached[slot]
            items: List[Tuple[Any, ...]] = []
            if offset < hang:
                items.append(("seg", position, offset, hang))
            for child in sorted(self._left_children.get((position, hang), ()), key=lambda p: self._ids[p]):
                items.append(("node", child, 0))
            items.append(("seg", position, hang, hang + 1))
            candidates = [(child, 0) for child in self._right_children.get((position, hang), ())]
            if hang + 1 < self._count[position]:
                candidates.append((position, hang + 1))
            for child, start in self._sort_right(candidates):
                items.append(("node", child, start))
            push(items)
        if sum(end - start for _, start, end in segments) != sum(self._count):
            raise OracleError("origin cycle", "some atoms are unreachable from START")
        self._segments = segments
        prefix: List[int] = []
        running = 0
        self._segment_starts: Dict[int, List[Tuple[int, int, int]]] = {}
        for index, (position, start, end) in enumerate(segments):
            prefix.append(running)
            running += self._visible_in(position, start, end)
            self._segment_starts.setdefault(position, []).append((start, index, end))
        for entries in self._segment_starts.values():
            entries.sort()
        self._segment_prefix = prefix
        self._total_visible = running
        return segments

    def _deleted_before(self, position: int, offset: int) -> int:
        record = self._del.get(position)
        if record is None:
            return 0
        starts, ends, cumulative = record
        slot = bisect.bisect_right(starts, offset) - 1
        if slot < 0:
            return 0
        return cumulative[slot] + max(0, min(ends[slot], offset) - starts[slot])

    def _visible_in(self, position: int, start: int, end: int) -> int:
        return (end - start) - (self._deleted_before(position, end) - self._deleted_before(position, start))

    def _is_visible(self, position: int, offset: int) -> bool:
        return self._deleted_before(position, offset + 1) == self._deleted_before(position, offset)

    def _visible_slice(self, position: int, start: int, end: int) -> str:
        text = self._chars[position]
        record = self._del.get(position)
        if record is None:
            return text[start:end]
        starts, ends, _ = record
        pieces: List[str] = []
        cursor = start
        slot = max(0, bisect.bisect_right(starts, start) - 1)
        while slot < len(starts) and starts[slot] < end:
            low, high = max(starts[slot], start), min(ends[slot], end)
            if high > low:
                if low > cursor:
                    pieces.append(text[cursor:low])
                cursor = max(cursor, high)
            slot += 1
        if cursor < end:
            pieces.append(text[cursor:end])
        return "".join(pieces)

    def _rank(self, atom: Any) -> int:
        """The number of visible atoms strictly before `atom` in the complete order."""

        self._order()
        position, offset = self._locate(atom)
        entries = self._segment_starts[position]
        slot = bisect.bisect_right([entry[0] for entry in entries], offset) - 1
        start, index, end = entries[slot]
        return self._segment_prefix[index] + self._visible_in(position, start, offset)

    def all_atoms(self) -> List[Atom]:
        return [(self._ids[position], offset) for position in range(len(self._ids)) for offset in range(self._count[position])]

    def complete_order(self) -> List[Atom]:
        """Every atom, tombstones included, in the in-order traversal of the logical tree."""

        return [(self._ids[position], offset) for position, start, end in self._order() for offset in range(start, end)]

    def atom_sorted_order(self) -> List[Atom]:
        """Every atom sorted by `precedes`: the cross-check of the traversal."""

        def compare(first: Atom, second: Atom) -> int:
            if first == second:
                return 0
            return -1 if self.precedes(first, second) else 1

        return sorted(self.all_atoms(), key=functools.cmp_to_key(compare))

    def visible_text(self) -> str:
        return "".join(self._visible_slice(position, start, end) for position, start, end in self._order())

    # ---- anchors (SPEC-005 section 11) ----

    def capture_gap(self, index: int) -> Tuple[Any, Any]:
        """Take the complete-order successor of the preceding visible scalar, including tombstones."""
        left = START
        for position, start, end in self._order():
            for offset in range(start, end):
                atom = self._atom_id(position, offset)
                if index == 0:
                    return left, atom
                if self._is_visible(position, offset):
                    left = atom
                    index -= 1
        if index:
            raise OracleError("invalid range", "index exceeds the visible scalar count")
        return left, END

    def resolve_anchor(self, left: Any, right: Any, association: int) -> int:
        """The visible scalar index of a gap anchor."""

        self._order()
        if association == BEFORE_CONCURRENT:
            if left == START:
                return 0
            if left == END:
                raise OracleError("invalid anchor", "END cannot be a left origin")
            position, offset = self._locate(left)
            return self._rank(left) + (1 if self._is_visible(position, offset) else 0)
        if association == AFTER_CONCURRENT:
            if right == END:
                return self._total_visible
            if right == START:
                raise OracleError("invalid anchor", "START cannot be a right origin")
            return self._rank(right)
        raise OracleError("invalid anchor", f"association {association!r}")

    # ---- read access for the checks of the abstract cases (RM4.7 T3b) ----

    def deleted_text(self) -> str:
        """The scalars of the deleted atoms in the order of the complete traversal, tombstones included."""

        pieces: List[str] = []
        for position, start, end in self._order():
            for offset in range(start, end):
                if not self._is_visible(position, offset):
                    pieces.append(self._chars[position][offset])
        return "".join(pieces)

    def run_ids(self) -> List[OpId]:
        return list(self._ids)

    def run_text(self, run_id: Any) -> str:
        position = self._index.get((bytes(run_id[0]), int(run_id[1]), int(run_id[2])))
        if position is None:
            raise OracleError("unknown atom", f"no run {run_id!r}")
        return self._chars[position]

    def run_origins(self, run_id: Any) -> Tuple[Any, Any]:
        """The left and the right origin of a run."""

        position = self._index.get((bytes(run_id[0]), int(run_id[1]), int(run_id[2])))
        if position is None:
            raise OracleError("unknown atom", f"no run {run_id!r}")
        return self._lo[position], self._ro[position]

    def run_is_visible(self, run_id: Any) -> bool:
        """True when no atom of the run is deleted."""

        position = self._index.get((bytes(run_id[0]), int(run_id[1]), int(run_id[2])))
        if position is None:
            raise OracleError("unknown atom", f"no run {run_id!r}")
        return all(self._is_visible(position, offset) for offset in range(self._count[position]))

    # ---- inline atoms (SPEC-005 section 5.6) ----

    def inline_atoms(self) -> List[Tuple[OpId, Any, Any, Optional[int]]]:
        """For each `inlines` entry `(operation_id, kind, value)`: the visible scalar index of its atom, or
        None when the atom is deleted. A run with no entry is ordinary text, whatever its payload."""

        found: List[Tuple[OpId, Any, Any, Optional[int]]] = []
        for operation, kind, value in self._inlines:
            operation = (bytes(operation[0]), int(operation[1]), int(operation[2]))
            atom = (operation, 0)
            position, offset = self._locate(atom)
            index = self._rank(atom) if self._is_visible(position, offset) else None
            found.append((operation, kind, value, index))
        return found

    # ---- marks (SPEC-005 section 13 and ADR-0024 decision 4) ----

    def mark_keys(self) -> List[str]:
        return sorted({mark.key for mark in self._marks})

    def _resolve_span(self, mark: Mark) -> Tuple[int, int]:
        if mark.mode == FIXED:
            start_association, end_association = AFTER_CONCURRENT, BEFORE_CONCURRENT
        elif mark.mode == EXPANDING:
            start_association, end_association = BEFORE_CONCURRENT, AFTER_CONCURRENT
        elif mark.mode == EXPLICIT:
            if mark.start_association is None or mark.end_association is None:
                raise OracleError("invalid mark", "an Explicit span lacks an association")
            start_association, end_association = mark.start_association, mark.end_association
        else:
            raise OracleError("invalid mark", f"boundary mode {mark.mode!r}")
        start = self.resolve_anchor(mark.start[0], mark.start[1], start_association)
        end = self.resolve_anchor(mark.end[0], mark.end[1], end_association)
        if start > end and (mark.start[0], mark.start[1]) != (mark.end[0], mark.end[1]):
            raise OracleError("invalid range", "crossed endpoints anchored in different gaps")
        return start, end

    def mark_ranges(self, key: str) -> List[Tuple[int, int, Any]]:
        """The projected ranges of `key` as `(start, end, value)` in visible scalar indexes."""

        spans: List[Tuple[int, int, OpId, Any]] = []
        for mark in self._marks:
            if mark.key != key:
                continue
            start, end = self._resolve_span(mark)
            if start >= end:
                continue  # a collapsed or empty range covers no scalar
            spans.append((start, end, mark.operation, mark.value))
        boundaries = sorted({point for start, end, _, _ in spans for point in (start, end)})
        pieces: List[Tuple[int, int, Any]] = []
        for low, high in zip(boundaries, boundaries[1:]):
            covering = [span for span in spans if span[0] <= low and high <= span[1]]
            if not covering:
                continue
            if len(covering) > 1 and self._happens_before is None:
                raise OracleError("no happens-before", "overlapping spans need a causal relation")
            maximal = [
                span
                for span in covering
                if not any(other is not span and self._happens_before(span[2], other[2]) for other in covering)  # type: ignore[misc]
            ]
            if not maximal:
                raise OracleError("causal cycle", "no covering span is causally maximal")
            winner = max(maximal, key=lambda span: span[2])
            if winner[3] is CLEAR:
                continue
            pieces.append((low, high, winner[3]))
        merged: List[Tuple[int, int, Any]] = []
        for low, high, value in pieces:
            if merged and merged[-1][1] == low and self._value_key(merged[-1][2]) == self._value_key(value):
                merged[-1] = (merged[-1][0], high, merged[-1][2])
            else:
                merged.append((low, high, value))
        return merged

    # ---- projection in index units (SPEC-005 section 12) ----

    def projection_utf16(self) -> Dict[str, Any]:
        """The visible text, every mark key's ranges, and the position of every inline atom, in UTF-16
        code units. Marks are keyed by every key present in the text's marks, an empty list included."""

        text = self.visible_text()
        prefix = [0]
        for character in text:
            prefix.append(prefix[-1] + (2 if ord(character) > 0xFFFF else 1))
        marks = {key: [(prefix[start], prefix[end], value) for start, end, value in self.mark_ranges(key)] for key in self.mark_keys()}
        inlines = [(operation, kind, None if index is None else prefix[index]) for operation, kind, _, index in self.inline_atoms()]
        return {"visible_text": text, "marks": marks, "inline_atoms": inlines}


def derive_head_side(
    model: RText, run_id: Any, happens_before: Optional[Callable[[OpId, OpId], bool]] = None
) -> int:
    """SPEC-005 section 6.1 for the run `run_id` of `model` (see `RText.derive_head_side`)."""

    return model.derive_head_side(run_id, happens_before)


# ---------------------------------------------------------------------------
# The decoded canonical state of one text (SPEC-005 section 13.5)


_U32_MAX = 0xFFFF_FFFF
_U64_MAX = (1 << 64) - 1


def _expect_bytes(value: Any, what: str) -> bytes:
    if not isinstance(value, bytes):
        raise OracleError("malformed state", f"{what} must be bytes")
    return value


def _expect_bytes_len(value: Any, length: int, what: str) -> bytes:
    raw = _expect_bytes(value, what)
    if len(raw) != length:
        raise OracleError("malformed state", f"{what} must be {length} bytes")
    return raw


def _expect_u32(value: Any, what: str) -> int:
    if type(value) is not int or not 0 <= value <= _U32_MAX:
        raise OracleError("malformed state", f"{what} must be u32")
    return value


def _operation(value: Any) -> OpId:
    if not isinstance(value, (list, tuple)) or len(value) != 3:
        raise OracleError("malformed state", f"operation id {value!r}")
    actor = _expect_bytes_len(value[0], 16, "operation-id.actor")
    seq = value[1]
    if type(seq) is not int or not 1 <= seq <= _U64_MAX:
        raise OracleError("malformed state", f"operation-id.sequence {seq!r}")
    op_index = _expect_u32(value[2], "operation-id.index")
    return (actor, seq, op_index)


def _reference(value: Any) -> Any:
    """atom-ref = [0] (START) / [1] (END) / [2, [operation-id, scalar-offset]]."""

    if not isinstance(value, (list, tuple)) or not value or type(value[0]) is not int:
        raise OracleError("malformed state", f"atom reference {value!r}")
    if value[0] == 0 and len(value) == 1:
        return START
    if value[0] == 1 and len(value) == 1:
        return END
    if value[0] == 2 and len(value) == 2 and isinstance(value[1], (list, tuple)) and len(value[1]) == 2:
        return (_operation(value[1][0]), _expect_u32(value[1][1], "atom-ref.scalar_offset"))
    raise OracleError("malformed state", f"atom reference {value!r}")


def atom_reference(value: Any) -> Any:
    """A decoded atom reference of the wire grammar as `START`, `END`, or `(operation_id, scalar_offset)`."""

    return _reference(value)


def from_decoded(
    text: Any,
    happens_before: Optional[Callable[[OpId, OpId], bool]] = None,
    value_key: Optional[Callable[[Any], Any]] = None,
) -> RText:
    """Build the reference model of a decoded `snapshot-text` map (ADR-0025 columnar `actors`, `runs`,
    and `deletions`). `text.get(name)` reads a field; identifiers are byte strings and a mark value is
    `[0]` or `[1, value]`."""

    if not hasattr(text, "get"):
        raise OracleError("malformed state", "snapshot-text must be a map")
    text_id = _expect_bytes_len(text.get("text_id"), 16, "text_id")
    actors_raw = text.get("actors")
    if not isinstance(actors_raw, (list, tuple)):
        raise OracleError("malformed state", "actors must be a list")
    actors = [_expect_bytes_len(item, 16, "actors entry") for item in actors_raw]
    if any(a >= b for a, b in zip(actors, actors[1:])):
        raise OracleError("malformed state", "actors must be strictly ascending 16-byte identifiers")
    used_actors: set = set()

    runs_field = text.get("runs")
    if not isinstance(runs_field, (list, tuple)) or len(runs_field) != 3:
        raise OracleError("malformed state", "runs must be [count, meta, utf8]")
    run_count = _expect_u32(runs_field[0], "runs.count")
    meta_raw = _expect_bytes(runs_field[1], "runs.meta")
    utf8_raw = _expect_bytes(runs_field[2], "runs.utf8")

    def unpack_origin(tag: int, cursor: int) -> Tuple[Any, int]:
        if tag == 0:
            return START, cursor
        if tag == 1:
            return END, cursor
        if tag == 2:
            o_actor_idx, cursor = cbor.decode_uvarint(meta_raw, cursor, _U32_MAX)
            o_seq, cursor = cbor.decode_uvarint(meta_raw, cursor, _U64_MAX)
            o_op_idx, cursor = cbor.decode_uvarint(meta_raw, cursor, _U32_MAX)
            o_scalar, cursor = cbor.decode_uvarint(meta_raw, cursor, _U32_MAX)
            if o_actor_idx >= len(actors) or o_seq == 0:
                raise OracleError("malformed state", "origin actor or sequence out of bounds")
            used_actors.add(o_actor_idx)
            return ((actors[o_actor_idx], o_seq, o_op_idx), o_scalar), cursor
        raise OracleError("malformed state", f"origin tag {tag}")

    runs: List[Tuple[OpId, Any, Any, bytes, int, int]] = []
    try:
        offset = 0
        utf8_offset = 0
        for _ in range(run_count):
            actor_idx, offset = cbor.decode_uvarint(meta_raw, offset, _U32_MAX)
            actor_seq, offset = cbor.decode_uvarint(meta_raw, offset, _U64_MAX)
            op_index, offset = cbor.decode_uvarint(meta_raw, offset, _U32_MAX)
            if offset >= len(meta_raw):
                raise OracleError("malformed state", "unexpected end of runs.meta")
            flags = meta_raw[offset]
            offset += 1
            if (flags >> 5) != 0 or actor_idx >= len(actors) or actor_seq == 0:
                raise OracleError("malformed state", "invalid run flags or operation id")
            used_actors.add(actor_idx)
            head_side = flags & 0x01
            left_origin, offset = unpack_origin((flags >> 1) & 0x03, offset)
            right_origin, offset = unpack_origin((flags >> 3) & 0x03, offset)
            utf8_len, offset = cbor.decode_uvarint(meta_raw, offset, _U32_MAX)
            scalar_count, offset = cbor.decode_uvarint(meta_raw, offset, _U32_MAX)
            if utf8_offset + utf8_len > len(utf8_raw):
                raise OracleError("malformed state", "runs.utf8 truncated")
            chunk = utf8_raw[utf8_offset : utf8_offset + utf8_len]
            utf8_offset += utf8_len
            runs.append(((actors[actor_idx], actor_seq, op_index), left_origin, right_origin, chunk, scalar_count, head_side))
        if offset != len(meta_raw) or utf8_offset != len(utf8_raw):
            raise OracleError("malformed state", "trailing bytes in runs")
    except cbor.CborError as error:
        raise OracleError("malformed state", str(error)) from None

    dels_field = text.get("deletions")
    if not isinstance(dels_field, (list, tuple)) or len(dels_field) != 2:
        raise OracleError("malformed state", "deletions must be [count, intervals]")
    del_count = _expect_u32(dels_field[0], "deletions.count")
    intervals_raw = _expect_bytes(dels_field[1], "deletions.intervals")
    deletions: List[Tuple[OpId, int, int]] = []
    try:
        d_offset = 0
        for _ in range(del_count):
            d_actor_idx, d_offset = cbor.decode_uvarint(intervals_raw, d_offset, _U32_MAX)
            d_seq, d_offset = cbor.decode_uvarint(intervals_raw, d_offset, _U64_MAX)
            d_op_idx, d_offset = cbor.decode_uvarint(intervals_raw, d_offset, _U32_MAX)
            start_scalar, d_offset = cbor.decode_uvarint(intervals_raw, d_offset, _U32_MAX)
            del_scalars, d_offset = cbor.decode_uvarint(intervals_raw, d_offset, _U32_MAX)
            if d_actor_idx >= len(actors) or d_seq == 0:
                raise OracleError("malformed state", "deletion actor or sequence out of bounds")
            if del_scalars == 0 or start_scalar + del_scalars > _U32_MAX:
                raise OracleError("malformed state", "deletion interval out of bounds")
            used_actors.add(d_actor_idx)
            deletions.append(((actors[d_actor_idx], d_seq, d_op_idx), start_scalar, del_scalars))
        if d_offset != len(intervals_raw):
            raise OracleError("malformed state", "trailing bytes in deletions.intervals")
    except cbor.CborError as error:
        raise OracleError("malformed state", str(error)) from None
    if len(used_actors) != len(actors):
        raise OracleError("malformed state", "unreferenced actor in actors")

    marks_raw = text.get("marks")
    if not isinstance(marks_raw, (list, tuple)):
        raise OracleError("malformed state", "marks must be a list")
    marks: List[Mark] = []
    for entry in marks_raw:
        if not isinstance(entry, (list, tuple)) or len(entry) != 8:
            raise OracleError("malformed state", "mark must be an 8-element array")
        anchors = []
        for anchor in (entry[2], entry[3]):
            if not isinstance(anchor, (list, tuple)) or len(anchor) != 4:
                raise OracleError("malformed state", "mark anchor must be a 4-element array")
            if _expect_bytes_len(anchor[0], 16, "mark anchor text_id") != text_id:
                raise OracleError("malformed state", "a mark anchor names another text")
            assoc = anchor[3]
            if type(assoc) is not int or assoc not in (0, 1):
                raise OracleError("malformed state", "invalid mark anchor association")
            anchors.append((_reference(anchor[1]), _reference(anchor[2]), assoc))
        tagged = entry[4]
        if not isinstance(tagged, (list, tuple)) or not tagged or type(tagged[0]) is not int:
            raise OracleError("malformed state", f"mark value {tagged!r}")
        if tagged[0] == 0 and len(tagged) == 1:
            value: Any = CLEAR
        elif tagged[0] == 1 and len(tagged) == 2:
            value = tagged[1]
        else:
            raise OracleError("malformed state", f"mark value {tagged!r}")
        mode = entry[5]
        if type(mode) is not int or mode not in (0, 1, 2):
            raise OracleError("malformed state", f"mark boundary mode {mode!r}")
        if not isinstance(entry[1], str):
            raise OracleError("malformed state", "mark key must be str")
        explicit_start = None if entry[6] is None else _expect_u32(entry[6], "mark explicit_start")
        explicit_end = None if entry[7] is None else _expect_u32(entry[7], "mark explicit_end")
        marks.append(Mark(_operation(entry[0]), entry[1], anchors[0], anchors[1], value, mode, explicit_start, explicit_end))
    inlines_raw = text.get("inlines")
    if not isinstance(inlines_raw, (list, tuple)):
        raise OracleError("malformed state", "inlines must be a list")
    inlines: List[Tuple[OpId, str, Any]] = []
    for entry in inlines_raw:
        if not isinstance(entry, (list, tuple)) or len(entry) != 3 or not isinstance(entry[1], str):
            raise OracleError("malformed state", "inline entry must be [op_id, kind, value]")
        inlines.append((_operation(entry[0]), entry[1], entry[2]))
    return RText(runs, deletions, marks, inlines, happens_before, value_key)
