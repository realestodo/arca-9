# Conformance Vectors

This directory contains the fixtures of the single current contract (ADR-0021)
and the frozen connector digest pin. It holds two kinds of abstract and binary
fixtures plus one agreement pin, and two files that only the regenerator writes
and only `tools/oracle` reads: `connector-digest-states-v1.json` (the post-state
behind each connector digest) and `rtext-differential-v1.json` (the seeded RText
differential); see the section on state-anchored verification.

## Abstract command vectors

`replication-v1-cases.json` and `text-v1-cases.json` freeze semantic outcomes
before the binary codec and reference implementation exist.

The first Rust harness SHOULD:

1. translate each command into runtime operations;
2. deliver changes in every listed order;
3. assert visible state, anchors and diagnostics;
4. assert one canonical state hash for every delivery permutation.

These files are reviewable design fixtures. They are not substitutes for byte-level vectors.

## Binary golden vectors

Every binary family pins the single current contract of ADR-0021: change-body
2, canonical-state 4, snapshot-blob 4, sync-protocol-frame 4, text-anchor 1
and the Block Kernel as the only document model. Transition fixtures for
superseded formats were deleted with ADR-0021; no file here exists only to
prove a migration.

`binary-v1-goldens.json` stores the literal byte-level fixtures for the strict
codec, `ChangeBody` identity, the empty and populated snapshots and the
boundary families consumed by every binding: codec literals and rejections, a
change and change set, semantic command vectors over a base snapshot, the
transaction lifecycle, text anchors and insertion undo. The `v1` suffix names
the fixture file format, not an artifact version.

`contract-goldens.json` freezes one complete canonical change for every
change-body operation tag (the thirteen tags of ADR-0022 decision 1 and ADR-0024 decisions 1 and 5: 0, 32,
33, 34, 35, 36, 80, 81, 82, 128, 129, 130, 131), one canonical frame for every sync-protocol frame tag (all twenty-five tags `1..=25`, including `seal-request`, `lineage-request`, `scope-lineage`, `plan-reapply-request`, and `plan-reapply-response` from ADR-0026 / RM10b), and the
standalone text-anchor bytes. Operations 96 and 112 to 115 were removed without a
reader (RM4.5 R3), so their vectors are gone and the removed tags are rejections
instead. The operation 80 vector carries no identity, and it states the `CommentId`
that the creating operation derives (`derived.comment_id_hex`), which the oracle
recomputes from the `comment-id` domain. It carries exactly one message (ADR-0024 rule K1).
The operation 81 and 82 vectors (`comment-append-message` and `comment-set-status`, RM4.8) are
one reply and one resolve of a thread named by a fixed identifier, under the next free actor
sequences (16 and 17). The operation 35 vector (`text-insert-inline`, RM4.7 T2, ADR-0024
decision 1) is one mention with a label at the start of a text, under the first free actor
sequence (15), rebuilt in place by the regenerator. The vectors keep the actor sequence they were
authored with, so the later vectors keep a gap in their numbering.

`contract-rejections.json` freezes unknown-version, unknown-tag,
unknown-field, wrong-payload, non-canonical, malformed, semantic, and
unsupported standalone-anchor cases. Each vector names the layer that must
reject it: canonical, malformed, version, schema, or semantic. RM4.4 run 6 adds
the retired Hello and Nack shapes (`client-hello-old-registry-shape` and
`nack-old-registry-shape`, layer schema), a component envelope without its
pinned definition hash (`component-envelope-without-pin`, layer schema), and two
operation 131 cases refused at apply (`repeated-hash-131` and
`core-type-outside-official-131`, layer semantic, stage apply, with the class of
rule R-f). `unsupported-profile-131` is an operation 131 whose profile identifier
is grammatical but not executed by the runtime: it decodes, and admission refuses
it with `UnsupportedStateProfile` (layer semantic, stage apply). The wire CDDL
does not enumerate the profiles (`state-profile-id = type-id`, RM4.4 run 7
planner ruling); the executed set is enforced at admission. RM4.5 R3 adds one
rejection for each removed operation tag (`change-removed-operation-tag-96`, `-112`,
`-113`, `-114`, and `-115`, layer schema): each carries the payload that the retired
reader accepted and is refused as an unknown operation tag. RM4.5 review fix F1 adds the
literal negative vectors of the generic operations (ADR-0022 decision 12, rule G3): a 129
whose definition is not in the causal past (`component-create-definition-not-in-causal-past`,
semantic, stage apply, `UnsupportedComponentVersion`), a 129 that carries an identity field
(`component-create-identity-field`, layer schema), a 130 with Clear on a required field
(`component-set-field-clear-required`), a 130 with a key on a state field
(`component-set-field-key-on-state-field`), and a 130 without a key on a map field
(`component-set-field-no-key-on-map-field`), each of the three semantic 130 cases `InvalidComponentEnvelope`
at stage apply. RM4.7 T2 adds the two negative vectors of operation 35 (ADR-0024 decision 1):
`inline-insert-unknown-kind` (layer schema: the kind is outside the closed set of the CDDL rule
`inline-kind-id`, and the reference refuses it with `InvalidRange`) and `inline-insert-invalid-value`
(layer semantic, `InvalidRange`: an empty mention `ref` is a value outside the schema of its kind,
which the grammar admits and the change admission refuses). Each is one change of one actor with no dependencies, so the reference applies it
to a fresh document and the oracle decides it from the bytes. The regenerator produces
these cases and every expected class of the file from the reference behavior
(`snapshot-oversized-i64` takes the class that the reference admission gives), and
`snapshot-rejections.json` is regenerated the same way: its expected class and
invariant are what the reference admission reports for the named mutation. RM4.5 review fix
F2 adds the two cases of rule O1 at snapshot admission (ADR-0022 decision 1), both made by
the mutation `clear-last-dependencies` (the last actor-clock entry loses its direct
dependencies, so its change no longer observes the creation of the components that it writes
or places): `register-candidate-concurrent-with-component-creation` (base
`populated-conflict-v4`, `InvalidComponentEnvelope`) and
`placement-entry-concurrent-with-component-creation` (base
`placed-hierarchy-and-lifecycle-v4`, `InvalidComponentPlacement`). The oracle decides both
from the actor clock of the bytes, and the file holds twelve cases.

`host-command-goldens.json` (RM4.5 R4 and R5) freezes the host commands of the native C ABI
and the WASM binding (native-abi `1.2`, ADR-0022 decision 5): one canonical command for
each of the seventeen step tags (1 to 13 and 15 to 18; tag 15 is `CreateRootText`, ADR-0022 decision
2.3, with an empty payload, and tag 16 is `InsertInline`, ADR-0024 decision 1, whose payload is
that of `InsertText` with the text replaced by the inline kind and the value; tags 17 and 18
are `AppendComment` and `SetCommentStatus`, ADR-0024 decision 5, a reply to a comment thread and
a write of its status; the vectors also
exercise a component reference, a Clear of a map key, and a mention and an equation), five atomic
transactions (tag 14, one of them a root text creation followed by a write to the text that it
created, and one a text insertion followed by an inline atom), six created-identities lists taken from real commits (a
root text, none, a component with its owned text, a comment, a component, text, and comment
in one transaction, and a root text, a component, and a comment in one transaction), the
registry keys of the official registry (the `registry-keys` list of `arca_runtime_registry_keys`
and `registryKeys()`, 24 entries sorted by hash), and twenty rejections (unknown tags 0
and 19, since tag 16 is `InsertInline` and tags 17 and 18 are the comment reply and status steps, an `InsertInline` with a kind outside the closed set
(layer schema, `InvalidRange`), with a value outside the schema of its kind (layer semantic,
`InvalidRange`), and with a fifth payload element, a non-empty `CreateRootText` payload, a nested and an empty transaction, trailing
bytes, an indefinite array, a non-shortest tag, a wrong arity, a boundary mode of 3, a short
identifier, a short definition hash, a block on both sides of a placement, and four malformed
created-identities lists, one of them an unknown kind 4) with the oracle layer of each. The
whole file is produced by the regeneration command from the reference encoders and the
reference runtime (`host_command_goldens_output` in `regenerate.rs`), and
`host_command_goldens_are_exactly_what_the_reference_produces` fails on a hand edit. The
oracle checks each entry with its own grammar (`check_host_command`,
`check_created_identities`, and `check_registry_keys`), requires each transaction member to equal the encoding of the
step command that it names, and mutates every item. The generic conformance driver
(`collab_conformance::host_surface`) drives the 29 connector vectors through the host command
surface of the Rust runtime, the C ABI, and the WASM binding, and each run equals the pin by
value. The typed surface for a block, a dataset, a cell, and a view no longer exists
(RM4.5 R5): a vector that creates one is a list of generic commands that the reference
expands from a `VectorCommand` (`collab_conformance::vector_command`), and the TypeScript
and Swift connectors build the same generic commands from the registry keys.

