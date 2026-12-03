# ADR-0002: Provider-Agnostic Durable Storage

Status: Accepted

Implemented by: SPEC-009 (`MemoryProvider`, `FileSystemProvider`, `PostgresProvider`, and `AnyProvider` in `collab-provider`).

## Decision

Define a narrow durable store contract and keep collaboration semantics out of provider adapters.

## Consequences

PostgreSQL, Supabase, filesystem and future stores are replaceable. The relay owns persistence ordering and acknowledgements.
