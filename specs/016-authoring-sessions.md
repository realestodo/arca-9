# SPEC-016: Durable Authoring Sessions

Status: Accepted
Depends on: SPEC-002, SPEC-006, SPEC-007, SPEC-009
Related ADRs: ADR-0014

## 1. Scope

This specification defines local authoring identity, actor-counter reservation,
the durable outbound retry journal, restart recovery, and durability reporting.
It does not change `ChangeBody`, `ChangeId`, replicated merge semantics, relay
acknowledgements, or provider history.

The central invariant is:

```text
one durable authoring session never emits two different changes at one actor clock
```

## 2. Immutable identity

An `AuthoringSessionId` is 16 opaque bytes and identifies one local durable
authoring journal. A session identity is the immutable tuple:

```text
(authoring_session_id, document_id, scope_id, actor_id)
```

Reopening an existing session identifier with a different document, scope, or
actor MUST fail. `AuthoringSessionId` is local identity and is not encoded in a
change body or sent as protocol `session_id`.

Only one writer may own a durable authoring store at a time. In-process memory
stores MUST serialize counter updates. Filesystem stores MUST hold an
exclusive process lock for their lifetime and atomically replace journal
files. A host that restores or clones storage MUST provision a new authoring
session and actor before authoring unless it can prove, after synchronization,
that the restored counter is current. An implementation that observes a
durable counter behind accepted runtime history MUST fail closed and require a
new actor; silently advancing the stale counter is forbidden.

## 3. Counter and outbox transaction

Actor sequence zero remains reserved. For the current `next_sequence = N`, a
local change follows this order:

1. Lower and validate commands against a private runtime candidate. This is a
   `local` prepared change and mutates neither the live runtime nor durable
   state.
2. In one durable journal transaction, verify that the counter is still `N`,
   persist the complete canonical change under sequence `N`, and advance the
   counter to `N + 1`.
3. Install the already validated candidate in the live runtime. The result is
   `locally-durable` and may be exposed immediately; it does not wait for a
   network acknowledgement.
4. On a relay durable acknowledgement, mark the matching outbox entry
   `remotely-durable`.

The counter and outbox bytes MUST NOT be persisted separately. A rejected
command MUST reserve no sequence. A competing stale writer MUST fail its
compare-and-swap without mutating its runtime.

A prepared change MUST be bound to the exact open session instance and its
recovery epoch. Passing it to another session, even with the same durable
identity and actor counter, MUST fail before reservation or live mutation.
Starting recovery invalidates previously prepared changes. A failed recovery
MUST leave the session unable to author until recovery succeeds.

The reference journal retains every reserved sequence until an explicit local
checkpoint proves it redundant. Remote durability alone is not proof that an
offline restart can reconstruct local state. Once the host has durably persisted
a local `Snapshot` covering a contiguous prefix of `remotely-durable` outbox
entries with matching `(actor_id, actor_sequence) -> ChangeId` entries (failing
closed with `RuntimeFork` on any mismatch), calling
`prune_through_local_snapshot(&snapshot)` advances `pruned_through` to the
highest contiguous covered `remotely-durable` sequence and removes that prefix
from the outbox.

## 4. Durability states

The observable states are:

- `local`: a validated private candidate; neither durable nor live;
- `locally-durable`: journaled and installed in the local runtime;
- `remotely-durable`: journaled, installed, and covered by a durable relay
  acknowledgement.

State transitions are monotonic:

```text
local -> locally-durable -> remotely-durable
```

No transition may be inferred from elapsed time, socket delivery, fan-out, or
an acknowledgement that does not name the exact `ChangeId`.

## 5. Restart recovery

Opening a session validates every retained outbox entry against its canonical
bytes, `ChangeId`, actor, document, scope, and sequence. For a journal with
pruned prefix watermark `pruned_through` (default `0`), retained entries cover
the contiguous range `(pruned_through + 1)..next_sequence` with
`pruned_through < next_sequence`; a gap or duplicate is corruption.

Before replaying retained entries, recovery verifies that the supplied runtime's
accepted `actor_max` for `actor_id` (`runtime_max`) is at least
`pruned_through`. If `runtime_max < pruned_through`, recovery MUST fail closed
with `StaleLocalCheckpoint { pruned_through, runtime_max }` so a stale local
snapshot cannot silently skip pruned changes.

Recovery compares each outbox actor clock with runtime history:

- the same `ChangeId` is already present: skip it idempotently;
- the actor clock is absent: apply the exact journaled canonical change;
- a different `ChangeId` is present: fail as an actor fork;
- the runtime counter is ahead of the durable counter: fail closed and require
  a new actor;
