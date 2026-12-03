# ADR-0007: Change DAG with Actor Prefixes and Frontier Heads

Status: Accepted
Date: 2026-06-25

## Context

The runtime needs offline authoring, arbitrary delivery order, deterministic recovery, efficient missing-change discovery and provider-independent persistence.

A single server revision would simplify ordering but would place network latency and a central sequencer on the correctness path. A pure state vector is compact, but does not by itself retain graph heads needed to author exact causal dependencies and inspect branch structure.

## Decision

Use an immutable per-scope change DAG.

Each actor emits a contiguous sequence of changes. Each change directly references the author's current frontier plus its previous actor change. A logical version contains:

```text
actor_max: contiguous maximum sequence per actor
heads: causal frontier change IDs
```

Changes are content-addressed. Operations receive stable IDs derived from actor clock plus operation index.

## Consequences

- Local edits do not wait for a server revision.
- Changes can arrive duplicated and out of order.
- `actor_max` supports efficient synchronization.
- `heads` supports authoring and graph inspection.
- Actor counter persistence is a correctness requirement.
- Accidental actor forks require deterministic quarantine and rare scope rebuild.
- Future event-graph replay optimizations can reuse the same history.
