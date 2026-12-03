# ADR-0015: Versioned Projections and Explicit Authoring Policy

Status: Accepted
Date: 2026-09-20
Owners: R0 pre-connector hardening slice

## Decision

The runtime provides a typed in-process projection surface and a canonical CBOR
boundary representation (`projection-patch-batch` v1, `wire-protocol.cddl#projection-patch-batch`)
in addition to the existing attested and deferred Rust APIs. It does not add a
network replication frame: projection cursors and batches are local to one
runtime handle and its attached renderer.

### Projection lifetime and sequence

`ProjectionRevision` is a checked u64. A `ProjectionCursor` couples it to a
16-byte non-zero runtime-instance identity (`ProjectionInstance`; `[0u8; 16]` is
reserved and rejected on boundary decode so zero-initialized host structs never
match a live stream). New/restored runtimes and public clones mint distinct
non-zero 16-byte identities and start their public revision at zero. A private prepared candidate may be installed only back
into its unchanged originating runtime; installation preserves that runtime's
projection identity. No cursor is durable or portable between runtime handles.
Restoration entry points finish a fresh projection stream at revision zero
only after A0 journal or relay tail replay; replay page size cannot affect the
first exposed revision. In-place recovery on an already published handle keeps
its instance and advances normally, allowing consumers to detect missed batches.

A committed mutation advances the public revision exactly once, including
pending/quarantine changes with an empty visible patch list. A pure duplicate
and any rejected operation leave it unchanged. A committed silent relay batch
advances once; internal history compaction invalidates internal caches but does
not advance the projection. Counter exhaustion fails before mutation, never
wraps. Local actor reservation also fails with ActorSequenceExhausted when
its next counter would be unrepresentable; existing final-clock remote history
remains readable without resetting the actor to zero. Internal transaction/cache revision and public projection revision are
separate counters. Transaction execution and private preparation emit previews, not committed
batches. Prepared candidates expose no applyable batch or live attestation;
legacy prepared hashes are explicitly hashes of private candidate state.

`PatchBatchV1` contains batch version 1, patch format version 1, instance identity,
base revision, resulting revision, ordered UTF-16 patches and typed diagnostics.
A no-change result has equal revisions and no patches; diagnostics may describe
current pending/quarantined state. A mutation batch has revision = base + 1,
never a wider interval. A consumer accepts only
contiguous batches from its current instance, ignores well-shaped old batches whose resulting revision is at or below its
current revision (without claiming byte-verified duplicate identity),
and rejects gaps, overlaps, invalid shapes and unsupported versions with
`ResyncRequired`. It replaces its projection and cursor from `ProjectionSnapshot`
to recover. It never guesses missing patches. Snapshots wrap the existing
immutable canonical Snapshot without changing its blob.

### Semantic commands

The projection command surface requires a matching instance/revision cursor
for every indexed Command. Anchored insertion, deletion, set/clear mark and
comment commands resolve their anchors against the current transaction view,
so concurrent edits can move content without rebasing stale numeric indexes.
Unknown, invalid, cross-text or reversed anchors/ranges fail without mutation.
Existing immediate Rust Command APIs remain low-level semantic primitives;
new connectors consume the checked projection surface.

ClearMark lowers to the existing TextMarkSpan/Clear primitive. Its boundary
modes and UTF-16 MarksChanged patches match SetMark. Empty mark ranges remain
invalid durable operations. Unknown/stale transaction handles, stale projection
cursors and revision exhaustion use dedicated CollabError codes. Diagnostics
identify pending input or quarantined forks using typed payloads rather than
parsing Display strings.

### Identity, undo and hash

New transaction IDs are the first 16 bytes of SHA-256 over
`ASCII("collab-runtime/transaction-id/v1") || 0x00 || ActorId[16] || sequence_be[8]`.
The ID remains opaque bytes(16). No previously accepted change is rewritten.
The supporting transaction-id profile governs this producer policy, not a
new ChangeBody grammar or ChangeId hash domain.

New authoring stores undo intent in metadata extension key 255 as canonical
map `{ "arcanine.undo": [1, boolean] }`. Historical absence retains insertion-only
eligibility. Unknown extension fields are preserved when reading; malformed or
unsupported reserved undo metadata disables undo with a typed reason rather
than invalidating replicated content. Explicit false prevents undo. Effective
capability also checks retained history, supported insertion-only operations
and still-visible inserted atoms. Compacted/unknown, unsupported and no-effect
targets report distinct reasons and produce no change.

The projection surface does not compute KernelStateHash by default.
`attest_state` atomically samples an explicit epoch-tagged attestation bound
to its ProjectionCursor. Existing methods
that promise a hash continue computing it over the same implementation. A0
supports projection preparation/commit through its existing atomic reservation
and exact-replay path; legacy authoring results retain their promised hash.

## Compatibility and verification

Register `projection-patch-batch@1` (`wire-protocol.cddl#projection-patch-batch`)
and `transaction-id-profile@1` in `supporting_profiles`, and promote
`patch-list@1` (`wire-protocol.cddl#patch-list`) and standalone `text-anchor@1`
in `schemas/contract-versions.json`. Diagnostic entries encode as
`[0, count]` (`PendingDependencies`), `[1, actor-id, canonical, quarantined]`
(`ActorFork`), and `[2, [+ change-id]]` (`Quarantined`, non-empty and strictly
ascending). New authored bytes and resulting hashes may differ because
identity/metadata include previously omitted information; historical goldens are
not regenerated.

Verify duplicate/gap/reorder/resync, empty and silent transitions, exhaustion
atomicity, indexed rejection, moving anchors, ClearMark boundaries/concurrency,
transaction-prefix collisions, legacy/disabled/compacted/no-effect undo,
explicit-only hashing and A0 restart/ambiguous-write behavior. Heavy validation
and performance remain separately gated; local implementation is not shipment.
