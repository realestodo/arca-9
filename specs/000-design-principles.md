# SPEC-000: Design Principles

Status: Accepted

## Principles

### 1. Local application precedes network acknowledgement

A valid local command MUST update the local replica immediately. Network latency MUST NOT be on the input path.

### 2. Collaboration semantics belong to the runtime

Storage and realtime providers MUST treat document changes as opaque bytes. Providers MUST NOT determine merge behavior.

### 3. Stable IDs, not mutable indexes

Durable operations MUST address entities and anchors by stable identity. Numeric indexes MAY be used by local projections and renderer APIs.

### 4. Text is specialized

Text MUST use a sequence representation optimized for contiguous runs, stable anchors, mark boundaries and native index conversion. It MUST NOT be represented solely as a generic replicated JSON list of characters.

### 5. Components have semantic commands

Components MUST expose commands such as `set_cell`, `move_record` or `set_axis`; editor code MUST NOT manipulate causal metadata directly.

### 6. Data and views are separate

Tables, charts, boards and calendars SHOULD reference a shared dataset rather than duplicating source data.

### 7. State classes are explicit

Every component field MUST be classified as one of:

- replicated durable;
- derived;
- user-scoped;
- ephemeral presence.

### 8. The wire format is versioned and deterministic

Frames, changes and snapshots MUST have explicit versions. Canonical hashing MUST be deterministic across bindings.

### 9. Unknown data survives

A client that cannot render a component or mark MUST preserve its state and retransmit it unchanged, subject to validation limits.

### 10. Correctness before cleverness

A feature is not complete until convergence, intention, anchor and crash-recovery tests exist.

## Acceptance criteria

- These principles are referenced by every normative spec.
- Any intentional violation requires an ADR.
