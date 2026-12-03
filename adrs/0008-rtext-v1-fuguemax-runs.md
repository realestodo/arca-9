# ADR-0008: RText v1 Uses Run-Compressed FugueMax Semantics

Status: Accepted
Date: 2026-06-25

## Context

The first runtime must preserve stable text identities, work offline, avoid interleaving concurrent words and support comments and rich-text spans. It must also be implementable during the MVP without importing a collaboration framework.

Possible directions included a central OT sequencer, a generic character-list CRDT, a new unproven run algorithm and an event-graph walker implementation.

## Decision

RText v1 uses atom-level ordering semantically equivalent to FugueMax, while physically storing immutable UTF-8 insertion runs and indexed segments.

- Item identity is `(OperationId, scalar_offset)`.
- Insertions carry stable left and right origins.
- Deletes name exact observed atom intervals.
- Marks are external immutable spans over durable anchors.
- The runtime owns the implementation and conformance vectors.

Eg-walker-style temporary merge state remains a future optimization, not the v1 algorithm.

## Rationale

FugueMax supplies a precise maximal non-interleaving target. Run compression avoids one allocation per scalar. Stable atom identities make comments, marks and selection mapping tractable.

## Consequences

- The logical model is more detailed than the physical representation.
- Tombstone or redirect metadata is required for anchors.
- The implementation needs a carefully indexed origin tree.
- Cross-container split/merge semantics remain outside frozen RText v1.
- A later engine may change its internal replay strategy only if it preserves the same public operations or provides an explicit migration.
