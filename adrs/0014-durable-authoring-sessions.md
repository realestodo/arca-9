# ADR-0014: Adopt Durable Authoring Sessions and Atomic Outboxes

Status: Accepted
Date: 2026-08-02
Owners: A0 pre-connector hardening slice

## Context

`DocumentRuntime` previously held `next_sequence` only in memory. A restart,
restored backup, or second writer could therefore reuse an actor clock even
though the replicated model requires a contiguous, non-reused actor stream.
The sync protocol also allowed a client to discard bytes after a local outbox
write, but no reference outbox or durable state transition existed.

Persisting only the counter is insufficient: a crash after incrementing it and
before committing a change creates an unrecoverable gap. Persisting only the
change is also insufficient: a competing writer can reuse the same sequence.
The counter reservation and exact canonical change must be one atomic record.

## Decision

Adopt SPEC-016 and add a dedicated `collab-authoring` orchestration crate. The
core `collab-runtime` remains provider-independent and unaware of filesystem or
network durability.

The crate introduces:

- fixed-width `AuthoringSessionId` local identity;
- immutable session identity over session, document, scope, and actor;
- `AuthoringStore` with compare-and-swap reservation plus outbox enqueue;
- in-memory and atomically replaced filesystem journals;
- explicit `local`, `locally-durable`, and `remotely-durable` states;
- restart replay that is exact, idempotent, and fork-detecting; and
- deterministic crash injection before reservation, after reservation, and
  after live commit.

Command lowering runs first against a cloned candidate runtime. The candidate
is not installed until the store atomically persists both the next counter and
the complete canonical outbound change. This intentionally spends one runtime
clone on the authoring boundary: A0 is a safety slice, and changing transaction
or patch semantics to avoid the clone belongs to later measured work.

The filesystem store holds an exclusive advisory process lock. Journal updates
use write, file sync, rename, and directory sync. A canonical CBOR journal is
versioned for reference-store recovery but remains outside ADR-0012's public
artifact registry.

Correctness clarification (20-09-2026): a prepared candidate is bound to one
open session instance and recovery epoch, so it cannot replace a different
session's runtime. Filesystem read and write admission share the same bounded
decoder profile; capacity rejection preserves the previous journal. Recovery
checks the accepted identity of each journaled entry independently of other
actors' pending work and respects the supplied runtime's admission limits.
Reopening requires a compatible runtime configuration and dependency history;
recovery never bypasses a tightened limit or discards a durable entry.

## Backup and clone rule

No purely local byte format can distinguish an offline storage clone from its
source. Therefore the host contract is explicit: restoring or cloning storage
retires the copied authoring session and actor unless a synchronized runtime
proves the durable counter current. The reference runtime detects a counter
behind accepted actor history and fails closed; it never guesses or advances a
stale counter. Platform connectors must provision the fresh identities.

## Rejected alternatives

### Increment the counter after local commit

Rejected because a crash between commit and increment reuses the actor clock.

### Persist the counter before commit without the change bytes

Rejected because a crash creates a permanent actor-sequence gap.

### Reconstruct the missing change from commands after restart

Rejected because runtime state or command lowering may have changed; only the
original canonical bytes preserve `ChangeId` identity.

### Delete outbox entries on remote acknowledgement

Rejected for A0 because remote durability does not prove that an offline local
restart has a checkpoint containing the change.

### Put authoring persistence inside `collab-runtime`

Rejected because the runtime owns collaboration semantics, while durable
identity records and bytes belong to a narrow orchestration/storage boundary.

## Consequences

- A successfully returned local commit is already locally durable.
- Local semantic work never waits for remote acknowledgement.
- A crash at either side of live installation recovers the same canonical
  change without a sequence gap.
- Competing writers fail by counter compare-and-swap before mutating their live
  runtime.
- Outbox retention has no pruning policy until a checkpoint contract is
  accepted. The filesystem store rejects further writes when its admission
  capacity is reached, while preserving existing recoverable state.
- Connector work must create and retain authoring-session identity rather than
  constructing a bare mutable runtime for persistent authoring.

## Verification

The `collab-authoring` suite covers all SPEC-016 crash and restart cases with
both memory and filesystem evidence. Repository release gates remain required
before A0 advances to `tested`; performance benchmarks are not part of A0.
