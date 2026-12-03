# ADR-0003: Separate Structured Data from Views

Status: Accepted

Amended in part by: ADR-0021 (single current contract), ADR-0022 (generic component contract), and ADR-0023 (`core.dataset.v3` and `core.derived-view.v1` state profiles).

## Decision

Tables, charts, boards and calendars reference shared datasets rather than owning duplicated data.

## Consequences

One data edit can update multiple views. View deletion does not imply data deletion. References and scope loading become core concepts.
