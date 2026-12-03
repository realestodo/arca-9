# ADR-0025: History-Scale Snapshot Encoding and Contended Right-Sibling Placement

Status: Accepted
Accepted: 2026-11-20 (owner)
Date: 2026-11-20
Owners: RM4.11 pre-SwiftUI library remediation slice
Amends: ADR-0021 (single current contract, in place), ADR-0022 (decision 8.5). Supersedes in part: ADR-0010 (canonical text run and deletion item encoding), ADR-0013 (per-change actor-clock entry array), ADR-0018 (per-entry placement log and diagnostic CBOR arrays).

## Context

Under the item-per-entry CBOR array grammars inherited by `snapshot-blob` version 4 and `canonical-state` epoch 4, history-proportional collections hit structural CBOR decode ceilings long before the `64 MiB` snapshot byte budget binds:

- Each `snapshot.actor_clock` entry `[actor_id, sequence, change_id, direct_dependencies]` consumes `~90` bytes and `6` CBOR values (`6,000,000` values and `~90 MB` at `1,000,000` sequential changes, exceeding both `cbor_array_entries = 262,144` and `cbor_total_values = 1,048,576`).
- Each single-keystroke `snapshot-text-run` consumes `~58` bytes and `18` CBOR values, halting single-keystroke typing at `~58,000`–`87,000` runs (`cbor_total_values = 1,048,576` / `cbor_array_entries = 262,144`) when the encoded text is still only a few megabytes.
- Each deletion interval in `snapshot-text.deletions` consumes `28` bytes and `7` CBOR values, and each entry in `component_placement.log` consumes `14`–`15` CBOR values, subjecting both append-only histories to the `262,144` array-entry cap even though `ADR-0022` decision `8.5` removed `MAX_PLACEMENT_LOG` so placement history would be bounded only by the `64 MiB` snapshot admission budget.
- `DecodeLimits::snapshot` caps individual byte strings at `16 MiB` while `DecodeLimits::snapshot_wrapper` allows `64 MiB`, which would reject any columnar byte string above `16 MiB` inside `canonical_state` before the `64 MiB` snapshot limit is reached.
- Independently, `RunCompressedTextState::slot_neighbours` and `right_child_at_end` in `collab-text` linearly scan `head_children[&(parent, Side::Right)]`, costing `O(k)` rank lookups per contended right-side head and `O(k^2)` total work when decoding or replaying `k` concurrent right-side heads at one gap.

The owner prioritized core technology solidity ahead of consumer wiring (20-11-2026) and accepted amending the pre-release snapshot contract in place under `ADR-0021` decision 5.

## Decision

`canonical-state` epoch 4 and `snapshot-blob` version 4 are amended in place per `ADR-0021` decision 5, with no compatibility reader and no version bump. Nothing changes in `change-body` version 2, any of the 13 operation payloads, `ChangeId`, `TransactionId`, `sync-protocol-frame` version 4 (tags `1..=20`), `host-command`, `created-identities`, `registry-keys`, `read-query`, the six read views, `patch-list` version 1, `text-anchor` version 1, `arcanine_ffi.h`, or thin-client wire APIs.

### 1. Canonical unsigned varint (`uvarint`) for packed columnar byte strings

Packed columnar byte strings encode unsigned integers using 7-bit little-endian continuation encoding (`0x80` continuation bit set on every byte except the final byte; `1..=10` bytes for `u64`, `1..=5` bytes for `u32`) with strict canonical uniqueness:

- **Shortest-form uniqueness:** any multi-byte `uvarint` (`index > 0`) whose final byte is `0x00` MUST be rejected as `NonShortestInteger`. Every value in `0..=u64::MAX` therefore has exactly one valid byte sequence, preserving byte-for-byte bijectivity and `CanonicalFragment` cache soundness.
- **Range bounds:** on `u64`, a 10th byte (`index == 9`) with continuation bit set (`(byte & 0x80) != 0`) or value `> 0x01` MUST be rejected as `IntegerOutOfRange`; on `u32`, any decoded value `> u32::MAX` MUST be rejected as `IntegerOutOfRange`.
- **Completeness:** a truncated continuation sequence reaching end of slice MUST be rejected as `UnexpectedEof`, and any unread trailing byte at the end of a packed `bstr` MUST be rejected (`TrailingBytes` / `Codec` or `Structural`).

