# SPEC-005: Text Engine

Status: Accepted for RText v1
Depends on: SPEC-002, SPEC-004
Related ADRs: ADR-0005, ADR-0008, ADR-0009, ADR-0024, ADR-0027

## 1. Scope and design choice

RText v1 is a specialized, run-compressed replicated text sequence. Its logical ordering is atom-based and semantically equivalent to the FugueMax list ordering; its physical representation MUST compress adjacent atoms into runs and indexed segments.

The v1 choice intentionally favors:

- an implementation that is practical during the MVP;
- stable identities for comments, marks and selections;
- offline and peer-to-peer merge;
- maximal non-interleaving semantics for concurrent insertions;
- a future migration path to event-graph replay optimizations without changing the public command API.

RText is not a generic JSON list and MUST NOT allocate one heap object per character.

## 2. Terminology

```text
TextId       stable identity of one RText value
Run          UTF-8 payload inserted by one InsertRun operation
Atom         one Unicode scalar value in the logical model
AtomId       stable identity of one atom inside a run
Gap          position between two logical atoms or sentinels
Origin       stable atom reference delimiting the insertion gap
Segment      physical contiguous slice of a run in an index tree
Tombstone    deleted atom retained logically for ordering or anchors
```

The term “character” is avoided in normative rules because users, Unicode and platform APIs use different units.

## 3. Identity model

Every insertion operation is identified by its `OperationId` from SPEC-002.

```text
RunId  = OperationId
AtomId = (run_id: OperationId, scalar_offset: u32)
```

`scalar_offset` is zero-based within the inserted UTF-8 payload after decoding it into Unicode scalar values.

An atom order tie is broken by the lexicographic tuple:

```text
(actor_id bytes, actor_sequence, operation_index, scalar_offset)
```

A text object is identified by a `TextId`, and no host chooses a `TextId`. A root
text has the `RootTextId` that the operation `RootTextCreate` derives (Section
5.5), and the text that a component owns has the `OwnedTextId` that its
`ComponentCreate` derives (ADR-0022 decision 2.1). A `TextId` that no accepted
creating operation produced names no text.

Two permanent hidden sentinels exist in every text object:

```text
START < every user atom < END
```

They have no UTF-8 payload and cannot be deleted.

## 4. Unicode rules

An `InsertRun` payload MUST:

- be non-empty;
- be valid UTF-8;
- preserve the submitted Unicode scalar sequence exactly;
- contain no ill-formed surrogate values;
- remain unnormalized by the runtime.

The runtime MUST NOT silently apply NFC, NFD, case folding or locale-dependent transformations. Such transformations are semantic editor commands and, if offered, produce normal delete/insert operations.

The logical atom model is based on Unicode scalar values. The physical run retains the original UTF-8 bytes plus an index from scalar boundaries to byte and UTF-16 lengths.

## 5. Replicated operations

### 5.1 InsertRun

```text
InsertRun {
  text_id: TextId
  left_origin: AtomRef
  right_origin: AtomRef
  utf8: bytes
}

AtomRef = START | END | AtomId
```

The operation ID is implicit from the containing change and operation index. The inserted run's atoms are `AtomId(op_id, 0..scalar_count-1)`.

Both origins MUST exist in the operation's causal prepare version. In that version, `left_origin` MUST occur before `right_origin`, and they MUST describe the gap selected by the authoring runtime according to Section 7.

A receiving runtime enforces the order of the origins: it refuses an `InsertRun`, with a structural error and before any change of state, whose left origin does not occur before its right origin in the complete order of the text (tombstones included), the origins being resolved through compaction redirects (Section 11.1). `START` therefore cannot be a right origin, `END` cannot be a left origin, and a run cannot name one atom as both. The verdict is the same on every replica and in every delivery order, because the relative order of two existing atoms never changes. A receiver does not check that the two origins are adjacent: the author chose the gap by Section 7, and an `InsertRun` whose origins are ordered but not adjacent is admitted and placed by the rules of Sections 6 and 8. A snapshot that holds a run whose left origin does not occur before its right origin is refused by the decoder in the same way.

