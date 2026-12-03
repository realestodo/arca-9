# ArcaNine Performance Evidence

> **Scope of the historical baseline tables.** Those figures were measured on
> one Apple M1 Max (ARM64, 10 cores, 32 GiB) host — except the one
> explicitly-flagged informal 24-core note below — in a single thread and a
> single room, with `parallel_activity: false` in the recorded protocol.
> Relay rows execute provider append, dependency verification, state hashing,
> and a verifier apply in the same thread as the measurement loop. Nothing
> here is evidence of multicore scaling, concurrent relay capacity, or
> cross-architecture performance. The W2.6 evidence inventory below is a
> separate, later capture on Apple M5 Max and does not establish a release pass.

Status: measured 07-07-2026 on the core-performance-closeout branch state
(`main`, post Phase 4). This document is the publishable evidence required by
the closeout brief Phase 5: headline hash-inclusive numbers, the before/after
table for the Phase 4 scaling work, the Yjs-style raw-CRDT comparison
baseline, the methodology, and the invariant proof.

Update 08-07-2026: the `perf/expert-panel-upgrades` branch (commit `ef6c4c3`)
adds an expert-panel optimization pass on top of this baseline. Its before/after
numbers and the reversed Yjs gap are recorded under the Yjs-style comparison
section below; that pass moved zero canonical bytes (same final hashes).

## W2.6 recovery checkpoint (20-09-2026)

**The recorded campaign decision is FAIL; the final evidence chain is not
fully recoverable from the files currently available.** The owner-directed
03-08-2026 closure in the scale-out brief states that completed repetitions
made the regression verdict irreversible. It closes execution, including the
unfinished cs6 repeat. No new benchmark, repeat, build, or performance process
was run for this checkpoint.

The [machine-readable inventory](performance-runs/2026-09-20-w26-evidence-inventory.json)
records the available files, checksums, provenance, limitations, and missing
evidence. The private development archive
`docs/performance-runs/artifacts/2026-08-03-w26-initial-pre-correction-raw.tar.gz`
(excluded from public release exports because raw host logs carry local machine
context) preserves all non-binary files from the retained initial-complete
archive, byte-for-byte, with a per-member SHA-256 manifest. Executable binaries
and AppleDouble metadata are omitted; the inventory records the six binary hashes
verified against the archived environment. Historical scripts are evidence,
not instructions or authorization to resume execution.

| Evidence | Verified at this checkpoint |
| --- | --- |
| Initial campaign | 32 rows: H1-H11, 15 concurrent, 6 cold-start |
| Captures | 320 measured outputs and 64 warm-ups; all report `valid: true` |
| Completion | All 32 initial row completion markers are present |
| Comparison | Rebuilt `76ef9c8` versus `a1851f7`, same Apple M5 Max ARM64 host and Rust 1.96.0 toolchain |
| Original M1 Max binaries | Not reproduced byte-for-byte; the rebuild is an explicit historical protocol deviation |
| Repetitions and corrected analyzer | Absent from both recovered archives and the known scratch location |
| PostgreSQL and x86_64 performance | Not run in this campaign |

The retained `analysis-initial.json` predates the analyzer correction. It
contains 13 initial PASS rows, 18 REPEAT_REQUIRED rows, and one H10 HARD_FAIL.
Those are archived diagnostic labels, not a fresh final classification. Its
H10 failure is an equality check on encoded yrs snapshot sizes; the harness
uses `Doc::new()` and fingerprints encoded yrs state, rather than an ArcaNine
canonical state. That diagnostic must not be presented as proof of an
ArcaNine convergence defect. No replacement gate or retroactive PASS has been
introduced. The archived arithmetic for 179 numeric ratio gates was checked;
that check does not validate the old analyzer's policy or replace repetitions.

The later corrected analyzer, repeat captures, and final per-row report were
not found in the tracked evidence, the retained W2.6 directory, or the original
`/tmp/arcanine-w26-20260802` scratch path, which no longer exists. Consequently,
the recorded final FAIL is preserved as a historical decision, **not claimed
as independently reproduced here**. Initial captures alone cannot prove a
sustained regression under the frozen repeat policy.

