# ADR-0010: Run-Compressed Canonical RText State

Status: Accepted
Superseded in part by: ADR-0024 (decisions 1, 3, and 4: canonical RText state adds the `inlines` list for inline void atoms, mark keys and values are governed by the closed mark catalog and limits, and single-per-key mark resolution uses the causal antichain winner instead of greatest OperationId).

Date: 2026-06-28

## Context

`KernelStateHash` is defined as SHA-256 over the canonical state bytes
(SPEC-002), and the M1 result contract returns that hash on every commit and
apply (SPEC-006). The original `RTextState` canonical encoding emitted one CBOR
record per scalar atom (`atom_id, left_origin, right_origin, parent, side,
scalar, deleted`) in addition to the insertion-run table.

That makes the canonical state `O(total atoms incl. tombstones)`. Because the
hash must process every canonical byte, the per-operation hash cost is `O(N)` and
the total cost of an N-edit session is `O(N^2)`, independent of any in-memory
optimization. ADR-0008 already established that RText is *physically* a
run-compressed FugueMax model; the per-atom canonical expansion was an
implementation choice, not a semantic requirement, and it set a hard floor on
hash-inclusive commit/apply latency.

The binary wire format is not publicly frozen yet. No committed golden vector
contains populated RText canonical state (the only snapshot golden is the empty
kernel, and the change/change-set goldens hash `ChangeBody`/id sets, not
materialized text). Conformance text vectors assert `visible_text`, not canonical
hashes. So the canonical RText representation can still change without breaking
existing fixtures.

## Decision

Canonical `RText` state is encoded run-compressed. The per-atom array is removed.
The canonical text object contains:

- `text_id`.
- `runs`: for each insertion run, `[run_id, left_origin, right_origin, utf8,
  scalar_count, head_side]`, ordered by `run_id`.
- `deletions`: tombstoned scalars as coalesced intervals `[run_id, start_scalar,
  count]`, ordered by `(run_id, start_scalar)`.
- `marks`: unchanged, ordered by encoded bytes.

`head_side` is the FugueMax side (`0 = Left`, `1 = Right`) of the run's first
atom. The first atom's parent is derived from it: `side == Left` implies the
parent is the run's `right_origin`; `side == Right` implies the parent is the
run's `left_origin`. This matches `apply_insert_run` placement exactly. The
remaining atoms of a run form a trivial right-child chain (`parent =
previous atom, side = Right`), so they need no per-atom record. `head_side`
cannot be re-derived from origins alone (it depends on the concurrent state at
insertion time), so it must be stored; everything else about an atom is
reconstructible.

Decoding reconstructs the full per-atom logical model deterministically: for each
run, atom 0 from `(left_origin, right_origin, head_side)` and atoms `1..n` as the
right-child chain, then deletions are applied, then the child index and visible
summary are rebuilt. FugueMax visible order remains derived on demand and is not
stored.

This changes `KernelStateHash` for any document that contains text. The snapshot
`format_version` stays `1` (pre-freeze; empty documents are byte-unchanged, so
the empty-kernel golden is unaffected). The in-memory physical model is
unchanged by this ADR; only the canonical serialization changes. The deeper
run-compressed *physical* index (Slice E) remains separate future work.

## Rationale

Run count is bounded by the number of insertions, not characters, so canonical
state, snapshot bytes, CBOR encoding, and the SHA-256 input all drop from
`O(atoms)` to `O(runs + deletion intervals)`. For append/typing workloads this is
a large constant-and-asymptotic reduction in hash-inclusive commit/apply cost and
snapshot size, while preserving identical visible text, anchors, marks, merge
behavior, and the exact-observed-deletion semantics of ADR-0008.

## Consequences

- `KernelStateHash` and canonical snapshot bytes change for text-bearing
  documents. Recorded absolute hashes in prior briefs are superseded; no
  committed test fixture asserts a text-bearing canonical hash, so none break.
- Decoding must rebuild atoms from runs; the round-trip and a reference-vs-decoded
  differential must prove `decode(encode(state))` yields identical atoms, runs,
  marks, visible text, and anchors.
- New populated golden vectors (the CB-1 gap) must be authored against this
  representation and consumed by FFI and WASM.
- Concurrent-insert ordering and exact deletion are unchanged; only the
  serialization is more compact.
- When the wire format is frozen for public release, this representation is the
  v1 canonical RText state.

## Reference

- ADR-0008: RText v1 run-compressed FugueMax semantics.
- ADR-0009: deterministic CBOR and SHA-256 domain separation.
- SPEC-002 (canonical state), SPEC-005 (text engine), SPEC-011 (snapshots).
