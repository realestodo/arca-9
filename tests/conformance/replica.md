# Replica Conformance Suite

## Fundamental invariant

For any valid accepted set of changes and any delivery permutation:

```text
canonical_hash(replica_1) == canonical_hash(replica_n)
```

Visible text equality alone is insufficient; tombstones, conflicts, redirects and versions that affect future behavior are part of canonical state.

## Mandatory v1 scenarios

- two and three concurrent multi-scalar runs at one cursor;
- insert against an unobserved delete;
- insertion relative to a tombstoned origin;
- overlapping fixed and expanding marks;
- before/after-concurrent anchor association;
- Unicode, UTF-8 and UTF-16 position conversion;
- duplicate and reordered change delivery;
- child change arriving before parent;
- actor sequence gap;
- actor fork under opposite arrival orders;
- transaction validation failure with no partial mutation;
- snapshot plus tail equivalent to full replay;
- physical run coalescing preserving canonical state;
- unknown component round-trip preservation.

## Mandatory once component algorithms are accepted

- concurrent component moves;
- cycle-producing component moves;
- cell updates under field-specific policies;
- table and chart references to one dataset;
- comment anchors after deletion and restoration;
- selective undo after remote edits.

## Explicitly deferred

Cross-container paragraph split/merge is not a v1 replica-conformance requirement until its own normative specification is accepted.