### 5.2 DeleteAtoms

```text
DeleteAtoms {
  text_id: TextId
  intervals: sorted list<AtomInterval>
}

AtomInterval {
  run_id: RunId
  start_scalar: u32
  scalar_count: u32
}
```

Intervals are half-open, non-empty, non-overlapping and sorted by `RunId`, then `start_scalar`.

Deletion is idempotent. It changes atom visibility but never changes atom identity, origins or logical tree placement.

### 5.3 MarkSpan

```text
MarkSpan {
  text_id: TextId
  start: TextAnchor
  end: TextAnchor
  key: UTF-8 text
  value: CanonicalValue | Clear
  boundary_mode: Fixed | Expanding | Explicit
  explicit_start_association?: AnchorAssociation
  explicit_end_association?: AnchorAssociation
}
```

The mark span ID is the operation ID. Marks are external to raw text and never alter inserted UTF-8 bytes.

### 5.4 MergeBarrier

The generic `MergeBarrier` operation defined by SPEC-002 has no RText effect.

### 5.5 RootTextCreate and text creation

```text
RootTextCreate {}                      // operation 36, payload [] (ADR-0022 decision 2.3)

RootTextId = first 16 bytes of SHA-256(
  UTF8("collab-runtime/root-text-id/v1") || 0x00 || canonical_cbor(OperationId of the 36)
)
```

`RootTextCreate` creates one empty text object with the derived `RootTextId`. The
payload is the empty array and carries no identity. A creation whose derived
identity equals the identity of an existing text, root or owned, is structurally
invalid, and so is a payload that is not the empty array.

No operation creates a text by naming it. `InsertRun`, `DeleteAtoms`, `MarkSpan`
and the inline insertion of ADR-0024 (operations 32 to 35) require the creator of
their text, the `RootTextCreate` of a root text or the `ComponentCreate` that
owns the text, in the causal past of the operation or earlier in the same change
at a lower `operation_index` (ADR-0022 rule T3). A change whose declared
dependencies are not all accepted is pending, so a creator that has not arrived
is awaited through the dependency that names it. A ready change whose text has no
creator in its causal past is structurally invalid and rejects the whole change,
whether the creator is concurrent with the change, absent from the accepted
history, or at a higher `operation_index` of the same change. The verdict depends
on the causal past of the change only, so every replica gives the same verdict in
every delivery order, and a forged operation that names a predictable `TextId`
cannot make a replica create the text.
By rule O4, operation 80 (comment-create) follows the same rule for the texts of both anchors.
Operations 81 and 82 (ADR-0024 decision 5, rule K5) name a thread, not a text: they require the operation 80 of the thread in the causal past of the operation or earlier in the same change.

A root text is rich: no `text_policy` restricts its marks (operation 34) or its inline atoms
(operation 35), because it has no governing component (ADR-0022 rule T5). A local command that
names a text that no accepted operation created is refused with `InvalidRange` and creates
nothing; the host command `CreateRootText` is the way to create a root text.

### 5.6 InsertInline

```text
InsertInline {                           // operation 35 (ADR-0024 decision 1)
  text_id: TextId
  left_origin: AtomRef
  right_origin: AtomRef
  kind: "core.mention" | "core.date" | "core.inline-equation" | "core.footnote-reference"
  value: CanonicalValue
}
```

An inline atom is one scalar of a text, U+FFFC, that carries an immutable typed payload. The
operation creates exactly one atom. The rules are those of ADR-0024 decision 1:

- I1. The atom is a run of the single scalar U+FFFC under the operation ID, with the UTF-8 payload
  `EF BF BC` and a `scalar_count` of 1, placed as any run is. The canonical state records its
  identity, its kind, and its value in `inlines` (section 13.5).
