# ADR-0011: Binding Boundary Encodings for Patches, Anchors, Transactions, and Status Codes

Status: Accepted

Superseded in part by: ADR-0019 (`ABI0`, Native C ABI v1 replacing ADR-0011's unsafe
C representation shapes in sections 2, 4, and 5: Rust enum by value, `usize`, `Copy`
`ArcaByteBuffer` with `Vec` capacity, and unsynchronized raw runtime pointers),
ADR-0019 decision 8, and ADR-0020 decision 6 (RM4.5 R4 and R5, ADR-0021
decision 5): the C ABI and the WASM binding accept the generic write commands as canonical
CBOR host commands (the `host-command` grammar of `schemas/wire-protocol.cddl`), so section 1
no longer rejects a generic command entry point. RM4.5 R5 removed the typed entry points and
constructors for a block, a dataset, a cell, and a view; the typed entry points for the five
text commands (insert, delete, set mark, clear mark, create comment) remain beside the host
commands. Also superseded in part by ADR-0022 decision 9 and ADR-0024 decision 1: section 2's
flat patch arrays and kinds 4 to 8 (`TextBlockChanged`, `DatasetChanged`, `TableViewChanged`,
`ChartViewChanged`, `ComponentPlacementChanged`) are replaced by `[kind, payload]` patch-list v1
with kinds 4 (`InlineChanged`), 5 (`ComponentInserted`), 6 (`ComponentRemoved`),
7 (`ComponentMoved`), 8 (`ComponentChanged`), 9 (`DerivedChanged`), 10 (reserved
`SuggestionChanged`), and 11 (`RegistryChanged`), plus mandatory unknown-kind tolerance (rule P-U).

Date: 2026-07-07

## Context

The C ABI (`collab-ffi`) and the WASM binding (`collab-wasm`) expose only a
fraction of the frozen SPEC-006 M1 surface: one of nine semantic commands, no
transaction lifecycle, no anchors, no undo, and no patches (the core
`CommitResult`/`ApplyResult` `patches` field is dropped at both boundaries).
Extending the bindings requires deciding, once, how each of those concepts
crosses a language boundary, because the shapes chosen here become golden
vectors and connector-facing API at the same time.

Constraints already in force:

- `api/README.md` binding rules: exact integer widths, opaque fixed-width IDs,
  UTF-8 validation, owned output buffers, structured errors rather than
  sentinel integers, document-executor serialization, semantic commands rather
  than causal operations. Actor clocks, operation IDs, and atom IDs SHOULD
  stay opaque in normal editor APIs.
- SPEC-006: patches are projection-local UI notifications in UTF-16 code
  units; they MUST NOT be persisted or sent to peers. A failed transaction
  emits no patches, no outbound change, and no state mutation.
- SPEC-005: `TextAnchor { text_id, left, right, association }` with
  `AtomRef = Start | End | Atom(AtomId)`; `AtomId` contains an `OperationId`,
  which is diagnostic-only identity.
- ADR-0009: deterministic CBOR is the single serialization discipline.
- The snapshot encoding already defines a canonical CBOR form for anchors
  (`text_anchor_to_cbor` in `collab-snapshot`: the fixed array
  `[text_id, atom_ref_left, atom_ref_right, association]`), persisted today
  inside comment threads.

## Decision

### 1. Per-command entry points, no generic command codec

The C ABI exposes one extern function per semantic `Command` variant
(`arca_runtime_delete_text`, `arca_runtime_set_mark`, and so on), each taking
exact-width scalar arguments, raw 16-byte IDs, and UTF-8 pointers validated at
the boundary. The WASM binding exposes one typed method per command with hex
IDs. A generic "execute command from CBOR bytes" entry point is rejected:
`Command` has no canonical wire schema, and inventing one would freeze a
second public encoding surface that nothing else needs. Commands remain
API-shaped, never wire-shaped.

### 2. Patch lists cross the boundary as deterministic CBOR

