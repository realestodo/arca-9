# Durable Provider Conformance Suite

Every provider MUST pass these cases:

1. Appending the same batch repeatedly stores one logical copy.
2. Two payloads with one actor clock are detected as corruption.
3. A batch is either fully visible or not visible.
4. A durable acknowledgement survives process restart.
5. `load_after` does not skip committed changes.
6. Pagination has no duplicates other than explicitly allowed retry overlap.
7. Snapshot CAS rejects stale generations.
8. Snapshot checksum corruption is detected.
9. Concurrent snapshot writers leave one valid latest generation.
10. Cross-document reads are impossible through document-scoped methods.
11. Provider failure returns a retryable/non-retryable classification.
12. Recovery after a crash between append and relay ack is idempotent.

## Required harness controls

- temporary isolated database or namespace;
- forced connection loss;
- process termination hooks;
- configurable transaction timeout;
- concurrent clients;
- seeded deterministic randomness.

## Current Rust harness notes

`collab-provider` runs the shared memory/filesystem contract tests without
external services. PostgreSQL contract tests and `RelayRoom` recovery tests run
when `ARCANINE_TEST_DATABASE_URL` points to an isolated test database. Those
tests use the same `DurableDocumentStore` trait as the relay, not a provider
mock.