- a replay remains pending because a dependency is absent: fail recovery
  without authoring a later sequence.

Recovery succeeds only when runtime `next_sequence` equals the durable journal
counter.

The supplied runtime's admission configuration MUST admit every retained
change required for replay. Tightening limits below a previously journaled
change fails closed; recovery MUST NOT bypass those limits, prune the entry,
or rewrite its bytes. Reopen with a compatible configuration and the required
dependency history. Unrelated pending remote changes do not prevent recovery
when each retained journal entry has been accepted with its exact `ChangeId`.

## 6. Filesystem durability

The reference filesystem store keeps one append-segment journal per authoring
session in `<session>.cbor` (format version 2). The file is a sequence of
segments. Each segment is a big-endian u32 payload length, one canonical CBOR
payload, and a 32-byte SHA-256 digest over the domain
`collab-authoring/journal-segment/v1`, a zero byte, the length, and the payload.
The first segment is the header (session, document, scope, and actor identity).
Each later segment is either a reservation, which carries one outbox entry
(actor sequence, ChangeId, durability, and canonical change bytes), or a
remote-durability mark, which carries one ChangeId. A commit appends exactly one
segment, writes it with one call, and synchronizes the file once. A new journal
is created through a temporary file that is synchronized, renamed into place,
and followed by a synchronization of the containing directory. A leftover
temporary file is never treated as committed state.

Replay verifies the segments in order. An incomplete final segment, or a final
segment whose digest does not verify, is a torn tail: replay keeps the state
before it, and the file is truncated to that length. A digest failure before the
final segment, a non-contiguous actor sequence, a mark for an unknown or
already remotely durable entry, or an unknown segment kind fails closed as an
invalid journal. A segment length above 16 MiB is refused before its payload is
read. The whole-journal layout of format version 1 fails closed.

The store does not prune outbox entries on remote durability alone, because
section 5 forbids it. Explicit local-checkpoint pruning via
`prune_through_local_snapshot` records `pruned_through > 0` using additive
format-version-2 segment kind `3` (`[3, pruned_through]`; unpruned journals with
`pruned_through == 0` emit no kind-`3` segment and keep identical bytes) and
immediately rewrites `<session>.cbor` atomically via `write_file_atomically` so
pruned change bytes are reclaimed on disk. At replay, segment kind `3` requires
a valid forward watermark and rejects any retained entry in the pruned range
that is not `remotely-durable`. A remote mark changes only the durability of its entry. A remote mark
that names no retained entry is an invalid journal, both at replay and at
acknowledgement, and an acknowledgement rejects it before any write. At replay, a
mark for an entry that is already remotely durable is also an invalid journal. At
acknowledgement, such a mark is a no-op and writes nothing. The bytes of
superseded marks are reclaimed by compaction: when the superseded mark bytes
reach 64 KiB, the store rewrites the journal through the same temporary-file
procedure, with each entry's current durability, so the marks disappear.

Per-operation bounds. Let L be the canonical length of the change of the
operation and S the journal size in bytes. The bounds below hold for every
operation that does not compact; they do not depend on S except where stated.

- A commit (reservation) appends one segment of L plus a fixed framing and
  reservation header, performs exactly one synchronization of the file, and
  decodes exactly two canonical change records: one in the session's prepare
  step, which reads the change identity, and one in the store's reservation check,
  which validates the new entry only. It decodes, copies, and rewrites no other
  entry. The session applies the accepted reservation to its own copy without a
  decode.
- An acknowledgement (remote-durability mark) appends one segment of fixed size
  (framing plus one ChangeId), performs exactly one synchronization, and decodes
  exactly one canonical change record: the changed entry, which is validated
  before the mark is written. The store finds the entry through its ChangeId
  index, and an acknowledgement of an entry that is already remotely durable
  writes nothing.
- A compaction rewrites the file: it costs O(S) bytes, one atomic replacement with
  its synchronizations, and no change decode, because retained entries are
  re-encoded from memory. It occurs at most once per 64 KiB of superseded marks.

The size and value admission of a compacting mark is computed from the bytes that
the compaction writes, after the compaction decision. An appended operation is
admitted by the size of the file after its append. Neither check rereads the
file.

The decode and synchronization bounds are tested with a counted decode path and a
counted synchronization path: 1,000 commits, one synchronization each, no
compaction, and decodes that match the bounds above at every journal size.