Superseded by ADR-0022 decision 9 (RM4.5 R3). A patch list is encoded with the ADR-0009
codec as a definite-length CBOR array of patches, and every patch is `[kind, payload]`,
including the kinds `0` to `3`. The kind table is `0` TextInserted, `1` TextDeleted,
`2` MarksChanged, `3` CommentChanged, `4` InlineChanged, `5` ComponentInserted, `6`
ComponentRemoved, `7` ComponentMoved, `8` ComponentChanged, `9` DerivedChanged, `10`
SuggestionChanged, and `11` RegistryChanged, and a consumer tolerates a kind it does not know
(rule P-U). The flat encoding that this section used to describe, and the kinds `4` to `8`
(TextBlockChanged, DatasetChanged, TableViewChanged, ChartViewChanged, and
ComponentPlacementChanged), no longer exist. See `specs/006-transactions-commands-patches.md`
and `schemas/wire-protocol.cddl#patch-list`.

`start`/`len` are UTF-16 code units (SPEC-006). The order of patches in the
list is the order the runtime emitted them.

On the C ABI, results carry the encoded list as one owned `ArcaByteBuffer`
freed by the caller. On WASM, results expose structured JS patch objects
decoded from the same canonical form inside the binding, so both boundaries
are held to identical bytes.

This encoding exists for in-process boundary transport and golden vectors
only. It is not a wire format: SPEC-006's prohibition on persisting or
sending patches stands, and the relay/provider layers never see it.

### 3. Anchors cross the boundary as opaque canonical blobs

A boundary anchor is the standalone deterministic-CBOR encoding of the
existing canonical snapshot form:

```
[text_id: bytes(16), atom_ref_left, atom_ref_right, association: uint]
```

exactly as `collab-snapshot` already persists inside comment threads (the
helpers become shared/public rather than redefined). Bindings treat the blob
as opaque bytes: create with `anchor_at`, pass back to `resolve_anchor`,
never inspect. This satisfies the identity-opacity rule — atom identities are
present in the bytes for diagnostics and conformance, and no field accessor
is offered at either boundary. The runtime validates every blob on entry
(canonical decode plus SPEC-005 adjacency/resolvability rules) and rejects
malformed anchors with a structured error.

### 4. Transaction handles cross the C ABI as scoped u64 values

`TransactionHandle` is already a small integer id validated by the runtime's
`open_transactions` map. The ABI exposes it as an opaque `uint64_t` scoped to
its runtime handle; all lifecycle calls (`begin`/`execute`/`commit`/`abort`)
go through the owning `ArcaRuntime`, so document-executor serialization
applies unchanged. A handle is dead after commit or abort. Unknown, dead, or
stale handles return structured status codes, never undefined behavior. WASM
mirrors this with a numeric handle on the same lifecycle rules.

### 5. Structured status codes, stable numbering

`ArcaStatus` keeps its existing values frozen (`Ok=0, NullPointer=1,
InvalidId=2, InvalidUtf8=3, RuntimeError=4, Panic=255`) and appends:

```
InvalidRange        = 5
InvalidAnchor       = 6
PendingDependencies = 7
UnsupportedUndo     = 8
StaleTransaction    = 9
UnknownTransaction  = 10
EmptyTransaction    = 11
LimitExceeded       = 12
SemanticRejected    = 13
```

`RuntimeError` remains the catch-all for unmapped `CollabError` variants.
Consequence for the core: transaction staleness and unknown-handle failures
currently surface as `CollabError::Structural(String)`; they gain dedicated
structured variants so the mapping is by construction, never by string
matching. The WASM binding raises errors as objects carrying a stable `code`
string (the `ArcaStatus` name) plus the display message, replacing bare
strings.

### 6. Patch delivery is pull-model this cycle

Patches are embedded in commit/apply/undo results. Push-style callbacks or
event streams across the ABI (and everything else connector-facing) belong to
the frameworks brief. Nothing in this ADR precludes adding a callback surface
later; the encoded patch list is delivery-mechanism-neutral.