- I2. Projection shows the atom as U+FFFC: one Unicode scalar and one UTF-16 code unit (section 12).
  Identity, not the character, decides whether a U+FFFC is an inline atom: a U+FFFC typed through
  `InsertRun` is ordinary text and has no `inlines` entry, wherever it sits.
- I3. The payload is immutable. Editing an inline element is a `DeleteAtoms` of its atom and an
  `InsertInline` of a new atom at the same gap in the same transaction. Re-applying an operation 35
  under an operation ID that already names an atom is a no-op when the kind and the value are equal,
  and structurally invalid when they differ or when the ID already names an ordinary run.
- I4. Inline atoms are invalid in a text whose owning field is `plain` (ADR-0022 decision 4), or in
  a `rich` owned text whose manifest `allowed_inlines` excludes the atom's `kind` (ADR-0027 Tier 1):
  the change is refused as structurally invalid, and a snapshot that holds one is refused. Per-document
  `scope_policy.text_policy_overrides` MAY further narrow `allowed_inlines` at local authoring and
  relay durability boundaries (ADR-0027 Tier 2) without rejecting replicated offline merges.
- I5. Each kind has a closed value schema, a map of text keys. `core.mention`: `ref` (1 to 512
  bytes) and an optional `label` (0 to 512 bytes). `core.date`: `value` (1 to 64 bytes).
  `core.inline-equation`: `tex` (0 to 16,384 bytes). `core.footnote-reference`: `identifier` (1 to
  64 bytes in the `ascii_token` format of ADR-0023 decision 4, printable ASCII from 0x21 to 0x7E).
  A map holds exactly the keys of its schema, none repeated, every required key present. The kind is
  a member of the closed set. A value outside its schema, and a kind outside the set, are refused
  with the one error class of the text catalogs (`InvalidRange`, the class of an invalid mark,
  section 13.2), whole change or whole snapshot, in every delivery order. Adding a kind requires an
  accepted ADR.
- I6. The origins follow the rules of section 5.1 and section 7, and the placement follows
  section 6.1. The creator of the text is in the causal past of the operation (section 5.5).
- I7. `DeleteAtoms` may delete an inline atom. The deletion is recorded in `deletions` like any
  scalar's, and `inlines` keeps the entry.
- I8. Marks may cover an inline atom (section 13): a mention is markable.
- I9. An atom that becomes visible or hidden is reported by `InlineChanged` (section 14).

## 6. Logical insertion tree

RText is specified as a logical tree whose in-order traversal produces the sequence. Implementations MAY use another representation if it produces identical observable behavior and canonical state.

Every user atom logically stores:

```text
LogicalAtom {
  id: AtomId
  left_origin: AtomRef
  right_origin: AtomRef
  parent: AtomRef
  side: Left | Right
  deleted: bool
}
```

For a multi-scalar run, only the first atom needs an explicit placement in a physical implementation. Remaining atoms form an implicit right-child chain in scalar order.

### 6.1 Placement of the first atom

Let `L` and `R` be the operation's left and right origins in its causal prepare version.

- If `L` has no ordinary right-side child in the prepare version, the first atom is a right child of `L`.
- Otherwise, the first atom is a left child of `R`.

The permanent terminal sentinel is ignored when testing whether `START` has an ordinary right-side child.

The authoring runtime computes `L` and `R`; a receiving runtime derives and validates `parent` and `side` from the causal prepare version. `parent` and `side` therefore do not need to be transmitted.

### 6.2 Placement of the remaining run

For scalar offset `k > 0`:

```text
parent(atom[k])       = atom[k - 1]
side(atom[k])         = Right
left_origin(atom[k])  = atom[k - 1]
right_origin(atom[k]) = R
```

This implicit chain is the reason a paste or batched typing run stays contiguous unless a later edit explicitly inserts inside it.

## 7. Resolving an editor position into origins

