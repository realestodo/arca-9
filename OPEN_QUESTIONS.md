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

1. Offline retention promise: how long may a disconnected replica safely return?
2. Exact causal-stability protocol and replica lease model.
3. Whether PostgreSQL stores one row per change indefinitely or packs stable actor segments.
4. Whether actor signatures should be required in a future `sync-protocol-frame` amendment (beyond current v4 under `ADR-0021`) or remain an optional extension.
5. How destructive purge affects old anchors, comments, audit and restored devices.

## Product and implementation decisions

1. **Resolved (07-07-2026):** the polished reference demo client targets SwiftUI on macOS; the WinUI 3 connector follows afterwards within the frameworks brief.
2. What transaction batching interval gives the best typing latency versus change overhead?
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
