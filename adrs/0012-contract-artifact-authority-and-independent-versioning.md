# ADR-0012: Version Contract Artifacts Independently and Define Their Authorities

Status: Accepted

Superseded in part by: ADR-0021 (the retention, transition and lifecycle
obligations for pre-release artifacts; until the first release each artifact
has one current version that changes amend in place)

Date: 2026-07-12

Decision maker: Repository owner

Consulted: Change/snapshot, protocol/patch, and native ABI read-only audits

## Context

ArcaNine must be independently implementable by Rust, native, WebAssembly, and
future third-party runtimes. That is not possible while prose specifications,
machine-readable schemas, literal golden vectors, API sketches, and the Rust
reference implementation disagree about the bytes they describe.

The repository currently has several incompatible claims of authority:

- `api/README.md` says canonical bytes live in CDDL, but
  `schemas/wire-protocol.cddl` does not describe the live component operation
  opcodes and describes protocol frames as arrays with opaque byte-string
  payloads while `collab-ws` encodes text-keyed maps with typed payloads.
- `api/core.idl` is explicitly illustrative and differs from the live command,
  result, runtime configuration, and C ABI surfaces.
- `ChangeBody`, canonical state, snapshots, protocol frames, patch lists,
  standalone anchor blobs, and the native ABI evolve for different reasons,
  but the repository has no explicit compatibility matrix separating those
  versions.
- Snapshot `format_version = 1` currently identifies both the restorable blob
  and the canonical-state preimage. ADR-0010 changed populated state bytes
  without advancing that value under a one-time pre-freeze exception.
- ADR-0011 fixes patch and anchor boundary bytes, but no patch version is
  carried by results and the current C ABI has no version or capability query.
- Cargo and npm package versions are distribution metadata. They cannot state
  which durable bytes, frames, patches, or ABI layouts a build can consume.

Freezing connector APIs before resolving these conflicts would turn accidental
Rust behavior into a permanent standard and make compatibility dependent on
tribal knowledge.

## Decision drivers

- Preserve every existing v1 canonical byte, hash, and golden during C0 and C1.
- Allow each contract to evolve without forcing unrelated durable migrations.
- Make a clean-room implementation possible without reading Rust source.
- Keep local semantic commit independent from network durability.
- Fail closed on incompatible versions; never reinterpret identical bytes.
- Keep version negotiation, package SemVer, component schema versions, and
  performance policy as separate concerns.
- Give coding agents exact files, bump rules, migration rules, and verification
  gates instead of a prose-only hierarchy.

## Considered options

1. Use one global runtime/protocol version for every artifact.
2. Treat the Rust implementation as the permanent byte authority and generate
   all other artifacts from it.
3. Treat literal golden vectors as the sole authority.
4. Use layered authority with independently versioned artifacts and mechanical
   conformance gates.

## Decision

Choose layered authority with independently versioned artifacts and mechanical
conformance gates.

### 1. Authority is layered by responsibility

The active brief remains the highest-priority scope and sequencing artifact.
Within that scope:

1. Accepted ADRs define ownership, versioning, compatibility, and migration
   policy.
2. Accepted specifications define normative semantics and invariants.
3. Per-version machine-readable schemas define the complete legal byte grammar,
   tag registry, field types, and closed/open-world rules.
4. Reviewed immutable golden vectors pin concrete bytes, hashes, and rejection
   behavior for named cases.
5. Generated native headers plus a machine-readable symbol/layout manifest
   define a stable C ABI after ABI0 accepts that surface.
6. Rust, WASM, native bindings, relays, providers, and connectors are
   implementations of those contracts. They are never an independent source of
   truth.
7. IDL files describe language-neutral API intent. Cargo/npm versions describe
   distribution. Neither defines canonical bytes or ABI compatibility.

These layers govern different questions; they do not silently override one
another. Any contradiction between an accepted ADR, specification, schema,
golden, generated header, or implementation is a release blocker. Resolving a
contradiction requires an explicit correction or a new accepted versioning ADR,
not a last-writer-wins rule.

### 2. One bootstrap exception closes the current drift