A host submits text commands using `TextAnchor`, not raw durable offsets. The runtime may also create an anchor from a snapshot index.

To prepare an insertion at a visible gap:

1. Find the visible atom immediately to the left, or `START`.
2. Starting after that atom in the complete logical traversal **including tombstones**, choose the first atom, or `END`, as `right_origin`.
3. Use the left atom as `left_origin`.
4. Emit `InsertRun` against the current causal version.

Including tombstones in origin selection prevents a deletion from destroying the structural location referenced by concurrent edits.

A host index is never encoded in a durable insertion operation.

## 8. FugueMax ordering

The visible sequence is obtained through an in-order traversal:

```text
traverse(left children)
visit node
traverse(right children)
```

Deleted atoms and sentinels are not emitted, but their descendants are traversed.

Sibling order is normative:

### 8.1 Left-side siblings

Left-side siblings are ordered by ascending `AtomId`.

### 8.2 Right-side siblings

For two right-side siblings `X` and `Y`:

1. compare their `right_origin` positions in the stable order of the causal past;
2. the sibling whose right origin occurs later is traversed first;
3. if right origins are equal, lower `AtomId` is traversed first.

Origins of an inserted atom are causally prior to that atom, so their relative order is already defined independently of the siblings being compared.

This reverse-right-origin rule is the distinction required for FugueMax-style maximal non-interleaving.

### 8.3 Required outcome

Concurrent runs inserted at the same logical gap MUST appear one after the other. Their internal scalar sequences MUST NOT be interleaved.

For example, concurrent inserts of `"Alice"` and `"Charlie"` into the same gap may converge to either:

```text
AliceCharlie
CharlieAlice
```

according to stable ID order, but never to a mixture of their letters.

An insertion that causally observes part of another run and explicitly targets a gap inside it MAY split that run's visible projection. That is an intentional later edit, not interleaving of concurrent intent.

## 9. Physical storage

The logical atom model is normative; the following run-compressed representation is required for performance.

A suggested physical index is a B-tree or rope of segments:

```text
RunRecord {
  run_id
  left_origin
  right_origin
  utf8_bytes
  scalar_index
}

Segment {
  run_id
  start_scalar
  scalar_count
  deletion_state
  cached_utf8_bytes
  cached_utf16_units
  cached_scalars
  cached_visible_atoms
}
```

Implementations MUST:

- store one payload per insertion run, not one string allocation per atom;
- split segments only at edit, deletion, mark or index boundaries;
- coalesce adjacent physical segments when their logical metadata permits;
- retain the atom-level logical identity implied by `(run_id, scalar_offset)`;
- cache subtree lengths for logarithmic index conversion.

A committed run is immutable. An editor MAY batch several local keystrokes into one uncommitted transaction, but it MUST NOT mutate the bytes of an already hashed change.

Contended placement (RM4.7 T4). An insertion whose head slot, the pair of its parent and its side (section 6.1), already holds another child MUST be placed in the index without recomputing the order of the whole text, and the order it produces MUST be the order of section 8. The new run has no descendants, so its block is exactly its run. The children of the slot are the run heads indexed at it and, for a right-side slot of a scalar that is not the last of its run, the implicit chain successor with the right origin of its run. The new head takes its place among them by section 8.1 (ascending `AtomId`) for the left side, and by section 8.2 for the right side, where the right origins are compared by their positions in the complete order of the text, tombstones included, `START` first and `END` last. The block then goes immediately before the first atom of the subtree of the next sibling, reached by following the first left child while there is one, or, when the new head is the last child of the slot, immediately after the last atom of the subtree of the previous sibling, reached by following the last right child while there is one, the chain successor included. A head that is the only child of its slot while the opposite side of a sentinel is occupied goes next to that side: after the last left child of `START` and before the first right child of `END`. The cost is one pass over the children of the slot, one position lookup, logarithmic in the number of segments, for each distinct right origin, the two descents, and one splice into the segment tree; it does not depend on the length of the text. The descent to the last atom of a subtree follows the implicit chain of a run in one jump, from a scalar to the next scalar of the same run that has a head on its right side (or to the last scalar of the run), so its cost depends on the nesting of the subtree and not on the length of the runs that it passes. The order of the whole text is rebuilt only for an insertion whose origins resolve through a compaction redirect (section 11.1) and for the decoding of a snapshot; the rebuild places every run again with the same placement as a live insertion (the head of a run indexed, then placed uncontended or contended as above, and the stored deletions applied last), in an order in which every run follows the runs that own its origins, so that a replica restored from a snapshot orders a text as a replica that applied the same runs live.