### 2. Actor-grouped `snapshot.actor_clock`

`snapshot.actor_clock` groups per-actor causal streams into contiguous spans and encodes only non-default dependency edges:

- `actor_clock = [* actor-clock-stream]`, sorted strictly ascending and unique by 16-byte `actor-id`.
- `actor-clock-stream = [actor-id, spans: [+ [start-seq: uint, change-ids: bstr]], dep-overrides: [* dep-override]]`:
  - `spans` is non-empty (`spans.is_empty()` -> `Structural`). Each span `[start_seq: uint, change_ids: bstr]` has `change_ids.len() > 0 && change_ids.len() % 32 == 0` (`count = change_ids.len() / 32`, `end_seq = start_seq + count - 1` without `u64` overflow), mapping `(actor-id, start_seq + i)` to `&change_ids[32 * i .. 32 * (i + 1)]`. Every valid snapshot has contiguous sequences `1..=max_seq`, so `spans` is the 1-element array `[[1, change_ids]]` (`+3` bytes and `+3` CBOR values per actor).
  - Overlapping spans (or any duplicate `(actor_id, seq)` or `ChangeId` within or across streams) MUST be rejected as `Structural`. Out-of-order streams (`prev_actor > actor_id`), duplicate stream actors with disjoint spans (`prev_actor == actor_id`), out-of-order spans (`prev_start > start_seq`), and adjacent spans (`prev_end + 1 == start_seq`, which split a contiguous run non-canonically) MUST be rejected as `InvalidSnapshot::CanonicalCache`.
  - Within a span `[start_seq, change_ids]`, let `prev_in_span` be `None` when `seq == start_seq` and `Some(change_id(actor-id, seq - 1))` when `seq > start_seq`. Default direct dependencies of `(actor-id, seq)` are `{}` when `prev_in_span.is_none()` and `{ prev_id }` when `prev_in_span == Some(prev_id)`.
  - `dep-override = [seq: uint, include-prev: bool, extra-deps: [* change-id]]`:
    - `seq` values are strictly ascending (`prev_seq == seq` -> `Structural`; `prev_seq > seq` -> `InvalidSnapshot::CanonicalCache`), and every `seq` MUST fall within one of the stream's `spans` (else `Structural`).
    - Total direct dependencies satisfy `extra_deps.len() + usize::from(include_prev) <= 256` (`LimitKind::DirectDependencies`). `extra-deps` are unique (`Structural` on duplicate) and strictly ascending (`InvalidSnapshot::CanonicalCache` if unsorted) 32-byte `ChangeId`s.
    - When `prev_in_span.is_none()`: `include-prev` MUST be `false` (`InvalidSnapshot::CanonicalCache`), and `!include_prev && extra_deps.is_empty()` MUST be rejected as redundant (`InvalidSnapshot::CanonicalCache`).
    - When `prev_in_span == Some(prev_id)`: if `extra_deps` contains `prev_id`, reject as `Structural` when `include_prev == true` (duplicate direct dependency) and as `InvalidSnapshot::CanonicalCache` when `include_prev == false` (must encode via `include_prev = true`); if `include_prev && extra_deps.is_empty()`, reject as redundant (`InvalidSnapshot::CanonicalCache`).
    - Each reconstructed direct dependency set is causally closed within `actor_clock` and forms an acyclic DAG whose maximal heads equal `canonical_state.heads` (with `start_seq == 0` or sequence gaps rejected by causal coverage / state admission rules).
- `Snapshot::budget_measure` counts actual CBOR values across both decoded snapshot CBOR passes via `collab_codec::cbor_value_count(state.as_bytes()).max(collab_codec::cbor_value_count(blob.as_bytes()))` (`max(state_values, wrapper_values)`, with input/payload/container ceilings lifted so over-budget staged snapshots report `LimitKind::SnapshotBytes` or `LimitKind::SnapshotValues` cleanly) instead of the retired per-entry linear formula.

### 3. Self-contained columnar `snapshot-text` (`canonical-state.texts`)

Each text state packs its runs and deletion intervals into self-contained columnar byte strings scoped to that text's own actor table:

- `snapshot-text = { "text_id": text-id, "actors": [* actor-id], "runs": [count: u32, meta: bstr, utf8: bstr], "deletions": [count: u32, intervals: bstr], "marks": [* snapshot-mark], "inlines": [* snapshot-inline] }`.
- `actors` is strictly ascending and unique by 16-byte `ActorId`, and every entry in `actors` MUST be referenced at least once by an operation or origin atom in `runs` or `deletions` (unused, duplicate, or unsorted actor -> `Structural`). Because `actors` is local to each `snapshot-text`, a `TextEntry`'s cached `CanonicalFragment` remains self-contained and is never invalidated when new actors edit other texts or components in the document.
- `runs`: `meta` encodes `count` run records in strictly ascending `run_id` order with zero trailing bytes:
  - `actor_idx: uvarint_u32` (`< actors.len()`), `actor_seq: uvarint_u64` (`>= 1`), `op_index: uvarint_u32`,
  - `flags: u8`:
    - `bit 0`: `head_side` (`0` = `Left`, `1` = `Right`),
    - `bits 1..=2`: `left_tag` (`0` = `Start`, `1` = `End`, `2` = `Atom`),
    - `bits 3..=4`: `right_tag` (`0` = `Start`, `1` = `End`, `2` = `Atom`),
    - `bits 5..=7` MUST be `0`, and `left_tag != 3 && right_tag != 3` (else `Structural`),
  - when `left_tag == 2`: `(actor_idx: uvarint_u32, actor_seq: uvarint_u64 >= 1, op_index: uvarint_u32, scalar_offset: uvarint_u32)`,
  - when `right_tag == 2`: `(actor_idx: uvarint_u32, actor_seq: uvarint_u64 >= 1, op_index: uvarint_u32, scalar_offset: uvarint_u32)`,
  - `utf8_len: uvarint_u32`, `scalar_count: uvarint_u32`.
  - `utf8` has exact byte length `sum(utf8_len)`; each run's slice is non-empty valid UTF-8 whose Unicode scalar count equals `scalar_count`.
- `deletions`: `intervals` encodes `count` maximally coalesced, strictly ascending `AtomInterval` records `(actor_idx: uvarint_u32, actor_seq: uvarint_u64 >= 1, op_index: uvarint_u32, start_scalar: uvarint_u32, scalar_count: uvarint_u32 >= 1)` with zero trailing bytes.

### 4. Self-contained columnar `component_placement` (`canonical-state.component_placement`)

`component_placement` packs both the placement log and skipped-operation diagnostics while keeping `states` unchanged:

- `component-placement-state = [log: packed-placement-log, states: [* component-placement-state-entry], diagnostics: packed-placement-diagnostics]`, where `states` remains `[* [component-id, lifecycle]]` (`states.len() <= 131,072 < 262,144`).
- `packed-placement-log = [actors: [* actor-id], slots: [* tstr], count: u32, entries: bstr]`:
  - `actors` is strictly ascending and unique by 16-byte `ActorId`, with every entry referenced `>= 1` time in `entries`.
  - `slots` is strictly ascending and unique by UTF-8 bytes (non-empty UTF-8), with every entry referenced `>= 1` time in `entries`.
  - `entries` encodes `count` records in causal reducer log order with zero trailing bytes: `(actor_idx: uvarint_u32, actor_seq: uvarint_u64 >= 1, op_index: uvarint_u32, component_id: 16B, action_tag: u8 in 0..=4)`, followed when `action_tag in {0, 1, 4}` (`Attach`, `Move`, `Restore`) by `target` (`0u8` for `ScopeRoot`, or `1u8 + parent_id: 16B + slot_idx: uvarint_u32`), `before` (`0u8` `Start`, `1u8` `End`, `2u8 + comp_id: 16B`), and `after` (`0u8` `Start`, `1u8` `End`, `2u8 + comp_id: 16B`).
- `packed-placement-diagnostics = [actors: [* actor-id], count: u32, entries: bstr]`:
  - `actors` is strictly ascending and unique by 16-byte `ActorId`, with every entry referenced `>= 1` time in `entries`.
  - `entries` encodes `count` diagnostic records with zero trailing bytes: `(actor_idx: uvarint_u32, actor_seq: uvarint_u64 >= 1, op_index: uvarint_u32, component_id: 16B, reason: u8 in 0..=4)`.

### 5. Decode limits and value budget

