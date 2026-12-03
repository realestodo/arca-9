# ADR-0005: Specialized Text Primitive

Status: Accepted

Amended in part by: ADR-0008 (RText v1 FugueMax runs), ADR-0010 (run-compressed physical index), ADR-0024 (inline void atoms, closed mark catalog, causal marks), and ADR-0025 (contended sibling placement and history-scale compaction).

## Decision

Implement text as a run-oriented replicated sequence with external marks and stable anchors, rather than as a generic character list.

## Consequences

The runtime carries dedicated text indexes and algorithms, but obtains better input performance and text-specific intent preservation.