The same file holds `scenarios`: one scenario, `host-defined-block`, in which a host appends its own definition `example.kanban-card@1` (operation 131), creates a card (129), places it at the root (128), writes its title and its `status` register, creates an official paragraph, places it in the `notes` slot of the card, and sets two block styles of it (a `positive_decimal` value and an enum value). Each step records the host command bytes, the created identities, the outbound change, and the state hash of a real commit of the reference; the scenario records the final snapshot, the texts, and the registry keys. Every surface replays the host command bytes and compares all of them by value, then a replica in delivery order, a replica in reverse order, and a runtime restored from the snapshot must hold the same state. The oracle checks the bytes with its own grammar, admits the final snapshot, recomputes the registry keys and the hash of the definition inside the 131, derives the created identities from the creating operations, and rebuilds the texts from the snapshot. The state hashes of the intermediate commits and the correspondence between a host command and its change are pinned by the six replays, not by the oracle. The scenario also records `reads`: read queries (`read-query`, wire-protocol.cddl) with the view bytes that the reference returned at the final state. Every surface must return the same bytes for each query, and the oracle computes each view from the recorded snapshot alone (tools/oracle/reads.py): the fields from the envelope and its definition, the lifecycle and the children from the placement states, the text from its own RText model, and the comment from the canonical thread. A second list, `read_scenarios`, holds scenarios that record commands and reads only. `read-coverage` covers what the first scenario does not reach: a root text with an inline atom, a dataset with a map field, a table view with a reference, a tombstoned and a detached component, and a resolved comment with a reply. `read-concurrency` is built from two actors: a step is a host command of the author or, with the key `remote_change_cbor_hex`, a change of the remote actor (`remote_actor_id_hex`) that the author applies. Its reads hold registers and a comment status with concurrent candidates, a thread whose display order differs from the order of its operation identities, three children of one slot, a deleted inline atom, a cleared map key, a comment on an empty range, a text that starts with U+FEFF, an integer below -2^63, and a value nested 40 arrays deep.

`catalog-parity-v1-goldens.json` (RM8a; ADR-0023 section 7 and ADR-0024 decisions 1 to 5) pins
fifty-one multi-actor concurrent conformance families covering the entire predefined block
catalog at Plate.js parity: all twenty-four official component definitions, all four inline atom
kinds (`core.mention`, `core.date`, `core.inline-equation`, `core.footnote-reference`), all fourteen
official text marks (`core.bold` through `core.link`), all four block styles (`text_align`,
`line_height`, `indent`, `text_indent`), and five cross-cutting scenarios (capabilities and media, scope policy and uniqueness, concurrent comments
with status antichains, custom `131` manifests under `core.generic.v1`, and
`cross-flat-list-ordinals-v1` covering `ADR-0023` Decision 3 `L1`–`L3` flat-list numbering,
`list_restart`, `list_levels`, and non-task `checked` rules). Each family records an explicit 3- or 4-change history across 2 or
3 actors (`32` families with `N=3` and `19` with `N=4`, totaling `648` `N!` delivery permutations
with causal dependency edges and concurrent branches), its expected canonical state bytes,
`kernel_state_hash`, `snapshot_blob_hex`, `snapshot_blob_hash`, canonical `reads` exercising all
eight `ReadQuery` tags `1..=8`, plus `table_projections` (`TableProjection v1`), `chart_projections`
(`ChartProjection v1`), and `chart_projection_errors` (ADR-0023 rule `V2`, `InvalidRange` /
`ARCA_STATUS_INVALID_RANGE`). The histories live in
`runtime/crates/collab-conformance/src/regenerate/catalog_parity.rs` and are emitted by
`regenerate.rs`.

`block-kernel-v4-goldens.json` (ADR-0018, ADR-0021) pins sixteen canonical-state
cases with their snapshot blobs, component registries, and text projections, seven
changes, nine frame scenarios and twenty-two typed snapshot admission rejections. The case
`comments-v4` (RM4.8) holds one comment thread with three messages of three actors and two
concurrent status candidates, and eight of the rejections are mutations of that thread: an
identity that no message derives, unsorted messages, comparable status candidates, a reply that
does not follow the thread, an operation that the actor clock does not cover, a thread that
does not follow the creator of its text, an end anchor on another text, and anchors on a text that
the snapshot does not hold. Derived
identities (ADR-0022 decision 2.1) forbid a fabricated component or text
identity, so every case is an explicit, deterministic change history executed
through the reference runtime (RM4.5 R2b, planner ruling K1): fixed actors, an
explicit sequence and explicit dependencies for every step, and generic
operations (131, 129, 130, 128, and the text operations) for generic content.
The histories are code, in `runtime/crates/collab-conformance/src/regenerate/histories.rs`;
`regenerate.rs` builds every file from them, and
`kernel_cases_equal_their_history_descriptions` fails when a case drifts from its
description. Nothing is migrated from a pin.

- `empty-v4`: a new runtime over the official registry.
- `populated-conflict-v4`: actor 0x01 creates a score dataset (a `core.dataset@1`
  component of the `core.dataset.v3` profile, by operation 129) and actors 0x02 and
  0xff, each having applied only that change, write one cell concurrently (operation
  130 on the `cells` field), so the cell register holds two candidates.
- `snapshot-tail-v4`: the same shape over actors 0x03, 0x04, and 0xfa, built as the
  snapshot of the prefix plus the tail change applied to the restored runtime.
- `placed-hierarchy-and-lifecycle-v4`: the example container (an official
  paragraph retyped, with the `children` and `aside` slots of the removed heading
  model) appended by operation 131, three containers and three paragraphs created
  by 129 and placed, and then attach, move into a slot, detach, tombstone with a
  cascade, restore with the cascade re-attached, and a concurrent move that creates
  a placement cycle (recorded as `CycleDetected`), an attach into the aside slot, and
  a heading created and attached by the last actor.
- `placed-inverted-anchors-v4` (RM4.6 P2, BK2): three paragraphs placed at the root, then
  a move of the first with its anchors inverted (before is the last sibling, after is
  the second), which lands it immediately after `before` (ADR-0022 decision 8.2), and a
  concurrent move of the last paragraph to the front by a second actor.
- `placed-restore-cascade-families-v4` (RM4.6 P2, BK6 and ADR-0023 rules F1 to F4): a
  table, two columns, a row, and a paragraph in each cell (the slot family `cell`, keyed
  by a column attached in `columns`; the column and the row are not root placeable),
  appended by operation 131; a tombstone of the row (the cascade reaches the family
  children) followed by its restore (the cascade returns them in their prior families),
  and a concurrent tombstone of the second column and detach of the first cell.
- `placed-root-placeable-refusal-v4` (RM4.6 P2, ADR-0022 decision 8.2 row 1): a column
  (not root placeable) and a root `Attach` of it that a remote peer authored, which the
  local rules refuse. The reducer skips it and records `SlotConstraintViolation`; the
  column stays `Detached`.
- `placed-concurrent-undo-redo-v4` (RM4.6 P2): four paragraphs placed by one actor, two
  concurrent moves of the first by two actors, and a concurrent tombstone of the third
  by a fourth. Every delivery order of the four changes reaches one canonical state; the
  orders that deliver a lower OperationId late make the incremental reducer undo and redo
  a suffix.
- `generic-conflict-v4`: a paragraph and a heading (level 1) created by 129 and
  attached by 128; two concurrent actors write the heading level (2 and 5) and
  insert different text into the paragraph, so the level register holds two
  candidates, the greater OperationId (actor 0xfe) is visible, and the text holds
  two concurrent runs.
- `supported-profile-aliases-v4`: alias definitions of the three executed profiles
  appended by operation 131 of three actors (the third depends on the first two),
  and two components created by operation 129 under appended keys: an alias heading
  and an alias dataset (`example.dataset@1`, a `core.dataset.v3` alias whose cells
  are generic registers).
- `multi-head-v4`: two heads, from two concurrent appends applied by a third actor;
  it carries the frontier hash over its heads in their stored order.
- `inline-atoms-v4` (RM4.7 T2, ADR-0024 decision 1): actor 0x07 creates a root text and types
  "ab", a literal U+FFFC, and "cd" (the typed scalar is ordinary text and has no `inlines` entry),
  then inserts a mention (with a label) at the gap after "ab" and a date after the mention
  (operation 35 each), then deletes the date (the deleted atom keeps its entry); actor 0x08, having
  applied only the first change, concurrently inserts an inline equation at the gap of the mention.
  The case is the one that holds the `inlines` key of the canonical text: three entries sorted by
  OperationId, each naming a run of one U+FFFC scalar, and one deletion.
- `rtext-order-h0-v4` (RM4.7 review fix, X2, planner addition, SPEC-005 sections 7 and 8.2): the history H0,
  the smallest honest history that an AtomId-ranked rebuild orders differently from a live replica: a step by
  actor 100 creates the empty root text, then seven typed inserts by seven actors (v 4, w 5, u 2, p 3, q 1,
  x 6, y 7 are the actor identities): v and w concurrently into the empty text; u and p after v, each having
  applied v; q between v and w, having applied both; x between u and p, having applied v, u, and p; y between
  u and q, having applied v, w, u, and q. The text by SPEC-005 8.2 is `vuyxpqw` (derived by hand in the
  description of the history in `regenerate/histories.rs`); an AtomId-ranked rebuild gives `vuxypqw`. Seven
  inserts is the minimum for the shape: it needs a parent (u) with two right children (x and y) whose right
  origins (p and q) differ, the common ancestor (v) of those two origins, different from START and from u, and
  a right origin (w) of one of the children of v that lies outside the subtree of v. The first step is
  delivered first and every permutation of the other seven (5,040 orders) must reach one canonical state.
- `rtext-order-h1-v4` (RM4.7 review fix, X2, SPEC-005 sections 7 and 8.2): the history H1 of the RM4.7
  review, eight steps by eight actors (the numbers E 10, Z 11, W 12, Q 1, P0 2, P 3, X 20, Y 21 are the actor
  identities), each one typed insert at a gap of the text that its actor sees, so every origin is honest. A
  replica restored from a snapshot ordered this text as `Z0XYPQWE` where a replica that applied the changes
  live read `Z0YXPQWE`, which is the text by SPEC-005 8.2 (derived by hand in the history's description in
  `regenerate/histories.rs`): at the right children of P0 the later right origin (Q, for Y) comes first although
  the AtomId of X is the lower. The first step is delivered first and every permutation of the other seven
  (5,040 orders) must reach one canonical state.