## Rationale

- One serialization discipline (ADR-0009) for everything that crosses a
  boundary keeps the golden strategy uniform: patch sequences and anchor
  blobs become frozen byte vectors in `binary-v1-goldens.json`, asserted at
  the conformance, C ABI, and WASM layers, exactly like the snapshot goldens.
- Reusing the snapshot anchor form avoids two canonical encodings of the same
  concept drifting apart.
- Fixed arrays with uint kind tags match the existing canonical-CBOR house
  style (compact, order-deterministic, no map-key overhead for closed
  variants).
- Appending status codes keeps existing compiled callers ABI-compatible.

## Consequences

- `collab-snapshot`'s private anchor/atom-ref CBOR helpers move to a shared
  location (or become `pub`) so `collab-ffi`/`collab-wasm` reuse them instead
  of duplicating the encoding.
- A `patch_list_to_cbor` / `patch_list_from_cbor` pair joins the core (site
  chosen at implementation time; `collab-types` has no codec dependency
  today, so the snapshot crate is the likely home) with round-trip tests.
- `CollabError` gains structured `StaleTransaction` / `UnknownTransaction`
  (and the existing `EmptyOperations`, `LimitExceeded`, `InvalidAnchor`,
  `InvalidRange`, `PendingDependencies`, `UnsupportedUndo` variants map 1:1
  to the new codes).
- New golden families are unlocked: per-command vectors (outbound change
  bytes, change id, post-state kernel hash, patch-list bytes), transaction
  lifecycle including the failed-command atomicity case, anchor
  create/resolve across concurrent edits, and insertion-only undo.
- KernelStateHash, canonical snapshot bytes, and the existing goldens are
  untouched: patches and anchors-as-blobs are projections, never inputs to
  canonical state.

## Reference

- ADR-0009: deterministic CBOR and SHA-256 domain separation.
- ADR-0012: independent contract authority and versioning.
- ADR-0019: Native C ABI v1 contract, ownership, threading, poisoning, and versioning.
- SPEC-005 (anchors), SPEC-006 (transactions, commands, patches),
  SPEC-012 (native rendering and SDK contract).
- `api/README.md` binding rules.
- Brief: `briefs/07-07-2026-bindings-semantic-surface-and-core-scaleout.md`.

## More Information

- 2026-07-12: ADR-0012 names the direct-array patch encoding in section 2 as
  `patch-format-v1`. Its version travels beside the owned bytes or structured
  result and does not wrap or change the accepted list bytes. The standalone
  anchor encoding in section 3 is the immutable `text-anchor-v1` profile.
  Sections 1-3 and 6 remain binding-surface decisions. Sections 4-5 do not
  declare the current native exports to be ABI v1; ABI0 may supersede their
  concrete C representation while preserving the accepted semantic meanings
  and any status values proven safe to retain.
- 2026-10-15: [ADR-0019](0019-native-c-abi-v1-contract.md) (`ABI0`) supersedes
  the C representation shapes in sections 2, 4, and 5 (`ArcaStatus` enum
  parameter, `usize` lengths/counts, `Copy` value-passed `ArcaByteBuffer` with
  `Vec` capacity, and unsynchronized raw runtime pointers) with fixed-width C
  types, `uint32_t` status inputs/outputs, `ArcaErrorDetail`, move-only
  `ArcaByteBuffer` with opaque `ArcaBufferOwner` and pointer-based idempotent
  `*_free`, non-blocking handle serialization (`ARCA_STATUS_HANDLE_BUSY`), and
  panic poisoning (`ARCA_STATUS_HANDLE_POISONED`). Sections 1–3 and 6 (`patch-format-v1`
  and `text-anchor-v1` bytes, scoped `uint64_t` transaction handle semantics,
  and pull-model patch delivery) remain in force.
