# Open Questions

## Resolved for v1

1. **Canonical binary codec** — deterministic CBOR profile with CDDL schemas; see ADR-0009.
2. **Change and state hashing** — SHA-256 with domain separators; see SPEC-002 and ADR-0009.
3. **Causal version representation** — actor-prefix maxima plus frontier heads; see SPEC-002 and ADR-0007.
4. **Concurrent text insertion ordering** — run-compressed logical ordering semantically equivalent to FugueMax; see SPEC-005 and ADR-0008.
5. **Text deletion** — observed atom intervals only; unseen concurrent insertions survive; see SPEC-005.
6. **Text anchor representation** — adjacent stable origins plus explicit before/after-concurrent association; see SPEC-005.

## Must resolve before component wire format v1

1. **K2 resolved:** `RMoveList` uses Kleppmann-style total-order causal+`OperationId` replay over stable element identities and sibling `BlockRef` anchors; the latest valid placement operation in canonical order wins (ADR-0018, SPEC-004).
2. **K2 resolved:** `RTree` evaluates placement operations in the same canonical `(causal, OperationId)` total order, deterministically skipping any move that would introduce an ancestor cycle or violate target/slot/lifecycle constraints while recording `PlacementDiagnostic` entries (ADR-0018, SPEC-003, SPEC-004).
3. **RM4 resolved:** scalar `MultiValue` / register antichains project the deterministic winning value by default (`greatest OperationId`), while canonical read views expose the full causally maximal candidate set for conflict-aware UIs and diagnostics (`ADR-0022` decision 4, `ReadQuery` component/field views).
4. **RM4 resolved:** comments live in the canonical `comments` map of the document scope and anchor to a `TextId` via `TextAnchor` (`ADR-0024` decision 5, `SPEC-010`).
5. **K0 policy resolved:** no automatic migration; initial registry has no executable edges. In-place migration and its concurrent/mixed-version policy require a separate accepted implementation slice before activation (ADR-0016).
6. **K0 resolved:** bounded CanonicalValue extensions belong to the durable envelope and are preserved exactly; they cannot define hidden ownership/references or executable reducers (SPEC-003).

## Must resolve before production retention

1. **ADR-0031 resolved:** offline embedded replicas may reconnect and merge safely even after opt-in snapshot-bounded `arca_changes` pruning (`--prune-changes-policy snapshot-age`), because `snapshot-blob@4` preserves complete `actor_clock` identity and direct dependencies and catch-up falls back cleanly to `SnapshotStart`/`SnapshotChunk` + post-snapshot tail; cursor-based delta readers behind `pruned_through_cursor` receive `ProviderError::CursorPruned` (feeding Wave 4 `FeedCursorExpired`) to resync from a full read, while hard-budget compaction uses clean-genesis successor sealing (`ADR-0026`, `ADR-0031`, `SPEC-009`, `SPEC-011`).
2. **ADR-0031 resolved:** hosted single-writer room ownership uses Supavisor-safe, row-based fenced leases in `arca_room_leases` with PostgreSQL `now()` TTL authority, batched `UPDATE ... FROM UNNEST(...)` renewal every `ttl/3`, zero-extra-RTT DB write fencing (`ProviderError::LeaseLost`), and monotonic `fencing_generation` preserved via `leased_until = '-infinity'` release (enabled by default on `--provider postgres`); change-log pruning relies on verified-snapshot watermarks in `arca_scope_compaction` rather than client-side causal-stability leases (`ADR-0031`, `SPEC-008`, `SPEC-009`, `SPEC-011`).
3. **ADR-0031 resolved:** PostgreSQL stores one canonical row per change in `arca_changes` with default `--prune-changes-policy never` and opt-in snapshot-bounded pruning (`--prune-changes-policy snapshot-age`, `--prune-changes-min-age-secs`, `--prune-changes-retain-tail` default `1024`, or CLI `arca9-relay prune-changes` in 1,000-row chunks) guarded by verified snapshots and `arca_scope_compaction`, rather than packing or mutating actor segments in place (`ADR-0031`, `SPEC-009`, `SPEC-011`).
4. Whether actor signatures should be required in a future `sync-protocol-frame` amendment (beyond current v4 under `ADR-0021`) or remain an optional extension.
5. **ADR-0031 resolved:** destructive scope purge is an admin-only operation (`DELETE /admin/v1/scopes/{doc_hex}/{scope_hex}[?mode=tombstone|hard-delete]` on `--ops-bind` with `--admin-token-env`, or offline CLI `arca9-relay purge-scope`) that coordinates live-room eviction (`Nack("Forbidden")` + `Close` + WS `1008`) and atomically deletes `(document_id, scope_id)` across all active tables while leaving sealed successors intact; embedded comments and text anchors vanish atomically with canonical scope state, cross-document `SoftLoadable` references resolve cleanly as unresolved (`SPEC-003`), and default `PurgeMode::Tombstone` writes a zero-PII `arca_purged_scopes` row so restored devices or in-flight tickets fail closed with `ProviderError::ScopePurged` -> `Nack("Forbidden")` (`PurgeMode::HardDelete` omits the tombstone for tests/ID reuse) (`ADR-0031`, `SPEC-008`, `SPEC-009`).