Each commit admits the resulting file under the decoder admission profile before
it writes. The resulting file must fit the 64 MiB input ceiling, and the cumulative
CBOR value count of all segments must fit the profile's total-value budget. A
commit trusts the state cached by the store from its last load. A load replays the
file again, so recovery observes the durable bytes. A failed operation, whether it
is refused by validation or by an I/O error, drops the cached state, so the next
operation reloads the durable bytes; a refused operation writes nothing. If the
removal of the bytes of a failed append also fails, the error reports both
failures, and the next load truncates the torn tail.

The store MUST bound file reads before decoding and apply the same decoder
admission profile to newly encoded journals before touching the temporary or
committed file. This includes structural and payload budgets, not only the
64 MiB input ceiling. A journal-capacity rejection MUST preserve the last
recoverable journal and counter; it MUST NOT return a locally durable commit.
Retention does not authorize pruning when capacity is reached.

This journal format is private reference-implementation storage, not a wire or
cross-language compatibility artifact under ADR-0012.

The segment digest domain `collab-authoring/journal-segment/v1` is documented
in this section and is deliberately not registered in
`schemas/contract-versions.json`. That registry covers canonical and exchanged
artifacts, and the oracle requires every registered domain to be exercised by a
golden. The journal is private storage and no golden exercises it.

## 7. Conformance

Implementations MUST test at least:

- rejection before reservation leaves runtime and journal unchanged;
- crash after reservation but before live commit replays the exact change;
- crash after live commit but before return replays idempotently;
- restart preserves local and remote durability states;
- rejected commands do not consume a sequence;
- competing sessions cannot reserve one actor clock twice;
- a stale counter fails closed;
- immutable session identity mismatch fails;
- a torn filesystem temporary file is ignored;
- canonical journal decode/encode round-trips byte-identically;
- unrelated pending changes do not prevent successful journal replay;
- a replayed entry whose own dependency is missing still fails recovery;
- cross-session and pre-recovery prepared changes are rejected atomically;
- file read and write admission limits agree, and capacity rejection preserves
  the previously committed journal;
- tightened runtime admission fails replay without modifying durable bytes.

## R0 projection integration

Hash-returning authoring calls (`prepare`, `commit`) retain their explicit
candidate hash. The projection API uses the same reserve-and-install path
without computing a state hash.
Prepared projection candidates expose identity, outbound bytes and provisional
patches only; committed batches are returned after durable reservation and
installation. Candidate installation verifies the originating runtime instance,
revision, actor, configuration and transaction-handle state before reservation.

Opening/reopening finishes journal replay before publishing a fresh projection
stream at revision zero. In-place recovery retains its existing stream and
advances revisions for replayed mutations; missed batches require snapshot
resynchronization. Remote acknowledgements change durability, not projection
revision. See ADR-0015 for the local projection contract.

## Block Kernel integration

A session receives a Block Kernel runtime, the only document model (ADR-0021).
Its counter/outbox journal stores unchanged change-body-2 bytes; reservation,
ambiguous persistence recovery and per-open prepared-change binding follow
sections 3 and 5. The private runtime candidate must pass the kernel and D0
admission of the commit before reservation: the admission rules of each operation
and the incremental validation of the entries it touches (SPEC-006, transaction
atomicity mechanism). A reference, state-profile or resource rejection
returns no outbound result and changes no journal, actor sequence, installed
state or projection cursor. Recovery replays into the supplied runtime and
retains its pinned registry; a persisted snapshot carries its exact registry
and extension state.

## Sealed predecessor transition (`ADR-0026`)

Because session identity `(authoring_session_id, document_id, scope_id, actor_id)` is immutable, transitioning from a sealed predecessor scope to `(successor_document_id, successor_scope_id)` opens a new `AuthoringSession` with a fresh `AuthoringSessionId` and `ActorId` over the successor runtime. On the predecessor session, `unacknowledged_outbox_changes()` extracts the canonical `ChangeBody` v2 bytes of all retained `locally-durable` outbox entries in ascending `actor_sequence` order (excluding `remotely-durable` entries already acknowledged by the relay), and `plan_successor_reapplication(&sealed_snapshot, successor_document_id, successor_scope_id)` compiles them into a `SuccessorReapplyPlan` (skipping any `locally-durable` prefix that had already become durable in `sealed_snapshot` before acknowledgement arrived). Calling `apply_reapply_plan(&plan, metadata)` on the successor `AuthoringSession` commits each resulting transaction batch through the standard section 3 reserve-then-install journal path so crash recovery on the successor session replays the re-applied changes identically.