- `rtext-order-v4` (RM4.7 T3a, SPEC-005 sections 8, 10, 11, and 13, ADR-0024 decisions 1 and 4): two root
  texts that give the oracle an RText reference to verify, six steps of six actors (so every delivery order
  is 720 permutations). Text `order` ("abcdef"): actors 0xf0, 0x0c, and 0x21 concurrently insert "LONG" (a
  multi-scalar run), "Y", and "Z" at the one gap between "c" and "d"; actor 0x0e concurrently deletes "cde",
  so the three inserts sit inside the deleted range and survive (section 10.1); actor 0x20, having applied
  the insert of 0xf0, inserts "!" into the interior of "LONG" and splits that run (visible text
  `abYZLO!NGf`). Text `marks` ("\u00e9\U0001F44Bbcdefgh", a two-byte scalar and a non-BMP scalar before
  every mark, so the scalar, UTF-8, and UTF-16 indexes all differ) ends with two inline atoms, a mention and
  a date that the same change deletes. The colors give the CO2 shape of ADR-0024 decision 4: 0xf0 sets red,
  0x20 (having applied that) sets blue over a range that dominates part of red although red has the greater
  OperationId, and 0x21 sets green concurrently; 0x20 also clears the bold that 0xf0 set (a Clear that
  follows the Set wins although its OperationId is smaller); 0x0c sets a Fixed underline and an Expanding
  italic, and 0x0e concurrently inserts text at the two gaps where those spans begin and end.

Every case and every snapshot of `binary-v1-goldens.json` also carries `text_projections` (RM4.7 T3a): a
list, sorted by text id, with one object per text of the state, with the keys `inline_atoms`, `marks`,
`text_id` (hexadecimal), and `visible_text`. `marks` maps every mark key that the text holds, empty ones
included, to a list of `[start, end, value]` in UTF-16 code units, where `value` is a node of the codec JSON
convention (`{"uint": "5"}`, `{"text": ".."}`, `{"array": [..]}`, `{"map": [[key, value], ..]}`) extended by
`{"bool": true}` and `{"null": true}`. `inline_atoms` lists every inline atom sorted by OperationId, each as
`{"kind", "operation_id": [actor_hex, sequence, index], "visible_utf16_index"}` with `null` for a deleted
atom. The regenerator takes all of it from the Rust reference (`visible_text`, `projected_mark_ranges`, which
answers in scalar indexes and is converted here, and `inline_atoms`); the oracle never reads that code and
recomputes the same values from the canonical state of each blob.

The seven changes are the single-operation changes of one actor after a setup
change: attach, move, detach, tombstone, and restore (one operation 128 each), and
the creation of a `core.paragraph@1` and of a `core.heading@1` with level 2 (one
operation 129 each, carrying the identities that the creation derives). The nine
frames are built from their scenario: the ClientHello advertises the executed
state-profile set (rule H1), the ServerHello the profiles of the room's registry
(rule H5) and the kernel state hash of the placed hierarchy, and the registry
mismatch Nack the SHA-256 of the official file. The twenty-two rejections are
mutations of the rebuilt cases or carrier snapshots, each checked against its
class (the RM4.7 T2 `inline-entry-names-an-ordinary-run-v4`: the first `inlines`
entry of `inline-atoms-v4` is rewritten to name the ordinary run that holds "ab", `Structural`; and, since the RM4.7 review fix (X3), `text-run-origins-swapped-v4`: the first run of the text of `rtext-order-h1-v4` whose two origins are atoms has them swapped, so its left origin no longer precedes its right origin (SPEC-005 section 5.1), `Structural`): five edits of the placed state (reversed log, unknown component, uncovered
operation, mismatched lifecycle state, orphan root binding), an unregistered
definition on the populated-conflict case, the `unsupported-profile-v4` carrier
(a current-shape snapshot whose unsupported profile arrives through a carrier
change with a recomputed definition hash), the two placed-base clock mutations
(`uncovered-dependency-placed-v4` and `self-dependency-cycle-placed-v4`), the
three registry rejections (`duplicate-key-without-diagnostic-v4`,
`core-type-outside-official-v4`, and `wrong-definition-hash-v4`), and the eight
`comments-v4` thread rejections added in RM4.8.

`snapshot-rejections.json` names twelve invalid snapshots derived from the
`empty-v4` and `populated-conflict-v4` cases of `block-kernel-v4-goldens.json`.
Each entry names its mutation and expected error. The blobs themselves are
derived from the base by the mutation, not stored.

`authoring-profile-v1-goldens.json` fixes the R0 transaction-ID producer profile
and optional undo metadata encoding.

```text
case-id/
  initial.snapshot.cbor
  commands.json
  changes/
    change-01.cbor
    change-02.cbor
  expected.json
  expected.state-hash
```

Larger future fixtures SHOULD use one directory per case with the layout
above. Binary fixtures MUST be generated once by the reference implementation,
independently checked by `tools/oracle/verify.py`, reviewed, then consumed
unchanged by Rust, C ABI and WASM tests.

## Connector digest pin

`connector-digests-v1.json` holds the 29 F1 connector digests (`id`, `kind`,
`visibleText`, `stateHashHex`): 9 `text-v1`, 5 `replication-v1`, and 15
`binary-v1-*` entries. Its values are cross-surface agreement pins produced by
the Rust reference implementation. Every surface asserts its computed digests
by value against this file, and no test writes it:

| Surface | Assertion |
|---|---|
| `collab-conformance` | `f1_connector_conformance_vector_runner_produces_canonical_digests` equals `pinned_connector_digests()` |
| `collab-ffi` | `f1_c_abi_drives_abstract_text_and_replication_vectors_with_identical_hashes` |
| `collab-wasm` | `f1_wasm_drives_abstract_text_and_replication_vectors_with_identical_hashes` |
| `connectors/typescript` | Node CJS, Browser ESM, Web Worker, and the bundled browser build, each `deepEqual` to the pin |
| `connectors/react` | `F1 cross-language conformance vector runner` `deepEqual` to the pin |
| `connectors/swiftui` | `F1ConformanceVectorRunnerTests` equal to the pin |
| `tools/run_conformance_vectors.py` | every surface, including the Rust reference, equal to the pin |

Since RM4.7 T3b the oracle verifies all 29 digests from the post-state behind
each one, which `connector-digest-states-v1.json` records (see the section on
state-anchored verification below): the state hash is recomputed from the blob and
the visible text from the text that the digest names. The digest of the undo vector
pairs two states (see that section). Changing the file is a reviewed regeneration
recorded in the remediation brief, never a side effect of a test run.

## State-anchored verification (RM4.7 T3b)

The oracle does not re-author a command. For every replay vector and every connector
digest the regenerator records the snapshot that the Rust reference reaches, and the
oracle (a) admits that snapshot with every admission rule it has, (b) recomputes the
kernel state hash from the canonical state bytes and compares it with the pin, (c)
rebuilds every text with `tools/oracle/rtext.py` and compares the visible text, the
mark ranges in UTF-16, and the inline atoms with the recorded `text_projections`, and
(d) derives the head side of every run from causality (SPEC-005 section 6.1) and
requires it to equal the stored side. What stays unverified is the lowering of a
command into operations: it is checked only through these outcomes, that is, through
the state that the command leaves, and not by authoring the same change again.

The recorded fields (written only by the regenerator, in
`runtime/crates/collab-conformance/src/regenerate.rs`):

| Where | Fields |
|---|---|
| `binary-v1-goldens.json`, each `command_vectors.cases` entry and each `undo_vectors[].<step>` entry | `post_snapshot_blob_hex` and `post_text_projections`, for the state whose hash `post_kernel_state_hash` pins |
| `binary-v1-goldens.json`, `transaction_lifecycle` and `anchor_vectors` (entries that pin several hashes) | for each pinned hash `<pin>`: `<pin>_snapshot_blob_hex` and `<pin>_text_projections` (`initial_kernel_state_hash`, `post_commit_kernel_state_hash`, and `post_followup_kernel_state_hash`; `base_kernel_state_hash`, `post_insert_kernel_state_hash`, and `post_delete_kernel_state_hash`) |
| `connector-digest-states-v1.json` | `{ "format_version", "kind", "note", "states": [ { "id", "kind", "snapshot_blob_hex", "visible_text_id", "text_projections" } ] }`, one entry per digest of `connector-digests-v1.json`, in the same order, produced by the runner that computes the digests; `visible_text_id` is `null` for the state that holds no text; every digest pins one state, so there is no second state per entry (RM4.7 review fix, X7) |
| `rtext-differential-v1.json` | `{ "format_version", "kind", "note", "generator", "seed_base", "parameters", "histories": [ { "seed", "snapshot_blob_hex", "kernel_state_hash", "text_projections" } ], "distinct_actor_family": { "note", "generator", "seed_base", "parameters", "minimum_with_right_slot_order_unlike_atom_id_order", "with_right_slot_order_unlike_atom_id_order", "histories": [ the same entries ] } }` |

Before it writes a post-state the regenerator admits the blob and requires its state
hash to equal the hash that the vector pins (so a blob taken one step early or late
cannot be filed under a pin) and the projections of the restored blob to equal those of
the live runtime.

What each replay family now verifies:

- `command_vectors`: the post-state blob of each command is the base plus one change
  (the actor clock of the post-state is exactly the clock of the base snapshot and the
  ChangeId that the command's canonical bytes give), its kernel state hash equals
  `post_kernel_state_hash`, and its texts equal the recorded projections. The vector
  `create-text-comment` is verified the same way. For every command vector the oracle also
  recomputes the comment threads of the post-state from the base and from the operations 80
  of the command's change (the identity derived from the operation, the anchor, one status
  candidate and one message identified by the operation) and compares them as canonical
  bytes.
- `transaction_lifecycle`: the three recorded states (the empty runtime, the state after
  the commit, and the state after the follow-up) have the clocks `{}`, `{committed}`, and
  `{committed, followup}`, the hash of each equals its pin, and `post_commit_visible_text`
  and `post_followup_visible_text` equal the oracle's visible text of the vector's text.
- `anchor_vectors`: the three recorded states (the base, after the concurrent insert, after
  the concurrent delete) have the clocks that their names say. The four anchors of the
  vector are decoded from their bytes and resolved in each state with
  `rtext.resolve_anchor`, and the four indexes equal `initial_resolved`,
  `post_insert_resolved`, and `post_delete_resolved`; the visible texts equal the pinned ones.
- `undo_vectors`: each of the five steps is one more change on the earlier ones (the clock
  is cumulative), its hash equals its pin, and `post_visible_text` of the undo step equals
  the oracle's visible text of the state after the undo.
- `connector-digests-v1.json#digests`: for each of the 29 digests the recorded state is
  admitted, its recomputed kernel state hash equals `stateHashHex`, and the oracle's visible
  text of the text named by `visible_text_id` equals `visibleText`. The recorded state is also
  the very state (the same bytes) of the replay vector that the digest is named after. The
  digest of `selective-insertion-undo-and-rejections-v1` pins one state since the RM4.7 review fix
  (X7): the state after the later delete, whose text is `Hello`, for the visible text and for the
  state hash (it used to pair the text after the undo, `Hello world`, with the hash after the
  later delete). The text after the undo stays the vector's own `post_visible_text` of the undo step.
- `text-v1-cases.json` and `replication-v1-cases.json`: every `expected` field is computed
  from the final state of the digest of the same id (`tools/oracle/cases.py`) and compared
  with the hand-written value; the table below lists how.
- `rtext-differential-v1.json` (family `rtext-differential`, 120 items): for each history the
  oracle admits the blob, recomputes the kernel state hash, derives every head side, rebuilds the
  text, and compares its visible text, mark ranges, and inline atoms with the projections that the
  Rust reference gave.

### The RText differential (`rtext-differential-v1.json`)

120 seeded histories of one root text, each authored by 3 to 5 actors with one `DocumentRuntime` each.
Every operation is authored against that actor's own replica view; views are brought together only at
seeded points (a full synchronization that opens an epoch, and a pairwise exchange in which one actor takes
what another has seen, in one direction or in both), so operations are concurrent in batches. The mix has
single-scalar and multi-scalar inserts (including non-BMP, three-byte, and two-byte scalars), inserts at a
gap that the epoch chose (the contended gap), inserts right after an insertion that the actor has seen (the
shape that gives right siblings of different right origins), deletions of random visible ranges and of
ranges around the chosen gap, and two `core.color` marks per history. At the end every change is delivered
to one observer replica in a seeded shuffled order, and the observer's state must equal the state of a
replica that applied the changes in authoring order. The file stores, per history, the seed (`seed_base + i`),
the observer's snapshot blob, its kernel state hash, and the text projections that the Rust reference gives.
The generator is xorshift64* with a fixed seed constant and ordered maps only, and its final parameters are
recorded in the file; a dry run of the regenerator after a write reports 0 changed files.

The regenerator measures what the 120 histories show about SPEC-005 section 8.2, from the final canonical text
state of the Rust reference (`collab_text::decode_canonical_text`: the parent of a head is its right origin
for a Left run and its left origin for a Right run) and from the generator's own record of what each author
had seen: at least 20 histories must hold a slot with right-side siblings whose right origins differ, at least
20 a slot with three or more pairwise concurrent heads, and at least 40 percent of the inserts must land at a
gap (a left origin) that another actor also inserts into inside the same epoch. If a threshold is not met the
generator parameters change and the assertion does not. Before the 120 histories are measured the inspection
runs on controls, so that it cannot pass vacuously: `rtext-order-v4` must show right siblings of different
right origins and three concurrent heads at one slot, three actors that append at the end of one text must show
three concurrent heads with equal right origins, and two such actors must show neither.

The file holds a second family since the RM4.7 review fix (X2), `distinct_actor_family`: 80 histories of 8 to 10
operations in which every operation is authored by its own actor, with a random causal view (a random down-set
of the earlier operations), each one typed insert at a gap of the text that its actor sees. The family exists for
the right-side slots whose order by SPEC-005 8.2 (the later right origin first, then the lower AtomId) differs
from the order by ascending AtomId, which an AtomId-ranked order gets wrong (H1 is such a shape). A plain
generator reaches that shape in a few histories of a hundred, so the family uses a concurrent prefix (2 or 3
operations that have seen only the creation and insert before the first scalar), a hot slot (a later operation
inserts right after the first scalar of the prefix, in the order of the complete state, with probability 0.7),
and views that always hold the creation and the hot scalar; every origin stays honest. The regenerator counts,
from the final Rust state of each history, the histories that hold such a slot and refuses a file in which fewer
than 30 of the 80 do; the oracle counts them again in its own model (`RText.has_right_slot_unlike_atom_id_order`)
and requires at least 30 and the same number. Before the 80 histories are measured the inspection runs on
controls: `rtext-order-h1-v4` must show such a slot and three appenders at the end of one text must not.

`rtext-order-v4` carries the same shape by hand (SPEC-005 section 8.2 with different right origins): after Y
and Z are inserted concurrently at one gap (Y before Z by AtomId), an actor that has seen only Y inserts V after
Y (left origin Y, right origin d), and an actor that has seen Y and Z inserts W between Y and Z (left origin Y,
right origin Z). V and W are concurrent right children of Y; the right origin d occurs after Z, so V is
traversed first although its AtomId is the greater, and the visible text of `order` is `abYVWZLO!NGf`. The
case has eight steps; the first is delivered first and every permutation of the other seven (5,040 orders) must
reach one canonical state.

How each `expected` field is verified (a field outside this table fails the family, so a new
field cannot pass unchecked):

| Field (cases) | Verified how |
|---|---|
| `visible_text` (text-v1) | the oracle's visible text of the digest state |
| `forbidden_substrings` | none of them occurs in the oracle's visible text |
| `contiguous_runs` | they are exactly the texts that the branches insert; each is one run of the state whose scalars are consecutive in the complete order, tombstones included |
| `deleted_text` | the scalars of the deleted atoms in the complete order |
| `insert_survives` | every text that a branch inserts is a run of its actor with no deleted atom |
| `resolved_scalar_indexes` | each named anchor is placed in the gap of the initial text that the case describes (the scalar before and the scalar after), and `rtext.resolve_anchor` gives the index |
| `bold_ranges_scalars` | `rtext.mark_ranges("core.bold")` in scalars, with the value of the setup mark |
| `utf8_bytes`, `utf16_code_units`, `unicode_scalars`, `scalar_boundaries` | the length of the oracle's visible text and of each prefix in each unit |
| `change_applied_count` | the changes of the branch actors in the actor clock of the final state |
| `grapheme_count_is_not_normative` | documentary flag: it must be `true`; no quantity |
| `final_applied` (replication) | each labelled change is in the actor clock under its actor and sequence, with the dependencies that the case names, in causal order |
| `accepted_once` | the actor clock holds exactly one change |
| `canonical`, `quarantined` | the accepted change of the forked clock key has the lower (or higher) ChangeId than the one quarantined change, and the labels follow |
| `frontier_size` | the number of heads |
| `frontier` | one head, whose dependencies are as many accepted changes as the barrier names and none of which depends on another |
| `component_state_unchanged` | the final state holds no component, so none was changed |
| `after_first_arrival`, `duplicate_is_noop`, `diagnostic`, `same_canonical_state_hash` | outcome not derivable from the final state (a per-delivery outcome, a comparison across delivery orders, the name of a diagnostic) |

A case counts as verified only when every derivable field matched and at least the visible text
or the accepted set was derivable.

## Independent verification (`tools/oracle`)

`python3 tools/oracle/verify.py` is the independent golden oracle. It uses only
the Python standard library, imports no runtime or connector code, and starts no
subprocess. It recomputes every value it can from bytes: strict CBOR decoding
under the contract profiles (SPEC-002 section 15), closed-world grammar and
admission checks against the CDDL rules and the Rust admission order, canonical
re-encoding, and domain-separated SHA-256 identities read from the
`hash_domains` section of `schemas/contract-versions.json`. It never returns an
expected hash as an actual value.

The report keeps five categories apart: golden items (byte fixtures and their
pins), abstract items (no bytes to recompute yet), shape checks (the digest pin
structure), self-probes (inputs written from the rule text), and fuzz seeds.
A golden item is not counted as verified by a self-probe, and the reverse.

What the golden items verify:

- `binary-v1-goldens.json`: the codec literals and rejections; the change body
  and its ChangeId; the change-set hash; the blob, kernel state, frontier, and view
  hashes of both snapshots. Since RM4.7 T3a the view hash of the populated snapshot
  is recomputed too: it is the SHA-256 of the view-hash domain over the canonical CBOR
  array of `[text_id, visible_text]` pairs in TextId order
  (`hash_domains.view-hash.preimage`), and the visible text is the oracle's own RText.
  Since RM4.7 T3b the command, transaction, anchor, and undo post-state hashes are recomputed from
  the post-state snapshots that the regenerator records (see the section on state-anchored
  verification); the oracle does not re-author the commands.