- `DecodeLimits::snapshot` raises `max_byte_string_bytes` from `16 MiB` to `max_input_bytes` (`64 MiB` maximum), matching `DecodeLimits::snapshot_wrapper`, while retaining `max_text_string_bytes = 16 MiB`.
- `SnapshotValues = 1,048,576` (`Canonical-state values` per snapshot in `ADR-0022` decision `8.5`) is confirmed as accepted.
- A `1,000,000`-keystroke single-actor document snapshot now encodes to `~47.0 MB` (`44.8 MiB`: `32.0 MB` in `actor_clock` `spans` `change_ids` and `~15.0 MB` in `runs.meta` + `runs.utf8`) and a constant `68` canonical-state CBOR values (`16` wrapper CBOR values, counting every map key and value via `cbor_value_count`), leaving `~19 MiB` of margin under the `64 MiB` snapshot admission ceiling.

### 6. `O(log k)` contended right-sibling placement in `collab-text`

`RunCompressedTextState` maintains `head_children[&(parent, Side::Right)]` in SPEC-005 section `8.2` traversal order (`right_traversal_key(right_origin_rank, head_atom)` ascending):

- Uncontended slots push in `O(1)` without computing `right_origin_rank`.
- Contended `Side::Right` slots locate their insertion position via `partition_point` in `O(log k)` sibling comparisons (`O(log k * log segments)` total rank work), `slot_neighbours_at` reads adjacent indexed heads in `O(1)` plus an `O(1)` check against any implicit chain successor, and `right_child_at_end` inspects only the first/last indexed head and optional chain successor in `O(1)`.

## Alternatives considered

1. **Raise `cbor_array_entries` and `cbor_total_values` into the tens of millions while keeping item-per-entry CBOR arrays.** Rejected: `1,000,000` keystrokes would still exceed `140 MB` (past the `64 MiB` snapshot byte budget) and allocate tens of millions of heap `CborValue` nodes during decode.
2. **Document-global actor interning table shared across all `texts`.** Rejected: any new actor joining the document and editing another block or comment would shift actor indices and invalidate every unchanged `TextEntry`'s `CanonicalFragment` cache. Per-text `actors` keeps each text fragment self-contained.
3. **Fixed-width 8-byte integers inside packed `bstr` columns.** Rejected: fixed-width fields more than triple `runs.meta` size (`~52` bytes/run vs `~14` bytes/run), exhausting the `64 MiB` budget before `1,000,000` keystrokes when combined with `32`-byte `ChangeId`s. Canonical shortest-form `uvarint`s are equally bijective while keeping `1,000,000` keystrokes at `~44.8 MiB`.
4. **Bump `canonical-state` to epoch 5 and `snapshot-blob` to version 5.** Rejected under `ADR-0021` decision 5: before the first release, contract changes amend the single current version in place with regenerated and independently verified goldens.

## Consequences

- `collab-codec` and `tools/oracle/cbor.py` gain canonical `uvarint` helpers and unify `DecodeLimits::snapshot` with `DecodeLimits::snapshot_wrapper` (`max_byte_string_bytes = max_input_bytes`, `max_text_string_bytes = 16 MiB`).
- `collab-text` maintains `Side::Right` heads in SPEC-005 `8.2` order, reducing `k`-way contended right-slot insert from `O(k)` to `O(log k)` and `k`-head snapshot rebuild from `O(k^2)` to `O(k log k)`.
- `collab-snapshot`, `schemas/wire-protocol.cddl`, `tools/oracle`, and the TypeScript and Swift thin-client snapshot coverage extractors adopt the compact `actor_clock`, `snapshot-text`, and `component_placement` grammars, and conformance goldens containing snapshots or canonical states are regenerated once and verified by the independent Python oracle.
- Amendments to existing documents:
  - `adrs/0022-generic-component-contract.md`: marks `Canonical-state values = 1,048,576` accepted in decision `8.5`.
  - `specs/002-replication-model.md`: updates section `15` `Canonical state` individual byte/text payload limits.
  - `specs/011-snapshots-compaction.md`: specifies the compact `actor_clock`, `snapshot-text`, and `component_placement` encodings.

## Revisit when

- SPEC-011 level 4 causal-stability history compaction prunes ancient `ChangeId` prefixes and tombstoned RText runs across retention windows.
- Post-release compatibility rules (`ADR-0021` Revisit when) freeze wire and snapshot versions against in-place amendments.