## Product and implementation decisions

1. **Resolved (07-07-2026):** the polished reference demo client targets SwiftUI on macOS; the WinUI 3 connector follows afterwards within the frameworks brief.
2. **Partly resolved (30-12-2026):** embedded sessions send typed text word by word by default (`typingDelivery`, 400 ms pause, 1 s limit), and hosts can opt into per-keystroke delivery. Still open: whether the keystrokes of a word should also be stored as one change, and how thin clients can group typing while drawing it at once.
3. Which table cell types are in the hackathon demo beyond text and decimal?
4. Whether the AI actor emits direct semantic commands or reviewable proposal branches by default.
5. **Settled (`RM9`, 29-11-2026: `Francisco Ávila`):** the root MIT `LICENSE` file names `Francisco Ávila` as copyright holder.

## Explicitly not frozen in RText v1

Cross-container paragraph split/merge is not part of the accepted RText v1 wire contract. A separate text-lineage, cut-marker or range-relocation design is required before claiming full concurrent split/merge semantics.

## Deferred performance and architecture levers

1. **Merkle / incremental `KernelStateHash` (contract-changing)** — replacing the flat canonical CBOR state digest with a Merkle or per-entry incremental hash tree would alter canonical hash bytes and require a new registered state-hash domain and canonical-state epoch; per-text canonical-bytes caching (`W1.2`) and deferred hash computation on batch paths (`W2.1`/`W2.2`) are used while the flat digest contract remains frozen.
2. **`happens_before` memoization in `ChangeGraph` (largely settled in `RM4.2` / `CO4`)** — `RM4.2` (`CO4`) added per-change version vectors so causal ancestry queries resolve in `O(1)` without unmemoized DAG BFS; level-3 proven-history compaction (`W2.4`) bounds the live window, and further reachability caching remains unnecessary unless future compaction modes reopen it.
3. **`O(log n)` contended-insert placement in `RunCompressedTextState` (settled in `RM4.7` / `T4` and `RM4.11` / `ADR-0025`)** — `RM4.7` (`T4`, `SPEC-005` section 8/17) and `RM4.11` (`ADR-0025`) removed the segment-index reconstruction fallback (`E5`) and replaced it with incremental sibling-subtree placement while preserving byte-identical canonical state.
4. **In-place `begin_transaction` rollback journal for multi-command local transactions** — single-command local commits avoid cloning unchanged stores via `Arc` copy-on-write, while `begin_transaction` still snapshots the six `Arc` store roots before multi-step execution; replacing the pre-transaction store-root snapshot with an affected-entry undo journal on the multi-command handle path remains deferred.
