# Performance Run Records

This directory stores durable, machine-readable summaries for release
performance campaigns and explicitly labeled evidence-recovery inventories.
Selected compressed raw archives are retained in `artifacts/` with checksums;
larger build and provider outputs remain external release/CI artifacts.
Recovery inventories record available and missing provenance and do not, by
themselves, establish a release verdict.

Every record must identify the exact Git commit, target branch, toolchain,
machine class, binary hashes, workload arguments, warm-up/iteration/cooldown
protocol, medians, canonical hashes, snapshot sizes, and the checksum of the raw
archive. A performance comparison is invalid when a byte-preserving scenario
changes its final canonical hash or semantic counters.

The historical `arcanine-stress` and `arcanine-contract-bench` rows are never
renamed or repurposed. New connector, durability, cold-start, and late-joiner
scenarios are additive.

Current records:

- `2026-07-10-pre-connector-before.json` — immutable H1-H11 baseline.
- `2026-07-12-c2-bounded-admission.json` — C2 codec ABBA plus focused H3/H4
  same-host attribution and canonical-identity evidence.
- `2026-07-12-d0-validated-snapshot.json` — D0 cooled H2/H3 ABBA plus focused
  decode-and-validate attribution and canonical-identity evidence.
- `2026-07-16-d1-formal-live-campaign.json` — D1 formal five-pair ABBA campaign
  against the frozen 01931f4 baseline, including the sustainment repeat.
- `2026-07-16-w2-before-concurrent.json` — frozen S0.B BEFORE for the W2
  scale-out sprint: concurrent rooms x producers x provider axes plus
  cold-start/late-joiner rows.
- `2026-07-25-w25-fragment-hashing.json` — W2.5 focused direct-fragment-hashing
  campaign. Verdict INCONCLUSIVE: no regression sustained across two five-pair
  campaigns and dispersion dominates the effect size, so no performance claim is
  made in either direction.
- [2026-09-20-w26-evidence-inventory.json](2026-09-20-w26-evidence-inventory.json)
  — recovery inventory with incomplete final provenance. It preserves the
  initial W2.6 captures in a curated archive; corrected analysis and repeat
  captures remain unavailable. The later FAIL is a recorded historical owner
  decision, not a verdict independently reproduced by this inventory.
- [2026-10-20-f3-editor-latency-historical.json](2026-10-20-f3-editor-latency-historical.json)
  — archived historical F3 macOS editor latency canary (`SPEC-005` section 17,
  originally recorded in `briefs/07-07-2026-frameworks-connectors.md` on
  20-10-2026). Marked `historical-invalidated-by-ce69aac-and-rm2-rm7` and NOT
  current release evidence; re-measurement requires a fresh Resource-Safe
  Performance Work preflight manifest and explicit owner approval.