W2.6 and S0 remain `in-progress` with an explicit evidence-provenance blocker.
The next closure action is recovery of existing final evidence, not another
measurement. B1 remains a separate future release gate; this inventory grants
no performance pass, multicore improvement claim, or execution authorization.

## What ArcaNine pays for and measures

Every non-deferred ArcaNine commit and remote apply returns a
`KernelStateHash`: a SHA-256 over the canonical CBOR state (SPEC-002),
contractually present in every result (SPEC-006). That per-operation hash is
a real, deliberate cost that raw text CRDTs do not pay. The benchmarks
therefore keep two modes strictly apart:

- **hash-inclusive** — the real ArcaNine contract cost (`transact` /
  `apply_change`).
- **deferred** — the mutation-only baseline (`transact_deferred_hash` /
  `apply_change_silent_deferred_hash`), the fair mode for comparison against
  raw CRDTs (SPEC-014 requires keeping this separation).

## Execution safety gate (normative)

This gate governs whether performance work may execute. It supersedes older
briefs and recorded protocols that describe a larger matrix but do not carry a
fresh resource authorization. It applies before any campaign-specific release
build or measured process starts.

Every proposed run must first publish a preflight manifest containing the exact
commands and scenarios; warm-up, repetition, and process counts; worst-case wall
time; peak and cumulative write volume; created-file count; required free space;
power source; checkpoint and resume behavior; stop conditions; and the smallest
subset that can answer the decision. All budgets aggregate across the complete
user request, campaign, and session, including release builds, warm-ups, repeats,
temporary outputs, and provider data. Work may not be split, chained, or renamed
to evade a limit. Every unknown must first be replaced by a conservative finite
upper bound; approval cannot waive a missing estimate.

A run is heavy if it may exceed any one of these limits:

- 15 minutes of wall time.
- 20 process invocations.
- 1 GiB of cumulative disk writes, including temporary build and provider data.
- 10,000 created files.

Heavy work requires fresh, campaign-specific owner approval after the manifest
is reviewed. Approval must be direct in the current interaction; a stored brief
authorization does not qualify. Heavy work must execute on an explicitly
approved disposable runner whose compute and storage are separate from the
owner's interactive machine. Generic milestone, completion, or Git authorization
is not authorization to measure. The interactive machine may run only one
representative canary total until fresh user input, below every cumulative limit,
on AC power, with available space of at least
`max(20 GiB, 3 * estimated peak usage)`. A power-source change, budget overrun,
or invalid estimate stops the canary immediately.

Each scenario checkpoints independently so interruption resumes at the next
missing row instead of restarting completed work. The campaign stops as soon as
its decision is irreversible; collecting decision-irrelevant rows or repeats
requires a new manifest and approval. Partial evidence is preserved. Measurement
has exclusive access to the machine: no concurrent agents, builds, tests, or
unrelated disk-heavy work. Status communication is milestone-based rather than
minute-based polling.

## Methodology

- Machine: Apple M1 Max, 10 cores, 32 GiB, macOS 27.0; rustc 1.96.0;
  `[profile.release]` opt-level 3, thin LTO, codegen-units 1.
- Binary freshness is verified before every capture (build marker mtime
  comparison plus a feature probe on the new binary); a stale-binary run
  aborts. This guards against the silently-stale-binary failure recorded in
  the closeout brief.
- Protocol per scenario: one warm-up run, three measured iterations
  (medians reported), 5 s pause between iterations, 20 s cooldown between
  scenarios. Seed 42, `--snapshot-samples 16` everywhere.
- Raw captures live in the session scratchpad (`baseline-pre-stage-c/`,
  `after-stage-c/`); the summarized medians are the tables below.
- "Before" = commit `5ee687f` (Slice E promoted, before the Phase 4 work).
  "After" = commit `e81d064` (history/relay/provider scaling landed).

## Invariant proof

For every scenario+seed pair captured before and after Phase 4, the final
canonical state hash is byte-identical across all three iterations of both
captures:

| Scenario | Final hash (before == after) |
|---|---|
| contract-bench deferred (1000 rounds) | `79feca31675c…` identical |
| contract-bench hash-inclusive (300 rounds) | `a1c53e801b47…` identical |
| stress relay (1000 changes) | `9925d1ec8583…` identical |
| stress snapshot (1000 changes) | `5b1d0492bc57…` identical |
| stress text deferred (1000 changes) | `f70b64eed4d2…` identical |
| stress text hash-inclusive (250 changes) | `97594535f40f…` identical |