C1 must preserve the existing reviewed goldens and the live v1 encoder bytes at
commit `067e0d4efe6223bfe3d161399b7b8c0b59982bac`. It will correct stale CDDL and
IDL descriptions to those bytes, add missing literal vectors, and install
positive and negative drift gates. C1 must not change existing canonical bytes,
hash domains, frame bytes, tag meanings, or ABI symbols.

This bootstrap exception ends when C1 ships. Afterwards, a code-first or
schema-first byte change without an accepted version transition is forbidden.

### 3. Compatibility uses independent version axes

The contract has seven independent axes. `Lifecycle` says whether the current
implementation can produce or consume the artifact. `Exposure` says what
compatibility promise, if any, external consumers may rely on.

| Artifact | Version type | Version | Lifecycle | Exposure | Meaning |
|---|---|---:|---|---|---|
| Change body | `u16` | 1 | supported | internal pre-stable durable format | Canonical `ChangeBody` grammar, operation registry, and `ChangeId` preimage |
| Canonical state | `u16` epoch | 1 | supported | internal pre-stable format | Canonical logical-state membership and `KernelStateHash` preimage; component convergence is not declared stable until D1 |
| Snapshot blob | `u16` | 1 | supported | internal pre-stable format | Restorable snapshot grammar and snapshot-blob checksum preimage |
| Sync protocol frame | `u16` | 1 | supported | preview, closed-world | Frame envelope, frame tags, payload grammar, and compatibility behavior |
| Patch list | `u16` | 1 | draft | planned boundary format | Ephemeral boundary patch tags, fields, order, and UTF-16 units |
| Anchor blob | `u16` | 1 | supported | embedded internally; standalone boundary exposure planned | Opaque standalone `TextAnchor` grammar and validation profile |
| Native ABI | `{major: u16, minor: u16}` | 0.0 | draft | preview | C symbols, calling convention, exact layouts, ownership, threading, and capabilities |

Current snapshot v1 has one embedded `format_version` field that acts as a
legacy alias for both snapshot format v1 and canonical-state epoch 1. Those
logical axes are independent from this ADR onward. The first snapshot format
that needs them to differ must carry both values explicitly; v1 bytes must not
be retrofitted.

Component schema versions, schema registry epochs, projection revisions,
package SemVer, provider schema migrations, and benchmark artifact schemas are
separate axes. They must not be inferred from any version in the table.

### 4. Hash domains are explicit compatibility contracts

Every domain-separated hash must be registered with its exact ASCII domain,
the required `0x00` separator, its preimage grammar, and its governing artifact
version or supporting hash profile. The current domains are:

| Identity | Domain | Preimage grammar | Governing version/profile |
|---|---|---|---|
| `ChangeId` | `collab-runtime/change/v1` | Canonical ChangeBody bytes | change-body v1 |
| `ChangeSetHash` | `collab-runtime/change-set/v1` | Canonical CBOR array of sorted, deduplicated ChangeIds | change-set-hash profile v1 |
| `KernelStateHash` | `collab-runtime/state/v1` | Canonical logical-state bytes | canonical-state epoch 1 |
| `SnapshotBlobHash` | `collab-runtime/snapshot-blob/v1` | Canonical restorable snapshot bytes; identical to state bytes only in legacy v1 | snapshot format v1 |
| `ViewHash` | `collab-runtime/view/v1` | Canonical CBOR array of TextId/visible-text pairs in TextId order | view-hash profile v1 |
| `FrontierHash` | `collab-runtime/frontier/v1` | Canonical CBOR array of sorted, deduplicated frontier ChangeIds | frontier-hash profile v1 |

A domain advances only when its preimage grammar or identity meaning changes.
Advancing an associated artifact does not force an unrelated diagnostic hash
domain to advance when that hash's preimage and meaning remain identical.
The supporting change-set, view, and frontier hash profiles are registered and
tested like artifact versions even though they are not negotiation axes.

### 5. Version support is an explicit set, never a numeric range

Every producer declares one write version per artifact. Every consumer declares
the exact set of versions it can read. A future negotiation-capable protocol
selects a version from the intersection using a documented preference order.
An empty intersection must eventually return structured
`UnsupportedArtifactVersion` and must not silently downgrade, guess, or
reinterpret bytes. C1 owns the core error type, version-dispatch failures, and
negative decoder tests. ABI0 and WASM0 own stable boundary mappings before their
surfaces claim multi-version support.

