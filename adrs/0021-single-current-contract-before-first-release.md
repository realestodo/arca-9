# ADR-0021: One Current Contract Before the First Release

Status: Accepted

## Context

ArcaNine has not been released. No host, provider or user outside the
repository persists documents, change bodies, snapshots or protocol sessions.

ADR-0012 nevertheless applied a post-release compatibility policy from the
start: every canonical change added a new artifact version, kept every older
reader and its goldens, and required an independently proven transition. By
21-10-2026 that policy had produced three runtime profiles living side by side:

- `legacy-default` `(1, 2, 2)`, the default for the WebAssembly binding, the
  TypeScript, React and SwiftUI connectors and `arca9-relay`;
- `block-kernel-v1` `(1, 3, 3)`, with the transitional `text_block_placement`
  bridge;
- `block-kernel-v2` `(2, 4, 4)`.

It also kept snapshot formats 1 to 4, protocol frames v1 (decode-only) to v4,
two change-body formats, a superseded ABI 0.0 registry entry, explicit
`v1 → v2` replay and `v2/v3 → v4` import transitions, and goldens retained
only to prove those transitions.

The 21-10-2026 audit traced several defects and most of the block-layer
complexity to this coexistence. Examples are the two block-ordering rules, the
kernel encode path rewriting legacy canonical CBOR, the epoch-2 registry kept
as a Rust literal, and duplicated validation
(`briefs/21-10-2026-pre-swiftui-library-remediation.md`, BK3, BK9 and BK14).
The owner rejected the premise: the project is being built from scratch and
must not carry legacy layers.

## Decision

1. **One version per artifact.** Until the first release, each contract
   artifact has exactly one current version. The executable profile is the
   former `block-kernel-v2` tuple:
   - `change-body` version 2;
   - `canonical-state` epoch 4;
   - `snapshot-blob` version 4;
   - `sync-protocol-frame` version 4 with exact `ComponentRegistryIdentity`.

   `patch-list` version 1, `text-anchor` version 1 and `native-abi` 1.0 are
   the single versions of their artifacts.
2. **The Block Kernel is the only document model.** `DocumentRuntime`
   construction, snapshot restore, the relay, providers, the native C ABI, the
   WebAssembly binding, the debugger tools and every connector use it. There
   is no runtime-profile selection.
3. **Removed outright, with no compatibility readers:**
   - the `legacy-default` and `block-kernel-v1` profiles;
   - canonical-state epochs 1 to 3 and snapshot formats 1 to 3;
   - protocol frames v1 to v3;
   - change-body version 1 as a separately negotiated format;
   - the `v1 → v2` replay and every import transition;
   - the superseded ABI 0.0 entry.
4. **Goldens:**
   - Goldens that only prove a transition or a removed format are deleted.
   - Goldens that cover behavior the single contract still has are re-encoded
     for it and verified independently of the Rust implementation, as the
     original goldens were. That behavior includes codec strictness, typed
     rejections, snapshot admission invariants, commands, transactions,
     anchors, undo and the cross-connector vectors.
   - Format-agnostic literals stay as they are, for example pure CBOR codec
     cases and `text-anchor-v1`.
5. **Changes before release:**
   - A change before the first release amends the single contract in place,
     through an accepted ADR, with regenerated and independently verified
     goldens.
   - It adds no version, keeps no older reader and needs no transition.
6. **Numbering:**
   - The surviving version numbers are kept for this consolidation. The
     untouched `block-kernel-v4-goldens.json` vectors then prove that deleting
     the other profiles changed no surviving byte.
   - Renumbering every artifact to 1 is a separate, byte-changing owner
     decision.
7. **Restoring a compatibility policy (Reinstated `2026-12-06`).** ADR-0012's independent
   version axes, explicit hash domains, and bump rules remain the model for post-release
   compatibility. With the Wave 1–5 pre-1.0 contract cut and the single final pre-`0.1.0-alpha.4`
   amendment ([ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 2, adding optional
   `color` and `set_field` to `core.toc@1`, superseding Wave 1's pre-production pin
   `82569df09f976812c0fd9eeaa2404ff84743083f95c22c6aed85103c91100014`) complete — pinning official
   registry `O` (`3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282`), the durable
   tuple `(change-body@2, canonical-state@4, snapshot-blob@4)`, contiguous `sync-protocol-frame@4`
   tags `1..=44`, and `native-abi` `1.3` (`79` exports, `17` structs) — the temporary pre-release
   suspension of decision 5 is re-closed and **`ADR-0012` post-release compatibility policy is
   reinstated** for all future contract changes. Every subsequent byte-changing or semantic
   contract evolution MUST increment the affected independent artifact version axis, preserve
   declared read compatibility and transition proofs, and record an accepted ADR under ADR-0012.

## Alternatives considered

- **Keep every profile until the first release and drop it then.** Rejected:
  every slice until release would pay for maintaining the removed paths, and
  the audit's ordering and validation defects live in their interaction.
- **Keep `legacy-default` as the default and the kernel opt-in.** Rejected: the
  kernel is the model blocks need, and two models double the connector
  surface.
- **Renumber every artifact to 1 in the same change.** Deferred: renumbering
  changes every hash domain at the same time as the deletions, so no
  unchanged golden would remain to prove the deletions preserved the surviving
  bytes.

## Consequences

- Connectors, the relay and the debugger change their default document model,
  so every state hash pinned for the legacy profile changes once.
- The 29 cross-connector vectors are re-run on the Block Kernel.
- The single native ABI loses its runtime-profile parameters in place, and its
  header, manifest and Swift copy change together.
- Supersessions:
  - ADR-0012's retention, transition and lifecycle rules for pre-release
    artifacts;
  - ADR-0013's snapshot-v1 replay;
  - ADR-0017's `block-kernel-v1` profile and legacy import;
  - ADR-0018's artifact transition (§4) and opt-in framing;
  - the runtime-profile parts of ADR-0019.
- Specs that describe removed versions or transitions are updated to the
  single contract.
- Pre-release documents written by earlier repository builds cannot be opened.
  None exist outside test fixtures, which are regenerated.

## Revisit when

Closed on `2026-12-06`: the pre-1.0 single-contract cut is complete and ADR-0012 post-release
compatibility rules are reinstated (decision 7). Renumbering artifacts to `1` is declined for
the `v1` production cutover to preserve every pinned hash domain and golden vector unchanged.