## 10. Deletion semantics

A public `DeleteRange` command resolves against the current local snapshot and lowers to `DeleteAtoms` over exactly the visible atoms observed in that range.

Therefore:

- a delete removes only atoms it names;
- a concurrent insertion the delete did not observe survives;
- overlapping deletes commute and are idempotent;
- deleting an atom does not delete descendants inserted relative to it;
- a causally later delete may remove an insertion if that insertion is visible in the command's prepare version and selected by the range.

### 10.1 Concurrent insertion inside a deleted range

Suppose one replica deletes visible atoms `B..C` while another concurrently inserts `X` between them. The delete does not contain `X`'s atom ID, so `X` survives. Its deleted origins remain in the logical tree and determine where `X` appears relative to surviving neighbors.

### 10.2 Boundary behavior

Anchor association affects which visible atoms a local command selects before lowering. Once emitted, `DeleteAtoms` contains exact atom intervals; remote delivery order cannot expand its target set.

### 10.3 Structural deletion

Deleting a component that owns an RText value is governed by the component's delete policy. A component tombstone MAY hide the whole text object, but it MUST NOT rewrite RText deletion history.

## 11. Durable anchors

A text anchor identifies a gap, not a mutable integer offset.

```text
TextAnchor {
  text_id: TextId
  left: AtomRef
  right: AtomRef
  association: BeforeConcurrent | AfterConcurrent
}
```

At anchor creation, `left` and `right` MUST be adjacent in the complete logical order including tombstones.

Resolution:

- `BeforeConcurrent` resolves immediately after `left`, before atoms later inserted into that gap;
- `AfterConcurrent` resolves immediately before `right`, after atoms later inserted into that gap.

An anchor remains resolvable when either adjacent atom is deleted because tombstones remain in the logical order.

Resolution states are:

```text
Resolved(index)
Collapsed(index)
Orphaned
TargetNotLoaded
Invalid
```

A collapsed range has both endpoints at the same visible position but remains a valid durable reference.

A range whose two endpoints were created in the same gap stays collapsed even when its endpoints later cross. Under `Fixed` boundaries (section 13.1) the start is `AfterConcurrent` and the end `BeforeConcurrent`, so text inserted into that gap resolves the start after it and the end before it. Such a range MUST resolve as `Collapsed(index)` at the end endpoint's position, and snapshot admission MUST accept it. Crossed endpoints anchored in different gaps cannot arise from ordered creation and MUST be rejected as an invalid range.

### 11.1 Compaction redirects

If tombstone metadata is compacted, the snapshot MUST retain an anchor redirect that maps every still-supported atom boundary to an equivalent surviving boundary. An anchor MAY become orphaned only after the documented retention promise expires or an explicit destructive purge occurs.

## 12. Public index units

The SDK MUST convert between anchors and:

- UTF-8 byte offsets;
- UTF-16 code-unit offsets;
- Unicode scalar offsets.

Conversions MUST reject offsets that split a UTF-8 sequence or UTF-16 surrogate pair.

An inline atom (section 5.6) is one Unicode scalar and one UTF-16 code unit, U+FFFC, and three UTF-8
bytes: every conversion counts it as any other scalar of that width.