Capabilities are immutable additive identifiers. A capability may gate whether
a producer emits a feature, but it must never change the meaning of identical
canonical bytes.

Protocol v1 remains the exact current closed-world grammar. Its Hello frames do
not negotiate change, canonical-state, or snapshot versions. A future protocol
version may introduce supported-version sets, but protocol v1 bytes and
rejection behavior remain unchanged.

### 6. Bump rules are artifact-specific

> Superseded in part by ADR-0021: before the first release a change amends the
> single current version in place; these rules remain the post-release model.

#### Change body

Bump the change-body version and `ChangeId` domain when changing the canonical
array, metadata grammar, an existing opcode or field interpretation, operation
ordering semantics, or any mandatory operation payload.

An operation may stay within an existing version only when that version's
schema already reserves it as optional/forwardable and every participating
runtime advertises the required capability. Current v1 is closed-world after C1;
new mandatory core operations introduced after that gate require a new version.
The already implemented opcodes frozen by the C1 bootstrap are part of v1.

Never transcode or rewrite an accepted change in place: different canonical
bytes necessarily produce a different `ChangeId` and causal identity.

#### Canonical state

Bump the canonical-state epoch and `KernelStateHash` domain when changing state
membership, conflict/tombstone/redirect inclusion, canonical ordering,
component canonical representation, or any other state-hash preimage semantics.

Internal data structures, caches, indexes, or encoders may change without a
bump only when old and new canonical bytes are literally identical for every
accepted state.

ADR-0010's pre-freeze exception is closed. No future canonical-state byte change
may reuse epoch 1.

#### Snapshot blob

Bump the snapshot format and snapshot-blob domain when changing the restorable
snapshot grammar or bytes covered by `SnapshotBlobHash`. Compression or
chunking outside the canonical snapshot blob belongs to its transport/container
contract and does not by itself change the snapshot format.

Any snapshot transition must preserve the old decoder and goldens or declare an
explicit incompatibility. A migration must validate the old snapshot, preserve
recorded actor-clock identity, and never fabricate causal history.

D1 changes the canonical state represented inside the current shared payload,
so it must introduce canonical-state epoch 2, snapshot format v2, and
`collab-runtime/snapshot-blob/v2` together. Snapshot v2 carries distinct
`canonical_state_epoch` and `snapshot_format_version` fields. D1 retains the v1
decoder and goldens or records an explicit incompatibility decision and replay
rule; it may not label new state bytes as snapshot v1.

#### Sync protocol

Bump the protocol version when changing the frame envelope, existing frame-tag
meaning, payload arity/type, required fields, checksum semantics, or unknown
field/tag behavior. Optional extensions may remain within a protocol version
only if its frozen grammar contains an extension point and capability rule.

Protocol v1 has no such generic extension point and remains closed-world.

#### Patch list

ADR-0011's exact direct-array encoding is `patch-format-v1`. The version travels
beside the owned byte buffer or structured result; it is not inserted into or
around the accepted v1 list bytes. C ABI, WASM, and IDL results must expose that
version explicitly when patch bytes land.

Bump the patch version when changing a tag meaning, field order/type, numeric
range, UTF-16 unit interpretation, ordering/application semantics, unknown-kind
policy, or adding a variant. An unsupported patch version causes snapshot
resynchronization, never persistence or collaboration transport. Projection
revision and batch sequencing are separate R0 contracts.

#### Anchor blob

ADR-0011's standalone fixed-array anchor encoding is `text-anchor-v1`. Bump the
anchor-blob version when changing its array shape, atom-reference grammar,
association meaning, identity width, or canonical validation rules. The version
travels beside a standalone boundary blob; anchor bytes embedded inside a
snapshot are governed additionally by that snapshot and canonical-state
version.

Readers for an anchor version remain available for as long as a supported
snapshot or boundary contract can contain it. A standalone migration must
decode and validate the old anchor, preserve every durable identity, and encode
the new profile; it must never fabricate an atom or operation identity. An
unsupported standalone anchor version returns a structured version error and
the host must reacquire an anchor from current state rather than reinterpret the
blob. The version registry records these cross-artifact dependencies.

#### Native ABI

