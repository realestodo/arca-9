# ADR-0004: Durable Change Log Plus Snapshots

Status: Accepted

Amended in part by: ADR-0021 (single current contract: `change-body` 2, `canonical-state` 4, `snapshot-blob` 4), ADR-0025 (history-scale compact encoding), and ADR-0026 (sealed scopes and clean-genesis successors).

## Decision

Persist immutable idempotent changes and periodic snapshots. Do not overwrite a full JSON document on each edit.

## Consequences

Offline merge, auditing and deterministic recovery are possible. Compaction and retention require explicit policy.
