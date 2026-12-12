# ADR-0032. Collaborative presence across thin and embedded clients

Status: Accepted for 0.1.0-alpha.9

Date: 2026-12-11

## Decision

Readers can request the existing text-anchor-v1 operations using the opaque
query bytes of ReadRequest, the native read API and WASM. Register tags 14 and
15 in the host read grammar. They do not extend a frame array. In particular
these are **query** tags, unrelated to the ClientOpen and ServerOpen frame
tags. The two new views also work in the existing ReadBatch and as-of reads.
A missing or stale anchor resolves to null per entry. Syntax errors still fail
the request. This preserves the atomic read snapshot for the remaining peers.

Applications may opt into the versioned `arca9.presence` profile carried by
the opaque body of PresenceUpdate. The relay handles only the existing raw
session envelope, authorization, sequence, room routing and rate limits.
The host supplies display metadata. Position follows document identities.
Each renderer determines screen geometry. Session state lives outside all
durable components, hashes, logs, undo stacks and snapshots.

## Compatibility

The new profile and additive read tags require a matching implementation.
Deploy a supporting relay before enabling thin cursor sharing. Older readers
reject unsupported queries, and older raw presence consumers can ignore the
profile. Do not infer support solely from frame version 4 or native ABI 1.3.
No old read bytes change meaning. This decision keeps the frame, anchor,
native entry points, layouts and all durable formats unchanged under
[ADR-0012](./0012-contract-artifact-authority-and-independent-versioning.md).
The grammar is [wire-protocol.cddl](../schemas/wire-protocol.cddl) and the
behavior is specified in [SPEC-007](../specs/007-sync-protocol.md#presence).