The existing Rust exports are ABI 0.0 preview and must not be described as ABI
v1. ABI v1 begins only after ABI0 and FFI0 provide an accepted exact-width
contract, generated checked-in C header, symbol/layout manifest, real C
consumer, ownership tests, and executor/threading rules.

A breaking symbol signature, calling convention, layout, ownership, threading,
or status-input change increments the ABI major and uses parallel library/symbol
identity where coexistence is required. Additive functions and immutable
capabilities may increment the minor while preserving every existing v1
declaration and behavior. Package SemVer does not substitute for the ABI tuple.

### 7. Artifact lifecycle is explicit

> Suspended by ADR-0021 for pre-release artifacts: each has one current version
> and no older reader is retained.

Each registered artifact version has one lifecycle state:

```text
draft -> supported -> deprecated-read-only -> removed
```

- Stable/public producers write only a declared supported version.
- An explicitly internal or preview producer may emit a draft version only when
  the registry marks the same exposure and no stable compatibility is claimed.
- Readers may retain supported and deprecated-read-only versions.
- A new producer default requires reviewed old/new goldens and every official
  boundary that claims support to decode the new version.
- Removing a durable change or snapshot reader requires a separate accepted
  retention/migration ADR and proof that no supported stored data needs it.
- Protocol and patch versions may be removed only when their support promise
  and resynchronization path are explicit.

Lifecycle does not imply exposure stability. A version can be implemented and
`supported` for internal/pre-stable use while remaining unavailable as a stable
public contract. Promotion to stable exposure is a separate reviewed registry
change with complete conformance evidence.

### 8. Performance remains a separate release contract

Versioning work must not disguise performance changes. Byte-preserving slices
compare canonical hashes and sizes literally. Any implementation slice that can
affect a measured hot path runs focused benchmarks against the retained BEFORE.
The final B1 campaign repeats H1-H11 exactly and applies the existing throughput
and latency gates. Package, protocol, or ABI version changes never waive those
gates.

## Consequences

- Third-party implementations gain a language-neutral path to conformance.
- Durable change identity cannot be invalidated by an unrelated protocol,
  patch, ABI, or package release.
- Snapshot storage and canonical logical state can evolve independently after
  D1 introduces their separate v2 fields; because D1 changes their currently
  shared payload, both versions advance together in that transition.
- Compatibility becomes more explicit and therefore requires maintaining a
  registry, old decoders, negative vectors, and cross-version tests.
- Current schema/implementation contradictions remain stop-the-line blockers
  until C1 reconciles them.
- The current C ABI is explicitly demoted from an implied v1 to preview 0.0;
  connector work cannot claim native stability before ABI0/FFI0.
- Some future feature additions will require a new artifact version instead of
  being appended informally to v1.

## Non-goals

C0 does not:

- change runtime code, canonical bytes, hashes, domains, protocol frames,
  operation tags, patch bytes, ABI exports, or provider storage;
- reconcile CDDL/IDL drift or choose a schema-validation dependency (C1);
- add decode/admission budgets (C2);
- accept component merge/schema semantics (D1/K0);
- define patch revision/resync envelopes or connector hash defaults (R0);
- repair or freeze native ABI layouts (ABI0/FFI0);
- change package versions or run a replacement H1-H11 campaign.

## Implementation plan

### C0: accept and publish the policy

- **Affected paths**:
  `adrs/0012-contract-artifact-authority-and-independent-versioning.md`,
  `adrs/0011-binding-boundary-encodings.md`, `api/README.md`, `README.md`,
  `briefs/10-07-2026-pre-connector-hardening.md`, and `FILE_INDEX.txt`.
- **Dependencies**: add no crate, npm package, toolchain, or external service.
- **Pattern to follow**: preserve the numeric ADR convention and the immutable
  golden policy from `tests/conformance/vectors/README.md`.
- **Patterns to avoid**: do not edit schemas, Rust, IDLs, fixtures, hash domains,
  or generated artifacts in C0; do not call the preview C ABI v1.
- **Configuration**: none.
- **Migration**: none; C0 changes no bytes.

### C1: make the policy executable

- Add `schemas/contract-versions.json` as the machine-readable current/write,
  supported/read, lifecycle, exposure, capability, cross-artifact dependency,
  and hash-domain registry.