- `contract-goldens.json`: every operation, frame, and standalone anchor is
  grammar-valid, canonical (its bytes re-encode identically), and tag-matched
  (its tag or name matches the decoded value). The operation 131 golden is admitted
  by the definition grammar, and its recomputed definition hash is an entry of
  `supported-profile-aliases-v4`. The client-hello and server-hello goldens carry
  the SHA-256 of the official file and the state-profile set of O; the thin-session
  and reapply-plan frames (tags `14..=20`, `24`, and `25`) additionally check the official
  `registry-keys` payload on `server-open`, canonical `host-command` bytes on `command-request`,
  canonical `patch-list` and `created-identities` bytes on `command-response` and `patch-push`,
  canonical `read-query` bytes on `read-request`, canonical `change-body` or `host-command` bytes
  on `plan-reapply-request`, and canonical `successor-reapply-plan` bytes on `plan-reapply-response`.
- `contract-rejections.json`: all 47 cases, with the rejection layer and error
  class compared exactly. The five generic-operation cases (rule G3) are decided from
  their bytes by the oracle: a change with no dependencies has an empty causal past, so
  its 129 sees only the official registry and the earlier operations 131 of the change, and
  a 130 on a component that the same change created under an official definition is checked
  against that definition's fields (rules P2 to P6).
- `block-kernel-v4-goldens.json`: the sixteen canonical states (blob, kernel state,
  registry state, and registry hash, which is the SHA-256 of the official file),
  including the multi-head case, whose frontier hash is recomputed from its heads
  in stored order (a swapped preimage and a swapped canonical state are refused),
  with the derived identities of every generic component (ComponentId, owned
  TextIds, the owned set, and the root ownership; see the admission rules below);
  the placement and creation changes (the two creations recompute their derived
  identities); the handshake frame scenarios, with their semantic fields (the
  ClientHello carries the executed set, the ServerHello the profiles of O); and
  the twenty-two rejections, all verified (the five placement and ownership rejections,
  including `mismatched-placement-states-v4` since RM4.6 P2; unregistered definition;
  unsupported profile; the two placed-base rejections; the three registry rejections;
  since RM4.7 T2 `inline-entry-names-an-ordinary-run-v4`; since the RM4.7 review fix
  `text-run-origins-swapped-v4`, which the oracle's RText model decides by `precedes`;
  and the eight `comments-v4` thread rejections added in RM4.8). The oracle reads `inline-atoms-v4` from the
  canonical state bytes alone: three entries of the kinds mention, date, and inline equation in
  OperationId order, each naming a run of exactly one U+FFFC scalar, a typed U+FFFC inside an
  ordinary run with no entry, and the date as the one deletion.
  Since RM4.6 P2 the oracle recomputes `(states, diagnostics)` of every placement log
  with its own naive batch reducer (`tools/oracle/reducer.py`: Kahn's algorithm with
  minimum-OperationId tie-breaking over a breadth-first happens-before, the rules of
  ADR-0022 decisions 8.2 to 8.4 and ADR-0023 rules F1 to F4 applied on a fresh state) and
  requires the claimed states and diagnostics to equal them; the rule probes of
  `placement-reducer-probes` exercise each row of the anchor table, each Restore rule,
  each family rule, and root placement. A dependency cycle in the actor clock of a
  snapshot is the wrapper's `InvalidSnapshot` with the invariant `actor_clock`, with or
  without a placement log (planner ruling 6 of RM4.6 P2; the interim
  `InvalidComponentPlacement` class of the placed base is gone).
- `catalog-parity-v1-goldens.json` (RM8a, Rule G2, 51 families / 648 permutations): verified by
  `tools/oracle/catalog_replay.py`, an independent pure-Python standard-library `ChangeBody`
  reducer that builds state strictly from `(document_id, scope_id, [change_bytes...])` — never
  reading `snapshot_blob_hex` or `canonical_state_hex` to construct state. For every family and
  every `N!` delivery permutation (with pending-dependency buffering), `catalog_replay.py` reduces
  the causal change graph, appended registry definitions (op 131), generic components and register
  antichains (ops 129 and 130), placement log and diagnostics via `reducer.py` (op 128), root texts
  and RText runs/head-sides/deletions/marks/inlines (ops 32 to 36), and comment threads (ops 80 to
  82), re-encodes the canonical state from scratch, asserts byte equality with
  `canonical_state_hex`, recomputes `kernel_state_hash` and `snapshot_blob_hash` with full snapshot
  admission, recomputes every `ReadQuery` (`1..=8`) view via `reads.py`, verifies every
  `TableProjection v1`, `ChartProjection v1`, and rule `V2` chart projection error, and runs
  deterministic TOC outline, ADR-0023 flat-list ordinal, plain-text policy, local-field omission,
  and slot-constraint / table merge-split probes.
- `component-registry-official.json`: the file's SHA-256 against its pin, the
  pinned key set, the definition grammar of each of the 24 definitions, the fields, slots, and
  root placement flag of each `core.generic.v1` definition against the table of ADR-0023
  decision 1 restated in `tools/oracle/catalog.py`, the official value of `empty-v4` against the
  SHA-256 of the file, the shape of
  `core.dataset@1` (a `core.dataset.v3` definition: the immutable required
  `columns` register, the `cells` profile map with its 266 byte key and its text or
  signed 64-bit integer value) and of the table and chart views (`core.derived-view.v1`
  definitions with the immutable `source` reference to `core.dataset@1`), and the shape of
  the official text blocks (`core.paragraph@1` and `core.heading@1` are
  `core.generic.v1` definitions with no slots, one rich owned text, generic command
  names only, and for the heading a required mutable integer level of 1 to 6).