Grapheme clusters, bidirectional layout, visual lines, font shaping and IME composition are renderer concerns. They MUST NOT influence replicated ordering.

The recommended native adapter unit is:

- UTF-16 for Cocoa, Android and many web editor APIs;
- UTF-8 bytes or Unicode scalars for lower-level hosts.

## 13. Marks

RText v1 supports inline marks through immutable span operations.

### 13.1 Boundary modes

A half-open range `[start, end)` maps modes as follows:

```text
Fixed:
  start = AfterConcurrent
  end   = BeforeConcurrent

Expanding:
  start = BeforeConcurrent
  end   = AfterConcurrent

Explicit:
  use the two encoded associations
```

This makes insertion behavior at both edges explicit and testable.

### 13.2 Cardinality in v1

The stable v1 mark policy is `Single` per key. Examples include bold, italic, code, link and foreground color.

For every visible scalar `s` and mark key `k`, let `S(s, k)` be the spans with key `k` that cover `s`; the identity of a span is its `OperationId`. The winner is chosen by the rule of ADR-0024 decision 4:

1. `M(s, k)` is the set of causally maximal spans in `S(s, k)`: a span `x` is in `M` if no span `y` in `S(s, k)` follows `x` (`x` happens-before `y`).
2. The winner is the member of `M(s, k)` with the greatest `OperationId`, compared by lexicographic bytes.
3. If the winner's value is `Clear`, `s` has no value for `k`; otherwise its value is the winner's value.

For every pair of spans this agrees with `CausalThenOperationId` of SPEC-002 section 13, but it is a choice over the whole set and never a fold, so it does not depend on the delivery order. In particular a `Clear` authored by a replica that had already received a `Set` wins even when its `OperationId` is smaller, and a `Clear` concurrent with a `Set` loses to it only when its `OperationId` is smaller. Happens-before is the relation of the accepted change graph, including the exact dependencies of compacted actor-clock entries in a snapshot (SPEC-002, "Exact compacted causality"). A span whose `OperationId` already exists with identical content is a no-op, and with different content it is structurally invalid.

The mark keys and the value schema of each key are the closed catalog of ADR-0024 decision 3 (section 18).
Owned texts may further restrict admitted formatting marks via manifest `allowed_marks` (ADR-0027 Tier 1;
forbidden on `plain`, which uniformly rejects all marks across command lowering, change materialization, and
snapshot admission while suggestions remain deferred) and per-document `scope_policy.text_policy_overrides`
at local authoring and relay boundaries (ADR-0027 Tier 2).

A later specification MAY add multi-valued marks, but a v1 component schema MUST NOT declare them as stable.

### 13.3 Empty selections

Changing formatting at a collapsed caret updates local typing attributes. It does not immediately emit an empty durable mark span. When text is inserted, the transaction emits the required span over the new run.

### 13.4 Canonical projection

The runtime emits maximal visible spans with identical winning mark sets. Span segmentation is derived state and MUST NOT be replicated.

A change reports `MarksChanged` only where a winner changes. For each mark that a change adds, the runtime resolves the range of the mark to UTF-16 code units, compares the winners of its key over that range before and after the change, and emits one `MarksChanged` over the smallest range where they differ; it emits nothing when they are equal. A `Clear` dominated by a concurrent greater `Set`, and a `Set` whose value equals the current winner, therefore emit no patch. The patches of one text and one change that touch or overlap are coalesced. When the visible text changes, the text patches are the report. When the visible string is unchanged but the atoms that show it are not (for example, a character is deleted and typed again), the marks that already existed may have moved, and every key is compared over the whole text.

### 13.5 Canonical state representation

Canonical RText state is run-compressed (ADR-0010). The hashed canonical state of
a text object is:

- `runs`: per insertion run, `[run_id, left_origin, right_origin, utf8,
  scalar_count, head_side]`, ordered by `run_id`. `head_side` is the FugueMax
  side of the run's first atom; the head parent is `right_origin` when
  `head_side` is `Left` and `left_origin` when it is `Right`. Non-head atoms form
  a right-child chain and carry no per-atom record.
- `deletions`: tombstoned scalars as coalesced `[run_id, start_scalar, count]`
  intervals, ordered by `(run_id, start_scalar)`.
- `marks`: external mark spans, ordered by encoded bytes.
- `inlines`: the inline atoms (section 5.6), `[operation_id, inline_kind, value]` each, ordered by
  `operation_id` with every `operation_id` unique. The entry of an atom names a run whose payload is
  exactly U+FFFC (`EF BF BC`) with a `scalar_count` of 1, and a run with that payload and no entry is
  ordinary text. The `inline_kind` is a member of the closed set and the `value` validates against
  its schema (rule I5). Every `operation_id` is covered by the accepted actor clock, and a text whose
  owning field is `plain` has no entry. A deleted atom keeps its entry (rule I7). The key is
  required: a text without `inlines` is not a canonical text.

The per-atom logical model is reconstructed deterministically on decode. State
MUST NOT serialize one record per scalar; canonical state is therefore
`O(runs + deletion intervals)`, not `O(atoms)`. This bounds canonical bytes,
snapshot size, and `KernelStateHash` cost by insertion count rather than
character count.

## 14. Renderer patches

A text change emits patches in the host's requested index unit. Examples:

```text
TextInserted(text_id, index, text)
TextDeleted(text_id, range)
MarksChanged(text_id, range)
InlineChanged(text_id, range)
AnchorResolutionChanged(anchor_id, old, new)
```

`InlineChanged` (kind 4) is emitted when an inline atom becomes visible or hidden (rule I9). Its
`range` is the UTF-16 position of the atom, with a length of 1. An atom that becomes visible (an
insertion) reports the ordinary `TextInserted` of its U+FFFC and then `InlineChanged` at the same
position. An atom that becomes hidden (a deletion or an undo) reports `InlineChanged` at the position
before the removal and then the ordinary `TextDeleted`; the atoms inside one deleted range are
reported in ascending position, all before the `TextDeleted` that removes them. A typed U+FFFC is
ordinary text and reports no `InlineChanged`. The local command, a remote change, and the
materialized diff of a rebuild report the same list for the same change; the silent and batch paths
report no patch.

Patches are computed from the pre- and post-transaction projections. They are not durable operations and need not be identical for different delivery orders, provided applying them yields the correct local snapshot.

A remote run that lands as one contiguous visible range SHOULD emit one insertion patch rather than one patch per scalar.

## 15. Split and merge boundary

RText v1 does not define movement of existing atoms between different `TextId` values.

For the hackathon MVP:

- paragraph and heading components each own one `TextId`;
- creation, deletion and ordering of text components are replicated;
- block split/merge may be implemented as provisional component commands, but their cross-container anchor semantics are not part of the frozen wire contract;
- golden vectors MUST not claim full split/merge convergence until a dedicated text-lineage or range-relocation specification is accepted.

This is an intentional correctness boundary, not permission to silently invalidate comments. A provisional split command MUST either migrate affected comments explicitly in the same transaction or report that the operation is unsupported for anchored ranges.

## 16. Undo

Undo of insertion emits `DeleteAtoms` targeting the atoms created by the local transaction.

Undo of a change never removes a text: `RootTextCreate` has no inverse, so undoing a change that holds one keeps the text, and only the operations that wrote it are undone by their own entries.

Undo of deletion emits a visibility-restoration operation only if the runtime retains the required tombstone and authorization metadata. The exact restoration operation will be frozen with selective undo; until then, v1 MAY implement deletion undo as a local transaction before durable sync, or mark durable restore as experimental.

Undo MUST NOT delete or overwrite concurrent remote atoms.

## 17. Complexity targets

For a visible text object of `n` physical segments:

```text
visible index -> anchor       O(log n)
anchor -> visible index       O(log n) expected, bounded index lookup
local insert                  O(log n + inserted bytes)
interval delete               O(log n + touched segments)
remote contiguous run patch   proportional to affected visible ranges
```

Initial performance gates on a modern laptop:

- local insertion p50 under 2 ms in a 100k-scalar text object;
- local insertion p99 under 8 ms without snapshotting on the input path;
- opening from snapshot without replaying compacted historical changes;
- no full-string copy for a normal insertion or deletion;
- no renderer patch per scalar for a multi-scalar run.

Benchmarks MUST report document size, visible scalar count, tombstone ratio, run count and concurrency shape.

## 18. Validation limits

The limits below are normative (ADR-0024 decision 3, rule M1) and are enforced when a change is admitted, locally and from a peer; a change that exceeds one is refused whole.

```text
maximum UTF-8 bytes per InsertRun       256 KiB
maximum scalars per InsertRun           256 Ki  (implied: a scalar takes at least one byte)
maximum intervals per DeleteAtoms       4096
maximum mark key bytes                  128
maximum canonical mark value bytes      16 KiB  (the canonical CBOR encoding of the Set value)
maximum unresolved origins per scope    bounded by pending-change limits
```

The key of a mark is one of the closed catalog of ADR-0024 decision 3: the flag keys `core.bold`, `core.italic`, `core.underline`, `core.strikethrough`, `core.code`, `core.subscript`, `core.superscript`, `core.highlight`, and `core.kbd` (the Set value is `true`); `core.color` and `core.background-color` (text of 1 to 64 printable ASCII bytes), `core.font-size` (1 to 32), and `core.font-family` (1 to 256); `core.link` (a map with `url`, text of 1 to 2048 bytes, and optionally `target`, text of 1 to 64 bytes); and the two suggestion families `core.suggestion:<32 hex>` and `core.suggestion-format:<32 hex>`, which are recognized and refused: ADR-0024 decision 6 (suggestions) is deferred beyond the first release. A `Clear` is valid for every key of the catalog. A key or value outside the catalog, and a snapshot that holds one, are refused with one error class (the invalid range class of the change admission and of the text decoder).

Origins outside the causal prepare version, invalid UTF-8, out-of-range scalar intervals, malformed anchors and a text operation whose text creator is not in its causal past (Section 5.5) MUST reject the whole containing change.

## 19. Required conformance vectors

The following cases are release-blocking:

1. two concurrent multi-scalar runs at one gap;
2. three concurrent runs delivered in every permutation;
3. forward typing and backward typing traces;
4. insert concurrent with delete at left boundary;
5. insert concurrent with delete inside selected range;
6. duplicate InsertRun and DeleteAtoms delivery;
7. insertion relative to a tombstoned origin;
8. `BeforeConcurrent` versus `AfterConcurrent` anchor behavior;
9. fixed versus expanding mark boundaries;
10. overlapping mark and clear spans;
11. UTF-8, UTF-16 and scalar conversion around emoji and combining marks;
12. snapshot round-trip preserving atom IDs, ordering and anchor resolution;
13. physical run splitting/coalescing leaving canonical state unchanged;
14. every replica delivery permutation producing the same visible text and state hash;
15. root text creation: a text operation before the creator is refused, a forged operation on a predicted `TextId` is refused identically on every replica in every delivery order, and the legitimate creator is accepted on every replica.

Abstract seed cases live in `tests/conformance/vectors/text-v1-cases.json`. Binary golden vectors are generated after the codec implementation lands.

## 20. Rationale and references

FugueMax contributes the maximal non-interleaving ordering used as RText's logical semantics. Peritext motivates external formatting spans attached to stable sequence positions. Eg-walker informs the separation between a durable event graph and temporary merge/index structures and remains a candidate for a future storage/replay optimization.

Primary references are listed in `REFERENCES.md`.