The Phase 4 work (Kahn replay order, indexed promotion, by-value decode,
encode-once bounded fan-out, filesystem scope cache/append-only log, postgres
single-round-trip append) moved zero canonical bytes, as designed.

## Headline: ArcaNine contract cost (hash-inclusive)

Medians of 3 iterations, seed 42.

| Scenario | ops/s | commit p50/p95/p99 (ms) | apply p50 (ms) | snapshot bytes |
|---|---|---|---|---|
| stress text, 250 changes / 9 000 scalars | 2 768 | 0.117 / 0.204 / 0.230 | 0.227 | 36 298 |
| stress text, 1000 changes / 36 000 scalars | 725 | 0.431 / 0.849 / 0.911 | 0.882 | 145 111 |
| stress text, 3000 changes / 108 000 scalars | 201 | 1.428 / 2.828 / 3.130 | 3.238 | 440 993 |
| contract-bench, 300 rounds (mixed workload) | 4 436 | 0.344 / 0.664 / 0.740 | 0.425 | 60 772 |

The commit cost grows with document size because the SPEC-006 contract hash
is a SHA-256 over the full canonical state: an O(N) floor per operation that
no invariant-safe optimization removes (recorded as the hard-floor finding in
the closeout brief). ADR-0010 (run-compressed canonical state) already cut N
by ~21x, and Slice E cut the in-memory edit cost to O(log segments + edit);
what remains is the hash itself. The SPEC-005 §17 performance gates are met
by direct measurement at the 108 000-scalar row above: local insertion p50
1.428 ms hash-inclusive (gate: under 2 ms in a 100k-scalar object) and p99
3.130 ms (gate: under 8 ms), stable across three iterations with an identical
final hash.

Historical context for the same text shape (closeout brief record): the
pre-ADR-0010 hash-inclusive commit p50 was 5.65 ms and the pre-Slice-E stale
baseline 6.67 ms; today it is 0.117 ms — a ~48x latency reduction since the
closeout work began.

## Phase 4 before/after (scaling work)

Medians of 3, identical shapes and seeds; all final hashes byte-identical.

| Scenario | ops/s before → after | commit p50 before → after (ms) | apply p50 before → after (ms) |
|---|---|---|---|
| contract-bench deferred, 1000 | 3 664 → 3 747 (+2.3 %) | 0.592 → 0.510 | 0.287 → 0.250 |
| contract-bench hash, 300 | 4 178 → 4 436 (+6.2 %) | 0.344 → 0.344 | 0.433 → 0.425 |
| stress relay, 1000 | 1 038 → 1 117 (+7.6 %) | 0.010 → 0.008 | 0.113 → 0.099 |
| stress snapshot, 1000 | 24 241 → 24 803 (+2.3 %) | 0.007 → 0.007 | — |
| stress text deferred, 1000 | 7 919 → 8 205 (+3.6 %) | 0.008 → 0.007 | 0.099 → 0.094 |
| stress text hash, 250 | 2 577 → 2 768 (+7.4 %) | 0.126 → 0.117 | 0.254 → 0.227 |

Honest framing: Phase 4 targeted asymptotic scale paths — replay/promotion
over large out-of-order bursts, fan-out to many peers, provider stores with
long histories — which these single-verifier, 1000-change harness shapes
exercise only lightly. The single-digit gains above are the visible fraction;
the structural wins (O(N²)→O(N log N) replay, O(P²)→indexed promotion,
O(N²)→O(1)-amortized filesystem appends, 4→1 postgres round-trips per change,
per-peer re-encode→shared bytes) grow with history length, peer count, and
store size. The relay scenario (a real provider-backed room) shows the
largest gain, consistent with that.

## Yjs-style comparison (humility baseline)