- `text-projections` (golden family, RM4.7 T3a, 29 items): for every block-kernel case and every
  binary-v1 snapshot, each text is rebuilt by `tools/oracle/rtext.py` from the canonical state of its blob
  alone (the runs with their `head_side`, the deletions, the marks with their anchors, and the `inlines`, and
  the happens-before of the actor clock of the snapshot through the oracle's own breadth-first search), and
  its visible text, the UTF-16 ranges of every mark key, and the position of every inline atom are compared
  with the `text_projections` that the regenerator took from the Rust reference. Each text is one item; a
  source without the field, a text without an expectation, and an expectation without a text each fail, so
  no text is skipped silently. Each text is also checked twice inside the oracle: the in-order traversal of
  the logical tree equals the sort of every atom by the pairwise comparison `precedes`. The mark winners of
  these states (ADR-0024 decision 4: the causally maximal covering span with the greatest OperationId, a
  Clear leaving no value, adjacent equal values merged), the Fixed and Expanding boundaries, the anchor
  resolution at a gap that holds concurrent text, the collapsed range, and the inline atom positions are
  therefore verified by recomputation for these states. Since RM4.7 T3b the same comparison also covers
  every recorded post-state and every digest state, and each text is checked a third time: the head side
  that the state stores for every run must equal the side that SPEC-005 section 6.1 derives from the
  causal prepare version of the run (`RText.check_head_sides`). The oracle replays no change: the
  delivery, pending, and fork cases are verified from their final state (see the table of expected
  fields).
- `rtext-rule-probes` (self-probes, RM4.7 T3a, 39 probes): synthetic states built in Python, written from
  SPEC-005 sections 6, 8, 10, 11, 12, and 13, ADR-0010, and ADR-0024 decisions 1 and 4, compared with
  strings, indexes, and ranges derived by hand, never with the Rust reference: `head_side` 0 and 1; left
  siblings ascending by AtomId (actor, sequence, index); right siblings with equal right origins by AtomId
  and with different right origins (the later right origin first, against the AtomId order, and with right
  origins that are themselves ordered by a sibling rule); concurrent runs at one gap never interleaving in
  any listing order; a run split by a later insert; a delete that spares a concurrent insert inside its
  range (section 10.1), is idempotent, and leaves tombstones in place; anchors BeforeConcurrent and
  AfterConcurrent around an insert in their gap, at the sentinels, and next to a deleted atom; the collapsed
  range of section 11 (Fixed and Expanding) and crossed endpoints in different gaps; the mark winner (a
  causal successor with the smaller id, a concurrent pair, the greatest id causally dominated, a Clear after
  a Set, a concurrent Clear with the smaller and with the greater id, adjacent equal values merged, Fixed,
  Expanding, and Explicit boundaries at concurrent inserts); a typed U+FFFC without an `inlines` entry; the
  index of an inline atom and `null` for a deleted one; UTF-16 and UTF-8 prefix lengths and the UTF-16
  conversion of mark boundaries and inline indexes after a non-BMP scalar; the typed errors (an origin
  cycle in the right origins and in the parents, a scalar count, an unknown atom, a duplicate run, invalid
  UTF-8, an invalid `head_side`); the comparator as a strict total order (irreflexive, antisymmetric,
  transitive) and independent of the listing order of the runs; the traversal equal to the sort by
  `precedes`; a run of 20,000 scalars and a chain of 3,000 runs without recursion; the two concurrent first
  inserts into an empty text; and the view hash binding every visible scalar and the text identity. The
  right-sibling rule with different right origins and the typed errors have no golden state that exercises
  them (the goldens hold no such pair), so these probes are their only coverage.
- `rtext-head-side-probes` (self-probes, RM4.7 T3b, 12 probes): the derivation of the side of a head
  from SPEC-005 section 6.1, with synthetic states and expected sides derived by hand: a head is a right
  child of its left origin when that atom has no ordinary right-side child in the causal prepare
  version, and a left child of the right origin otherwise; a left origin inside a run always has its
  implicit chain child, whatever the causal relation, and the last scalar of a run has none; a right child
  that is concurrent with the run does not count (even though the final tree holds it), and one that
  happens before the run does count; the operations of one change are ordered by index; the terminal
  sentinel is not a right child of START; a left child of the left origin and a right child of another
  atom do not count; a stored side that differs from the derived one is the typed error `head side
  mismatch`; and a candidate right child with no causal relation is refused.
- `patch-list-shape-probes` (self-probes, RM4.5 R3): every kind 0 to 11 of the patch list
  (ADR-0022 decision 9) has one accepted shape, the flat encoding of ADR-0011 is refused
  for every kind, each malformed payload is refused, and a kind above 11 is tolerated
  whatever its payload (rule P-U). Every `patches_cbor_hex` of the binary-v1 vectors is also
  checked against the same grammar.
- `frame-and-change-rule-probes` (RM4.5 R3): the removed operation tags 96 and 112 to 115
  are refused as unknown tags whatever their payload, and operation 80 has five elements,
  no identity, and exactly one message (a leading identifier, a missing field, a two-text
  anchor, an empty message, a status of 2, and the retired list of messages are each
  refused). Operations 81 and 82 are probed the same way (a missing message, a short
  identifier, an empty body, a status of 2, and an extra element are each refused). Since RM4.7 T1 it also probes the mark
  catalog of ADR-0024 decision 3 (rules M1 and M2) on operation 34, 72 probes written from
  the rule text: each flag key with the value true, a Clear for each of the 14 catalog keys,
  every other flag value refused, the length bounds of the four ASCII keys (empty, the
  maximum, one over) and the byte range 0x20 to 0x7E, the shapes of `core.link` (a url, a
  url and a target, a missing url, an extra key, 2,048 and 2,049 byte urls, 64 and 65 byte
  targets), the bare key `bold`, an unknown `core.x`, keys of 128 and 129 bytes, the two
  suggestion families (recognized and refused; suggestions are deferred beyond the first
  release), the 16 KiB value bound, and the
  limits of SPEC-005 section 18 (an insert run of 256 KiB and one byte more, a delete of
  4,096 and of 4,097 intervals). Every mark failure is `InvalidRange`, and the two limits
  are `LimitExceeded`. `admission-rule-probes` adds nine snapshot probes: a mark of the
  catalog is admitted in a snapshot text (a Set, a Clear, a link), and a bare key, an empty
  key, `core.bold` with false, a 65 byte color, a link without a url, and a suggestion key
  are refused with `InvalidRange`. Since RM4.7 T3a the oracle verifies the mark winners (the causal rule
  of ADR-0024 decision 4) of the golden states through `text-projections`; it still does NOT
  verify the `MarksChanged` patches that a command emits (their grammar is checked, their content is
  not recomputed); the `text-v1` mark boundary cases are verified since RM4.7 T3b from their final
  state. Since RM4.7 T2 it also probes operation 35
  (ADR-0024 decision 1, rules I1 to I6) with 79 probes written from the rule text: the four kinds
  at their smallest and largest values (a mention `ref` of 1 and 512 bytes and a `label` of 0 and
  512 bytes, a date of 1 and 64 bytes, an equation of 0 and 16,384 bytes, a footnote identifier of
  1 and 64 bytes in `ascii_token` with the bytes 0x21 and 0x7E), each value one byte over or under,
  a missing, an extra, a misnamed, and a non-text key, a repeated key (refused by the canonical codec),
  a value that is not a map, a value of one kind under another, the kind outside the closed set (a
  schema refusal with the class `InvalidRange`), the payload arity and shapes, and twelve probes of
  the host command tag 16. `admission-rule-probes` adds 22 probes: 18 on the `inlines` of a
  snapshot (the golden admitted, entries unsorted or repeated, an entry with no run, an entry naming
  an ordinary run, a run of two scalars, a run with another payload, an unknown kind, three invalid
  values, a key missing, shapes, and a run outside the actor clock) and four on the plain policy of
  an owned text (rule I4: a plain text with a formatting mark or an inline atom is `text_ownership`).
  The positions of inline atoms and the mark winners of the golden states are verified since RM4.7 T3a
  (`text-projections`); the content of the `InlineChanged` patches is not recomputed (their grammar is checked).
- `text-block-generic-rule-probes` (self-probes, RM4.5 R2b): a paragraph and a
  heading operation 129 golden recompute ComponentId, OwnedTextId, the pinned
  definition hash, and the heading level register; a definition with the removed
  children slot, a level of 0, 7, or the wrong type, a derived identity that does
  not match its creating operation, a missing owned text, a flipped pin, and a
  concurrent level tie broken by the lower OperationId are each refused.
- `connector-digests-v1.json`: the shape and the count by kind, and since RM4.7 T3b all 29
  digests, each recomputed from its recorded post-state (`connector-digest-states-v1.json`):
  the kernel state hash from the blob and the visible text from the text that the digest
  names.
- `snapshot-rejections.json`: all ten derived rejections are verified. The dataset
  candidate type mismatch is decided since RM4.5 R2c (ADR-0023 rule D3), and the
  dataset candidate failures are `InvalidComponentEnvelope`, the class that the
  reference reports for every violation of a component's durable state. The registers are
  checked against the actor clock after the wrapper has validated it (RM4.5 review fix F1), so
  a separate precedence item checks that the actor-clock failure wins over the later register
  candidate failure of `actor-clock-failure-precedes-later-register-candidate-failure`, by
  running each defect alone and the pair together. `register-not-an-antichain` (rule R1,
  ADR-0022 decision 12, G3) renames the second candidate of the first cell register to the next
  operation of the first candidate's change, so the register holds two candidates of one actor.
- `dataset-v3-cell-rule-probes` and `derived-view-reference-probes` (self-probes,
  RM4.5 R2c): each probe edits one defect into the `populated` snapshot of
  `binary-v1-goldens.json` (a dataset with a text and an int column, two cells, a table
  view, and a chart view built by the reference) and the admission pipeline decides it.
  The dataset probes cover the columns (a repeated, empty, over-long or mistyped
  identifier, 256 and 257 columns, and an immutable register written by another
  operation), the cell key (uppercase, odd, non-hexadecimal, trailing byte, wrong
  element count or type, non-shortest length, empty and 64 and 65 byte identifiers, the
  266 byte key, and a key that names no column), the cell value (the wrong type, a
  bool, the signed 64-bit bounds, the 65,536 byte text bound), a Clear, an empty map,
  a record of a row, and candidates of one actor or outside the actor clock. The view
  probes cover the `source` reference (a missing target, a target of another
  definition, another scope, a missing or extra reference, a reference stored as a
  register) and the chart fields (a missing or foreign-written register, 64 and 65 bytes,
  and a field that names no column or a column of the wrong type, which is admitted
  because rule V2 is decided at projection). Each guard of the oracle was broken once
  and every one turned at least one probe red.
- `authoring-profile-v1-goldens.json`: every transaction ID and undo extension.
- `fuzz-seeds/cbor-v1/*.hex`: every hostile seed fails with its typed class, and
  the canonical control re-encodes byte-identically.

Snapshot admission rules the oracle verifies, in the order Rust decodes them
(`collab-snapshot`), with the Rust class each one reports:

- Wrapper: format version (`UnsupportedArtifactVersion`); wrapper epoch equal to
  the format version (`InvalidSnapshot`, `canonical_cache`); actor-clock
  dependency lists (duplicates `Structural`, unsorted `canonical_cache`); actor
  clock entries (duplicate identities `Structural`, unsorted `canonical_cache`).
- Nested canonical state: nested decode (`Codec`); nested epoch (`Structural`);
  registry state `[official, entries, diagnostics]`: the base check (`ComponentRegistryMismatch`,
  when the official value is not the SHA-256 of the official file); `InvalidComponentDefinition`
  for a carried definition of O, for entries that
  are not strictly ascending by definition hash, for a definition whose recomputed
  hash is not its pinned hash, for an entry without `introduced-by`, for
  `introduced-by` lists that are not sorted and distinct, and for diagnostics that
  differ from the `DefinitionKeyConflict` list recomputed from the effective registry;
  `operation_identity` for an `introduced-by` member outside the actor clock; the
  definition grammar of ADR-0022 decision 4 and rule R-f (`InvalidComponentDefinition`,
  `UnsupportedStateProfile`, and `LimitExceeded`); wrong-length byte strings on the four
  32-byte component-kernel digest fields (`component_registry.official`,
  `component_registry.entries[i].definition-hash`,
  `component_registry.diagnostics[i].definition-hash` -> `InvalidComponentDefinition`,
  and `components[i].definition-hash` -> `InvalidComponentEnvelope`, while non-bytes stay
  schema/codec rejections; RM4.10 P2/R3); an envelope whose pinned hash
  resolves to no entry of its exact key (`UnsupportedComponentVersion`); component
  scope or duplicate identity (`InvalidComponentEnvelope`); duplicate root
  bindings (`OwnershipConflict`); placement log order and existence, and
  placement coverage by the actor clock (`InvalidComponentPlacement`);
  the durable state of every component (RM4.5 R2c): the register grammar of
  ADR-0022 decision 4 against the fields of its definition (a candidate that is
  unsorted, repeated, causally ordered with another candidate, not covered by the
  actor clock, or does not match its value schema; a Clear of a required field; a
  field that is not a register field; a required register that is missing; an
  immutable register that is not the one Set of the creating operation; an empty
  map), then the dataset rules of ADR-0023 (repeated or empty column identifiers, a
  cell key that is not the lowercase hexadecimal canonical CBOR of
  `[row-id, field-id]`, a cell that names no column, a value that does not have the
  type of its column, and a Clear), all reported as `InvalidComponentEnvelope`; the
  references of every component (`InvalidComponentReference`: a reference that is not a
  reference field, a missing required reference, a `strong_local` target that does not
  exist, is in another scope, or has a definition outside the field's targets);
  duplicate actor maxima, heads, texts, comments, and
  quarantined changes (`Structural`); canonical order of actor maxima, heads,
  quarantined changes, texts, comments, components, registry definitions, and root
  bindings (`canonical_cache`).
- Root texts (RM4.6 P1, ADR-0022 decision 2.3, rules T1 to T7): every root binding is
  `[0, text-id, created-by]`, its `text-id` is the `RootTextId` derived from `created-by`
  (domain `collab-runtime/root-text-id/v1`), duplicate or non-derived bindings and a
  root text that is also owned are `OwnershipConflict`, a `created-by` outside the actor
  clock is `operation_identity`, and a run or mark that does not happen after its creator
  (rule O1a for texts, the 36 of a root text or the 129 of an owned text) is
  `text_ownership`. The `root-text-rule-probes` family (self-probes, twenty items) holds
  the verdicts of the oracle for the snapshot rules above, for the identity derivation (its
  own domain), for the empty payload of operation 36, and for the application of one change
  to a fresh document under rule T3 (a text operation after its creator in the same change,
  before it, on an unknown text, and on the text of another creation; since RM4.7 T2 the same
  four cases for operation 35). A creator that is
  concurrent with the change needs a second change, so the oracle leaves it to the Rust
  runtime tests (`runtime/crates/collab-runtime/src/tests/generic/root_texts.rs`). The
  contract goldens carry the operation 36 vector and the three rejections
  `text-operation-on-unknown-text`, `text-operation-before-its-root-text-creation`, and
  `root-text-create-with-a-payload`.
- Derived identities and ownership (RM4.5 R2b and R2c, ADR-0022 rules I1, I3, and C4): for
  every component envelope the ComponentId equals the derivation from its
  `created-by` (`InvalidComponentEnvelope`), the owned resources are exactly the owned fields
  of its definition under their derived TextIds and each of those texts exists, no
  text has two owners, and the root-owned bindings are exactly the texts that no
  component owns (`OwnershipConflict`).
- Actor-clock topology, after the nested state: the frontier budget of 256 heads
  (`LimitExceeded`); contiguity of each actor stream against its maximum
  (`actor_clock`); the head is an actor-clock entry, is that actor's maximum, and
  the frontier is not empty (`frontier`); quarantined changes that are accepted
  (`quarantine_overlap`); a change that depends on itself, a predecessor that is
  not a direct dependency, and a direct dependency that is not an actor-clock
  change identity (`actor_clock`, which is the missing-direct-dependency rule);
  cycles (`actor_clock`); the recomputed frontier against the declared one
  (`frontier`).
- Operation identities: the per-change index bound, uniqueness across text runs,
  text marks, component creators, and placement operations, and coverage by the actor
  clock (`operation_identity`). The candidates of a register are covered by the durable
  state rule above.

Snapshot rules the oracle does not verify, with their owning sub-slice. Each one
is a SnapshotInvariant class or a reducer rule that Rust enforces elsewhere:

| Rule (Rust class or reducer) | Owner | Reason |
|---|---|---|
| `ComponentKey`, `ComponentIdentity`, and `ComponentReference` of the retired typed component maps | none | the typed maps are gone (RM4.5 R2c): components are one list with derived identities, a repeated identity is `InvalidComponentEnvelope`, and the references are verified by the derived-view probes |
| `ViewField`: a chart label or value field that the dataset does not declare | none | not an admission rule: ADR-0023 rule V2 decides it when the chart is projected, so the view probes require such a snapshot to be admitted |
| `Anchor`: a text anchor in a mark or comment that does not resolve | none assigned | the RText reference exists (`tools/oracle/rtext.py`) and resolves the anchors of every golden state, but snapshot admission does not call it, so no rejection vector exercises this rule |
| `ChangeIdentityReuse` | none | reached only by the in-memory `RequiresValidation` path; from canonical bytes Rust reports `Structural` for a duplicate change identity, and the oracle does the same |
| ADR-0022 decision 6 rule R-f steps 7 and 8 (generic command names and per-profile shapes) for appended definitions | RM4.5 | the oracle checks the shapes of the 24 official definitions (`component-registry-official.json`), not those of an appended definition |
| Rule R-h for operation 131 (the introducing operation is a registry append in the causal past) | RM4.5 | the carrier change is not part of a snapshot; the oracle checks only the actor-clock coverage of `introduced-by` |

Deferred or superseded items, with the RM4 sub-slice that owns them (RM4.7 T3b leaves nothing
deferred):

| Item | Status and owner |
|---|---|
| none | no item is deferred or superseded since RM4.8 |

Verified since RM4.7 T3b, from the recorded post-states and the final states of the digests: the other nine
command vectors, the transaction lifecycle, the anchor vector, the five undo steps, all 29 digests, the nine
`text-v1` cases and the five `replication-v1` cases (each with the fields that no final state can decide
listed in the table of expected fields). The lowering of a command into operations stays unverified: it is
checked only through the state that the command leaves.

A vector file that is neither verified nor listed as deferred fails the gate,
and so does a family with no items. The family item counts are pinned in
`tools/oracle/verify.py`, so deleting a vector fails the gate until the reviewed
count changes. The operation and frame tag tables of the grammar must equal the
`operation_tags` and `frame_tags` of `schemas/contract-versions.json`, and every
hash domain in that file must be exercised by a verified item. The hash-domain
set must equal the oracle's expectation, so the retired `component-registry-hash`
domain is refused, and a fabricated domain name in a copy of the contract is refused
by the gate's own self-check.

## Mutation check

The mutation check is part of the default run. It derives every item of each
byte-level family from the golden data and mutates it, one tested change at a
time, by re-running the item's own check. How each item is held to detection
depends on what pins its bytes:

- Pinned by a value or a hash (codec literals, changes, change sets, snapshot
  blobs, block-kernel state and registry bytes, and the command, transaction,
  anchor, and undo change bytes): each tested byte offset
  must be detected. The offsets are the first, the last, the middle, and an even
  stride, at most 64 per item, each with the masks `0x01` and `0x80`. The nested
  canonical state inside the base snapshot of the command vectors is the pinned
  span of that blob; bytes outside it are not claimed by the command vectors.
- Every hash field that the oracle recomputes or cross-checks (snapshot blob,
  kernel state, registry, frontier, change identity, change set, transaction and
  authoring identities, and the connector digests recomputed or cross-checked):
  every nibble position of the 64-digit field is flipped, and each flip must be
  detected.
- Items with no pinned bytes (contract frames, operations, and anchors; the
  replay patch lists; the authoring undo extensions; the block-kernel frames):
  the first two header bytes are flipped, and each flip must be detected. Any
  other byte of these items is not pinned.
- Class-pinned rejections (the codec rejections, the contract rejections, and the
  verified block-kernel rejections): the expected layer or error is relabelled,
  and the relabelled expectation must fail. A header flip that keeps the same
  layer is correct behaviour, so header flips are reported as not pinned rather
  than required. A deferred block-kernel rejection would have no verdict to relabel, so
  its header flips would be required instead (none is deferred today).
- The expected `text_projections` of every text (the `text-projections` family, 29 targets, RM4.7 T3a):
  each expectation is mutated in memory, one change at a time, and every change must make the item fail:
  one character of the visible text (the first, the middle, and the last, or an appended character for an
  empty text), each boundary of each mark range shifted by one UTF-16 unit, each mark value replaced, the
  last range of each key dropped, and each inline index shifted (a `null` becoming 0) and each inline kind
  changed. The `view_hash` of both snapshots is also a nibble target.
- The recorded post-states of RM4.7 T3b (the command, transaction, anchor, and undo vectors, the 29
  digest states, and the 120 differential histories): the blob is flipped inside its nested canonical
  state at a sample of offsets (4 offsets with the masks `0x01` and `0x80` for the replay vectors and the
  digest states, 3 offsets with `0x01` for each differential history), and each flip must fail the item
  (the hash or the admission); every pinned post-state hash is flipped at every nibble (the differential
  `kernel_state_hash` at 8 nibbles); the recorded `post_text_projections` and the recorded digest-state
  projections are mutated like the `text_projections`; each recorded visible text and index list
  (`post_*_visible_text`, `post_visible_text`, `*_resolved`, and each digest's `visibleText`) is changed
  by one character or one index; and every hand-written `expected` field of the nine text cases and the
  five replication cases that the oracle can derive is changed in memory (a character, an index plus
  one, a negated flag, an element changed, the last element dropped where the field is a complete list,
  or a fragment that is present in place of a forbidden one), and each change must fail its case. A
  field that no final state can decide has no target. The byte sample is a sampling choice, not a claim
  about the other bytes of a blob; the blob hash pins them all.
- Fuzz seeds, and the base blob of the derived snapshot rejections: at least one
  header or spread flip must be detected. The fuzz seeds' expected classes are
  kept in the oracle's table, and the base blob's pinned hash is checked by the
  block-kernel target, so neither can be held to every byte here.

The check reports how many flips were tested and detected for each target, and
which flips the pinned rules do not cover. Required flips (pinned, nibble, and header
flips of verified items) must all be detected, or the gate fails. Targets of deferred
and superseded items are run and reported, but they do not fail the gate: since RM4.8 there
is no such target. The
official registry file is mutated at every spread byte offset and every nibble of its
pin, and the loader must refuse each mutation. The wall time of the full default run
is reported by the shell that runs it, not by the oracle.

Known limits, recorded rather than hidden:

- The frontier-hash preimage is verified only for a single head; see the table
  of rules the oracle does not verify.
- Total payload is bounded by the input size in every decode profile, so it is
  exercised through the input-size and element-count probes rather than by a
  separate payload limit probe.
- The grammar is written by hand from the CDDL rules it names, not generated from
  the CDDL text. Numeric bounds are read from `schemas/contract-versions.json`.
- The regenerated replay values (the command, transaction, anchor, and undo post-state
  hashes, and their connector digests) are recomputed from the post-state snapshots that
  the regenerator records, and the oracle does not replay the commands that produced
  them: the lowering of a command into operations is checked only through the state it
  leaves. The per-delivery outcomes of the replication cases (`after_first_arrival`,
  `duplicate_is_noop`, `diagnostic`, `same_canonical_state_hash`) cannot be decided from a
  final state and are not verified. The digest of the undo vector pairs two states (see
  above); the pin is unchanged.

## Adversarial seeds

`../fuzz-seeds/cbor-v1/` stores reviewable hexadecimal inputs for bounded
canonical decoding. Stable Rust unit tests materialize and execute every seed,
and `tools/oracle/verify.py` checks each seed's typed failure independently, so
the corpus remains a required gate even before cargo-fuzz/nightly is part of
CI. Future fuzz targets consume the decoded raw bytes.

## Deliberate regeneration (RM4.4 item G)

Golden files are regenerated by one explicit command, never by a test run:

```bash
# Dry run: prints the old and new SHA-256 of every file it would change and writes nothing.
cargo test --manifest-path runtime/Cargo.toml -p collab-conformance --lib \
  regenerate_vectors_from_reference -- --ignored --nocapture

# Write: writes the changed files, then runs `python3 tools/oracle/verify.py`.
ARCANINE_REGENERATE_VECTORS=write cargo test --manifest-path runtime/Cargo.toml \
  -p collab-conformance --lib regenerate_vectors_from_reference -- --ignored --nocapture
```

The command lives in `runtime/crates/collab-conformance/src/regenerate.rs`. Every
value it writes is computed by the reference implementation: the migrated block-kernel
cases, the alias and multi-head states, the carrier and negative snapshots, the
transaction, anchor, undo, and command replays, the connector pin (the fourteen abstract
digests through `abstract_connector_digests`, and the fifteen binary-v1 digests through
the replays), and the new contract rejections. No value is read from an expected hash.
The non-hash replay outputs (change identities, outbound changes, and patches) must equal
the goldens; a difference refuses the write, because it is not a registry-only change.

Since RM4.7 T3b the command also writes `connector-digest-states-v1.json` and
`rtext-differential-v1.json`, and adds the post-state fields to `binary-v1-goldens.json`. The 120
differential histories, the 80 histories of the distinct-actor family, and the 5,040 delivery orders of
each of `rtext-order-v4`, `rtext-order-h1-v4`, and `rtext-order-h0-v4` make a dry run take minutes in a debug build.

After a write the command runs the oracle. If the oracle fails, the command fails and
reports the failure, and the written files are kept: the command does not roll back. Each
file records its old and new SHA-256 in the output and in the RM4.4 evidence entry of
`briefs/21-10-2026-pre-swiftui-library-remediation.md`.

Use the command only when a reviewed contract change alters golden bytes. Current
coverage and what is still regenerated by hand or not yet covered is listed in that entry.

`registry_hash` fields (block-kernel cases) hold the SHA-256 of
`schemas/component-registry-official.json` (ADR-0022 rule R-a and decision (d)
of the RM4.4 evidence), not the epoch-era registry hash.

## Rules

- Never regenerate expected hashes implicitly during a test run. This applies to
  the binary goldens and to `connector-digests-v1.json`.
- Every concurrency case MUST include multiple delivery permutations.
- Text cases MUST assert visible text and canonical state, not visible text alone.
- Anchor and mark cases MUST assert resolved positions after each relevant change.
- A physical storage optimization is valid only if it passes the same fixtures.

## Consumers

Verified against the code, not against intent:

| File | Consumed by |
|---|---|
| `text-v1-cases.json` | `collab-conformance` (F1 runner); `collab-ffi` and `collab-wasm` drive the same cases through `collab-conformance`; `connectors/typescript`, `connectors/react`, and `connectors/swiftui` load it directly; `tools/oracle` (every expected field computed from the final state of its digest) |
| `replication-v1-cases.json` | the same consumers as `text-v1-cases.json`; `tools/oracle` (the derivable fields computed from the final state of the digest) |
| `binary-v1-goldens.json` | `collab-conformance`; `connectors/typescript`, `connectors/react`, and `connectors/swiftui` load it directly; `collab-ffi` and `collab-wasm` through `collab-conformance`; `tools/oracle` |
| `contract-goldens.json` | `collab-conformance`; `connectors/swiftui` tests; `tools/oracle` |
| `contract-rejections.json` | `collab-conformance`; `collab-ffi` (direct include); `collab-wasm` (direct include); `connectors/typescript` (direct load); `connectors/swiftui` tests; `tools/oracle` |
| `snapshot-rejections.json` | `collab-conformance`; `tools/oracle` |
| `authoring-profile-v1-goldens.json` | `collab-conformance`; `tools/oracle` |
| `host-command-goldens.json` | `collab-conformance` (`host_surface`); `collab-ffi` (`c_consumer.rs` + `host_surface`); `collab-wasm` (`host_surface`); `collab-relay`; `connectors/typescript`; `connectors/react`; `connectors/swiftui` (`ArcaNineClientTests` and `ArcaNineSwiftUITests`); `tools/oracle` |
| `block-kernel-v4-goldens.json` | `collab-conformance`; `collab-ffi` (direct include); `collab-wasm` (direct include); `collab-authoring` (test); `connectors/typescript` (Node, browser ESM bundle, Web Worker, wire frames); `connectors/react` (`ArcaReactStore`, wire frames); `connectors/swiftui` (`ArcaRuntimeHandle`, `ArcaWireFrame`); `tools/run_conformance_vectors.py`; `tools/oracle` |
| `catalog-parity-v1-goldens.json` | `collab-conformance` (all 51 families / 648 permutations); `collab-ffi` (all 51 families / 648 permutations + C11/C++17 ASan+UBSan consumer); `collab-wasm` (all 51 families / 648 permutations); `connectors/typescript` (Node and browser ESM bundle run all 51 families / 648 `N!` permutations; Web Worker verifies out-of-order pending delivery, batched `applyChanges`, full `fromSnapshot` + `snapshot` byte/hash round-trip, reads `1..=8`, and table/chart projections across all 51 families); `connectors/react` (`ArcaReactStore`); `connectors/swiftui` (dylib-free `Arca9Client` codec/read-view verification + embedded `ArcaRuntimeHandle` 51-family / 648-permutation convergence); `tools/run_conformance_vectors.py`; `tools/oracle` (`tools/oracle/catalog_replay.py`) |
| `connector-digests-v1.json` | the surfaces listed in the connector digest pin section; `tools/run_conformance_vectors.py`; `tools/oracle` (shape, and every digest recomputed from its recorded state) |
| `connector-digest-states-v1.json` | `tools/oracle` only (written by the regenerator; no test or connector reads it) |
| `rtext-differential-v1.json` | `tools/oracle` only (written by the regenerator; no test or connector reads it) |

`tools/run_conformance_vectors.py` drives the 29 connector vectors (9 from
`text-v1-cases.json`, 5 from `replication-v1-cases.json` and 15 from the
`binary-v1-*` families), all 54 items of `block-kernel-v4-goldens.json` (16
canonical snapshot cases with `text_projections` and effective-registry reads,
22 invalid v4 snapshot rejections, 7 v2 changes, and 9 v4 sync frames), AND all
51 multi-actor families (648 `N!` delivery permutations) of
`catalog-parity-v1-goldens.json` through all 6 surfaces — Rust
(`collab-conformance`), the C ABI (`collab-ffi`), WASM (`collab-wasm`),
TypeScript (`connectors/typescript`: Node, browser ESM bundle, and Web Worker),
React (`connectors/react`), and SwiftUI (`connectors/swiftui`, both dylib-free
`ArcaNineClient` and embedded `ArcaNineSwiftUI`) — requires identical
`ConnectorVectorDigest` lists equal to `connector-digests-v1.json`, and requires
positive verification of `block-kernel-v4-goldens.json` and
`catalog-parity-v1-goldens.json` on every surface. The CI `swiftui` job runs it on
macOS and requires positive evidence for every surface. The C consumer
(`collab-ffi/tests/c_abi_consumer.c`) reads no vector file; it refers to the
goldens only in comments. `contract-goldens.json`, `snapshot-rejections.json`,
and `authoring-profile-v1-goldens.json` remain verified by `collab-conformance`
and `tools/oracle` (and `contract-rejections.json` across `collab-conformance`,
`collab-ffi`, `collab-wasm`, `connectors/typescript`, `connectors/swiftui`, and
`tools/oracle`).

## Collaborative presence

[`presence-v1.json`](presence-v1.json) pins capture and resolution on the
empty text with ID `04` repeated 16 times. Its active human caret, idle agent
and explicit leave share the [SPEC-007](../../../specs/007-sync-protocol.md#presence)
profile. Negative bodies cover a bidi override, a leave carrying a caret, a
short color, mismatched text IDs, an invalid anchor and trailing data.
The Rust conformance tests, independent oracle, TypeScript and Swift use these
same bytes. No participant data enters the canonical document digests.