- Reconcile `schemas/wire-protocol.cddl`, `specs/007-sync-protocol.md`, and the
  API IDLs with the frozen live v1 bytes without changing those bytes. SPEC-007
  must describe protocol v1's exact non-negotiating behavior separately from a
  future negotiation-capable version.
- Add `UnsupportedArtifactVersion` to the core error model and use it for
  change, snapshot, anchor, and frame version-dispatch failures. Add negative
  tests in `runtime/crates/collab-history/src/lib.rs`,
  `runtime/crates/collab-snapshot/src/lib.rs`,
  `runtime/crates/collab-ws/src/lib.rs`, and
  `runtime/crates/collab-conformance/src/lib.rs`; the shared variant lives in
  `runtime/crates/collab-types/src/lib.rs`. Stable ABI/WASM mappings remain
  owned by ABI0/WASM0.
- Add complete positive and negative schema vectors for every implemented v1
  operation and frame tag, the anchor v1 profile, and patch v1 once its codec
  lands.
- Add mechanical registry/schema/golden/implementation drift checks to the Rust
  conformance suite and required CI.

### Later owning slices

- D1 owns canonical-state epoch 2, snapshot format v2,
  `collab-runtime/snapshot-blob/v2`, distinct embedded version fields, and the
  explicit v1 transition.
- R0 owns revisioned patch batches and connector hash-attestation defaults.
- ABI0/FFI0 own native ABI v1 and its generated header/manifest.
- WASM0/W1 and F1 prove every claimed artifact version through real boundary
  consumers.
- B1 owns the final isolated BEFORE/AFTER campaign.

## Verification

### C0 acceptance

- [x] The final C0 diff changes only the six documentation/index paths named
  above.
- [x] The repository validator and agent-document synchronization check pass.
- [x] `git diff --check` passes.
- [x] An independent reviewer confirms every artifact has an owner, current
  state, bump rule, migration rule, and non-goal without changing bytes.
- [x] A separate verifier confirms no runtime, schema, IDL, fixture, package
  lock, or benchmark artifact changed.

### Follow-on conformance

- [ ] C1 installs and validates `schemas/contract-versions.json`.
- [ ] Every supported version has literal positive vectors and malformed,
  unknown-version, unknown-tag, wrong-field, and non-canonical negative vectors.
- [ ] Every Rust/C/WASM/connector boundary claiming support consumes the same
  immutable vectors.
- [ ] D1 preserves the v1 state/snapshot goldens, introduces canonical-state
  epoch 2 and snapshot format v2 with distinct fields, and supplies an explicit
  migration/replay or incompatibility proof.
- [ ] ABI v1 has a generated header, symbol/layout manifest, real C consumer,
  exact-width tests, and capability/version queries.

## Alternatives considered

### One global version

This is simple to communicate, but a patch or ABI change would force unrelated
durable change/snapshot migrations. It also cannot express mixed-version read
support accurately.

### Rust as permanent authority

Generating schemas from Rust prevents some local drift, but makes a clean-room
implementation depend on Rust layouts and allows one implementation bug to
redefine the standard. Rust remains the reference implementation, not the
contract.

### Goldens as sole authority

Goldens pin exact examples and hashes but cannot define the complete accepted
language, tag registry, resource bounds, or rejection behavior. They remain
mandatory witnesses beside complete schemas.

## Revisit when

- C1 discovers that preserving a live v1 byte shape would encode an unsound or
  ambiguous contract; stop and accept a version transition instead of changing
  bytes silently.
- A second implementation proves that the schema cannot express a required
  semantic invariant; keep byte grammar and semantic specification separate
  rather than moving semantics into implementation code.
- A durable version is proposed for removal, or a protocol/ABI version must
  coexist across a long support window.

## References

- ADR-0007: change DAG and version summaries.
- ADR-0008: RText v1 semantics.
- ADR-0009: deterministic CBOR and domain-separated hashes.
- ADR-0010: current run-compressed canonical text state.
- ADR-0011: patch, anchor, transaction, and status boundary encodings.
- SPEC-002, SPEC-006, SPEC-007, SPEC-011, SPEC-012, and SPEC-014.
- `tests/conformance/vectors/binary-v1-goldens.json`.
- `briefs/10-07-2026-pre-connector-hardening.md`.