`arcanine-stress yjs-text` drives the byte-identical deterministic edit trace
of the `text` scenario through a [yrs](https://crates.io/crates/yrs) 0.27
author/verifier pair (insert + v1 update encode per commit; decode + apply
per apply). Deferred mode is the fair ArcaNine side per SPEC-014. Medians of
3, seed 42:

| Trace | ArcaNine deferred ops/s | yrs ops/s | ArcaNine snapshot bytes | yrs state bytes |
|---|---|---|---|---|
| 1 000 changes / 36 000 scalars | 8 205 | 43 136 | 145 111 | 36 024 |
| 10 000 changes / 360 000 scalars | 767 | 5 695 | 1 476 993 | 360 024 |

Reading these honestly:

- yrs is ~5–7x faster on raw end-append throughput and ~4x smaller on
  serialized state. That is the price of ArcaNine's contract surface even
  with the hash deferred: canonical CBOR encoding, change identity
  (`ChangeId` = domain-separated SHA-256 over canonical bytes), causal
  dependency tracking, and conformance-grade validation on every change.
- The gap is the *deliberate* product tradeoff: ArcaNine buys byte-exact
  cross-platform state identity, per-commit integrity hashes, and a frozen
  wire contract. `yjs-text` exists so this cost is stated, not hidden.
- The yrs final-state fingerprint is not stable across process runs (client
  ids are randomized per `Doc`), unlike ArcaNine's deterministic
  `KernelStateHash` — which is itself a compact illustration of the
  difference between the two contracts.

### Update — expert-panel optimization campaign (08-07-2026)

The `perf/expert-panel-upgrades` branch (commit `ef6c4c3`) landed eight
determinism-preserving optimizations (ChangeGraph→`Arc<ChangeRecord>`,
build-commit-record-once, transaction copy-on-write overlay, per-component
canonical-bytes cache, `spawn_blocking` relay durability, `CborValue::BytesInline`,
collab-text data-layout, criterion harness). Re-running the identical `text` vs
`yjs-text` trace before (`a999c3c`) and after (`ef6c4c3`) on the same host,
seed 42, `--snapshot-samples 16`:

| Trace | ArcaNine before | ArcaNine after | speedup | yrs |
|---|---|---|---|---|
| 1 000 changes / 36 000 scalars | 8 477 | 28 202 | 3.3× | 49 957 |
| 10 000 changes / 360 000 scalars | ~757 | ~6 022 | ~8× | 5 694 |

In that informal run — captured on a different 24-core host without formal
cooldowns, see the protocol note two paragraphs below before quoting this —
ArcaNine edged past yrs at 10 000 changes (6 022 vs 5 694 ops/s) while keeping
its full contract (canonical CBOR, per-change SHA-256 `ChangeId`, causal
validation), against the 7.4x gap the baseline table above records. The gain
grows with scale because the campaign removed quadratic costs: the O(history)
per-apply `ChangeGraph` deep-clone (now `Arc` handle clones) and the
O(document) `visible_text` rebuild on every snapshot sample (now streamed, and
reconstructed from utf8 instead of a `Vec<char>` — ~20x faster in isolation).

Invariant proof: the final canonical state hash is byte-identical before and
after — `f70b64eed4d2…` for the 1 000-change text trace, the same value already
recorded in the invariant-proof table above. State bytes are unchanged
(145 111 / 1 476 993 for 1k / 10k): the campaign optimized speed, not state
encoding, so the ~4x size gap versus yrs is unchanged and remains the deliberate
contract cost.

Protocol note — lighter than the headline captures above, do not treat as a
formal replacement: measured on a 24-core macOS 27 host (not the M1 Max of the
tables above), warm-up plus 3 iterations at 1 000 changes and 2 at 10 000, no
formal inter-run cooldown. yrs reproduced the baseline table's 10 000-change
figure (5 694 vs 5 695 ops/s), confirming machine comparability on this
single-threaded path. A full-protocol re-capture (M1 Max, 3 iterations,
cooldowns, freshness probe) is recommended before promoting these into the
headline tables.

## Pre-connector BEFORE campaign (10-07-2026)

Before the correctness and boundary hardening program changed any tracked
file, the full historical matrix was recaptured at clean commit `5986ee8` on
the Apple M1 Max host used for the formal closeout. The campaign used a new locked release target,
binary checksums, one discarded warm-up, three measured processes, five-second
inter-iteration pauses, twenty-second scenario cooldowns, seed 42, and 16
snapshot samples. No agent, compiler, or benchmark ran concurrently.

| ID | Scenario | Shape | Median ops/s | Commit p50/p99 (ms) | Apply p50/p99 (ms) |
|---|---|---:|---:|---:|---:|
| H1 | contract deferred | 1 000 rounds | 6 216 | 0.409 / 1.116 | 0.097 / 0.273 |
| H2 | contract hash-inclusive | 300 rounds | 6 803 | 0.319 / 0.664 | 0.271 / 0.565 |
| H3 | snapshot deferred | 1 000 changes | 29 943 | 0.005 / 0.010 | — |
| H4 | relay deferred [^relay-row] | 1 000 changes | 1 747 | 0.006 / 0.015 | 0.023 / 0.106 |
| H5 | text deferred | 1 000 changes | 25 799 | 0.005 / 0.009 | 0.021 / 0.033 |
| H6 | text hash-inclusive | 250 changes | 3 934 | 0.113 / 0.220 | 0.131 / 0.277 |
| H7 | text hash-inclusive | 1 000 changes | 1 068 | 0.399 / 0.863 | 0.484 / 1.152 |
| H8 | text hash-inclusive | 3 000 changes | 345 | 1.226 / 2.574 | 1.568 / 3.479 |
| H9 | text deferred | 10 000 changes | 5 172 | 0.006 / 0.021 | 0.136 / 0.728 |
| H10 | yrs text | 1 000 changes | 45 023 | 0.010 / 0.029 | 0.010 / 0.024 |
| H11 | yrs text | 10 000 changes | 5 447 | 0.091 / 0.179 | 0.091 / 0.179 |

[^relay-row]: The relay scenario runs one `RelayRoom` in one thread: each
    measured operation includes the memory-provider append, dependency
    verification, state hashing, and a verifier-runtime apply executed
    sequentially in the measurement loop. It is a frozen regression row, never
    a relay-capacity or scaling figure.

Every ArcaNine scenario produced identical hashes and sizes across its three
measured processes. The H8 108 000-scalar row passes SPEC-005 §17 directly:
commit p50 1.226 ms and p99 2.574 ms. At 10 000 changes, ArcaNine deferred is
about 5.0 percent behind yrs on this fresh capture (5 172 versus 5 447 ops/s),
which is the controlling comparison for the final AFTER campaign—not the older
absolute number from a different thermal protocol.

The complete machine-readable medians and reproducibility metadata are in
[`performance-runs/2026-07-10-pre-connector-before.json`](performance-runs/2026-07-10-pre-connector-before.json).
The raw archive is retained locally and prepared for attachment as a release
artifact with SHA-256
`6363de595f64223ad540ac2a5af8b5831d589231b85a498feb6dc58c05c4891d`.

## SPEC-005 §17 required report fields (text rows)

For the `stress text` / `yjs-text` traces above: document size = snapshot
bytes column; visible scalar count = 36 000 (1k changes) / 360 000 (10k);
tombstone ratio = 0 % (the trace is append-only; delete-bearing coverage
lives in contract-bench and the conformance harness); run count = one run per
change (1 000 / 10 000); concurrency shape = 4 rotating authors on one
replica plus one verifier replica applying every change (relay scenario: one
provider-backed room fanning out to a verifier).

## Re-run recipe

```bash
cd runtime
cargo build --release -p collab-debugger
# verify the binary is fresh before trusting any number
target/release/arcanine-stress text --changes 1000 --seed 42 --snapshot-samples 16 --hash-inclusive
target/release/arcanine-stress yjs-text --changes 1000 --seed 42 --snapshot-samples 16
target/release/arcanine-contract-bench --rounds 300 --seed 42 --snapshot-samples 16 --hash-inclusive
```

Protocol: warm-up run first, take medians of ≥3 iterations, pause between
scenarios, and compare `final_state_hash` against the tables above — a hash
change means the run is not measuring the same semantics and its numbers are
void. Per the closeout brief decision there is deliberately **no hard
performance gate** in `tools/validate_repo.py`: laptop thermal variance makes
hard thresholds flaky (documented in the brief's SC-1 measurement note), so
regression checking is this recipe plus the frozen-hash invariant.
