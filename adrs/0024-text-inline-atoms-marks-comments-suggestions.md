# ADR-0024: Inline Atoms, Causal Marks, Comment Threads and Suggestions

Status: Accepted
Accepted: 2026-11-08 (owner, with every owner acceptance point listed in Consequences)
Date: 2026-11-08
Owners: RM3 pre-SwiftUI library remediation slice
Amends: ADR-0021 single current contract (in place). Amends SPEC-005 (sections 5, 12, 13.2, 13.5, and 18), SPEC-010 (comment threads and anchor kinds), and SPEC-006 (suggestion decisions, undo of decisions, and projection views). Supersedes in part: ADR-0010 (the canonical text state fields). The patch kinds used here are defined in ADR-0022 decision 9.

Owner note (2026-11-15): decision 6 (suggestions: operations 84, 85, and 86, the canonical `suggestions` field, the reserved key `core.block-suggestions`, the derived effects, the three views, and patch kind 10 as a typed patch) and the two suggestion mark families of decision 3 are deferred beyond the first release. Nothing of them is implemented or frozen: the operation tags 84 to 86 are unknown tags, the suggestion mark keys are recognized and refused, patch kind 10 is a reserved kind carried under rule P-U, and the canonical state has no `suggestions` field. Adding them later is a canonical-state epoch change by a future ADR. Owner acceptance points 1 to 5 apply to that future work, and point 6 applies today to comments only. Decisions 1 to 5 and 7 are unchanged and implemented.

## Context

Owner decision 10 (08-11-2026, brief) extends Plate.js parity beyond blocks: inline elements (link, mention, date, inline equation, footnote reference), marks (bold, italic, underline, strikethrough, code, subscript, superscript, highlight, kbd, and font color, background color, size, and family), block styles (ADR-0023), comments, and suggestions. The brief says that inline void atoms inside RText amend SPEC-005 and the canonical text bytes under ADR-0021, and that suggestions need durable proposal records with author and causal provenance, and accept and reject as transactions that converge regardless of decision order.

Current behavior this ADR changes, read at the repository state of this slice:

- SPEC-005 section 13.2 says the winning span per visible scalar and key is selected by `CausalThenOperationId`, and that `Clear` removes the value when it wins. The implementation selects the covering span with the highest `OperationId` (audit CO2, `collab-text/src/run_compressed.rs`, the same rule in the reference and `RTextState` models). The audit records that SPEC-005 section 13.2 and the code disagree.
- SPEC-005 section 18 lists the mark key limit (128 bytes) and the canonical mark value limit (16 KiB) as suggested defaults. The audit records that they are not enforced (CO8). The same finding records that `boundary_mode` is ignored by projection.
- SW5 records that every `marksChanged` range is drawn as a bold accent regardless of key or value, and that marks are not rendered on load.
- SPEC-002 section 13 defines `CausalThenOperationId` only as a pairwise comparator, and does not say how a winner is chosen from a set. ADR-0013 rejected a pairwise winner fold, because the comparator is not transitive over mixed causal and concurrent triples (ADR-0013, "Pairwise winner-only CausalThenOperationId").
- Comments exist as `comment-create` (80) with a thread that may hold several initial messages, and a status of `Open` or `Resolved` (`schemas/wire-protocol.cddl`, `comment-thread`; `runtime/crates/collab-types/src/lib.rs`, `CommentStatus`). Replies, status changes, and suggestions have no operations.
- SPEC-010 says the first comment slice creates "an open thread with one initial message" (section "Comments").

Plate.js suggestions are documented in `suggestion.mdx` (v53.5.5, downloaded as a feature reference). Plate stores pending review marks in each node's `authored` property and review records in the document's `records`. `authored.update.decide` returns `applied`, `stale`, `blocked`, or `invalid`. Its "Accept all" case is documented as order independent except one structural case: a suggested Enter that cut a link into pieces, when other suggestions remove or unwrap a piece, can rejoin the pieces differently when the Enter is rejected one at a time. Plate offers three views of one document, accepted, proposed, and markup (`suggestion.mdx`, Examples). Plate's comments support replies, resolved threads, and threads that target a range or a change (`comment.mdx`, `discussion.mdx`).

### Conflicts found while drafting

1. SPEC-005 section 13.2 says `CausalThenOperationId`. The implementation uses the highest `OperationId` (CO2). Decision 4 defines the winner as a set selection, which SPEC-002 section 13 does not define. RM4 corrects both specs.
2. SPEC-002 section 13 gives only the pairwise rule. A set winner needs a rule that does not depend on delivery order. Decision 4 supplies it. RM4 adds a note to SPEC-002 section 13.
3. SPEC-005 section 18 calls its limits suggested defaults. Decision 3 makes them normative, and RM4 enforces them (CO8).
4. SPEC-005 section 5.1 says an `InsertRun` payload is UTF-8 text. An inline atom has no user payload. Decision 1 gives it its own operation (35), and its run carries the scalar U+FFFC. Section 4 is unchanged.
5. The CDDL rule `comment-thread` has `messages: [+ comment-message]`, while SPEC-010 says the first slice creates one initial message. Decision 5 uses exactly one initial message. Replies are separate operations.
6. ADR-0010 defines the canonical text fields as `runs`, `deletions`, and `marks`. Decision 1 adds `inlines`. ADR-0010 is superseded in part.
7. The brief's notation for suggestion kinds, `[0]` for insert, collides with the mark-value grammar, where `[0]` is Clear. Decision 6 encodes insert as Set 0 (`[1, 0]`) and delete as Set 1 (`[1, 1]`).
8. Plate's suggestion statuses `stale`, `blocked`, and `invalid` have no counterpart in this model, because effects are derived from status and not from positions. Plate's documented order-dependent structural case cannot arise here, because no operation splits a block. An earlier draft of this ADR made field-value acceptances order dependent through explicit 130 writes. Decision 6 removes that dependence by deriving every effect, including field values.
9. SPEC-006 section "Undo" says undo of marks, comments, and components is unsupported. This ADR adds undo of suggestion decisions as new operations (decision 6). SPEC-006 is amended.
10. SPEC-010 lists dataset cell, dataset record, dataset field, and chart datum anchors as supported initial kinds. This ADR adds no anchor kinds, and it restates that comment anchors are text point and range anchors only.
11. An earlier draft kept field-value proposals in a reserved profile map `core.suggestion-proposals` and kept block suggestions in a single `core.suggestion` register. Decision 6 keeps one representation for each: the proposal list of the suggestion record, and the keyed profile map `core.block-suggestions`.

## Decision

### 1. Inline atoms (operation 35)

An inline atom is one scalar in the text sequence that projects as U+FFFC and carries an immutable typed payload. Operation 35 creates exactly one inline atom.

```cddl
; Change-body 2 operation 35. ADR-0024 adds it to the operation union of ADR-0022.
text-insert-inline = [35, [
  text-id,
  left-origin: atom-ref,
  right-origin: atom-ref,
  inline-kind: inline-kind-id,
  value: canonical-value
]]

inline-kind-id = "core.mention" / "core.date" / "core.inline-equation" / "core.footnote-reference"
```

Rules:

- I1. The operation creates one atom with `scalar_offset` 0 under its own OperationId. In canonical state the atom is a run whose UTF-8 payload is the three bytes of U+FFFC (`EF BF BC`) and whose `scalar_count` is 1. Its identity is recorded in `inlines` (decision 1, canonical state).
- I2. Projection shows the atom as U+FFFC: one Unicode scalar and one UTF-16 code unit. Index conversions of SPEC-005 section 12 count it as one scalar and one UTF-16 unit. Identity, not the character, decides whether a U+FFFC is an inline atom. A user-typed U+FFFC is ordinary text and has no `inlines` entry.
- I3. The payload is immutable. Editing an inline element is a delete of its atom (33) and an insert of a new atom (35) at the same gap in the same transaction.
- I4. Inline atoms are invalid in a `plain` RText (ADR-0022 decision 4).
- I5. Each kind has a closed value schema. Adding a kind requires an accepted ADR.

| Inline kind | Value schema | Notes |
| --- | --- | --- |
| `core.mention` | `{ ref: text 1 to 512 bytes, ? label: text 0 to 512 bytes }` | `mention.mdx`, Value shape; markable |
| `core.date` | `{ value: text 1 to 64 bytes }` | a canonical date or authored text (`date.mdx`) |
| `core.inline-equation` | `{ tex: text 0 to 16384 bytes }` | `equation.mdx`; Plate's `latex` maps to `tex` (ADR-0023) |
| `core.footnote-reference` | `{ identifier: text (format ascii_token, 64 bytes) }` | the identifier of the footnote definition (ADR-0023) |

- I6. An inline atom follows the ordinary origin rules of SPEC-005 sections 5.1 and 7. Its origins exist in the prepare version, and its placement follows section 6.1.
- I7. `text-delete-atoms` may delete an inline atom. The deletion is recorded in `deletions` like any other scalar, and `inlines` keeps the entry.
- I8. Marks may cover an inline atom. A mention is markable (`mention.mdx`, Value shape).
- I9. Inline atoms are visible or hidden under the views of decision 6. A view change that makes an atom visible or hidden emits `InlineChanged` (see the Patches paragraph of this decision).

Canonical text state (amends SPEC-005 section 13.5 and ADR-0010):

```cddl
; ADR-0010 snapshot-text, extended by ADR-0024 with inlines.
snapshot-text = {
  text_id: text-id,
  runs: [* snapshot-text-run],
  deletions: [* atom-interval],
  marks: [* snapshot-mark],
  inlines: [* snapshot-inline]
}
snapshot-inline = [operation-id, inline-kind: inline-kind-id, value: canonical-value]
```

Admission rules for `inlines`:

- The entries are sorted by `operation-id` bytes, and every `operation-id` is unique.
- Each entry's `operation-id` names a run whose payload is exactly U+FFFC (`EF BF BC`) and whose `scalar_count` is 1. A run with that payload and no entry is ordinary text.
- `value` validates against the schema of `inline-kind`.
- Every `operation-id` is covered by the accepted actor clock (the identity rule of ADR-0013).
- A text whose owned-resource field is `plain` has no entries.

Patches. `InlineChanged(text-id, start, len)` (kind 4 of ADR-0022 decision 9) is emitted when an inline atom becomes visible or hidden in the requested view. This happens on insertion, on deletion, and when a suggestion decision covering the atom takes effect. Its `start` is the UTF-16 position of the atom in that view, and `len` is 1. Payloads are immutable, so no other inline change occurs.

### 2. Links

A link is a valued mark, not an element. This follows SPEC-005 section 13.2 (examples include links) and the Plate `link` document, which gives a link `url` and an optional `target` (`link.mdx`, API). Autolink and the link toolbar are connector concerns.

### 3. Mark catalog

Marks are Single per key (SPEC-005 section 13.2). The closed catalog of keys after this ADR is:

```cddl
mark-key = mark-catalog-key / suggestion-mark-key / suggestion-format-mark-key
mark-catalog-key =
    "core.bold" / "core.italic" / "core.underline" / "core.strikethrough"
  / "core.code" / "core.subscript" / "core.superscript" / "core.highlight" / "core.kbd"
  / "core.color" / "core.background-color" / "core.font-size" / "core.font-family"
  / "core.link"
; The two suggestion families have exact lengths. Their literal prefix and their
; 32 lowercase hexadecimal digits are checked by rules M1 and M2.
suggestion-mark-key = tstr .size 48           ; "core.suggestion:" + 32 hex digits
suggestion-format-mark-key = tstr .size 55    ; "core.suggestion-format:" + 32 hex digits

text-mark-span = [
  34,
  [
    text-id,
    start: text-anchor,
    end: text-anchor,
    key: mark-key,
    value-or-clear: mark-value,
    boundary-mode: mark-boundary-mode,
    explicit-start-association: (anchor-association / null),
    explicit-end-association: (anchor-association / null)
  ]
]
```

The CDDL names the grammar of the two suggestion key families, and their hexadecimal digits are checked by the admission rules below. The value schemas are:

| Key | Value (Set) | Notes |
| --- | --- | --- |
| `core.bold`, `core.italic`, `core.underline`, `core.strikethrough`, `core.code`, `core.subscript`, `core.superscript`, `core.highlight`, `core.kbd` | `true` | Clear removes the mark; `false` is invalid |
| `core.color`, `core.background-color` | text, format `ascii`, 64 bytes | stored verbatim, never normalized (ADR-0023 decision 4) |
| `core.font-size` | text, format `ascii`, 32 bytes | a CSS length, validated by the renderer |
| `core.font-family` | text, format `ascii`, 256 bytes | stored verbatim |
| `core.link` | `{ url: text 2048 bytes, ? target: text 64 bytes }` | decision 2 |
| `core.suggestion:<hex>` | int 0 (insert) or int 1 (delete) | decision 6 |
| `core.suggestion-format:<hex>` | `[proposed-key: mark-catalog-key, proposed-value: mark-value]` | decision 6 |

Admission rules for marks:

- M1. A key outside the grammar is invalid. Keys are at most 128 bytes, and a canonical mark value is at most 16 KiB (SPEC-005 section 18, now normative).
- M2. A mark-catalog key validates its value against the schema above. A suggestion key validates against its own schema. Its suffix is exactly 32 lowercase hexadecimal digits that name a suggestion whose 84 is in the causal past or earlier in the same change (rule O4 of ADR-0022). A suggestion key whose suggestion record is absent from the state is invalid at snapshot admission.
- M3. A `plain` RText rejects formatting marks, format suggestions, and inline atoms. It admits the insert and delete suggestion marks `core.suggestion:<hex>`, because they are review metadata and not content formatting (ADR-0022 decision 4). The check uses the owning definition's `text_policy`, which is established by the owning 129 under rule O4 of ADR-0022.

### 4. Causal mark resolution (CO2)

For a visible scalar `s` and a mark key `k`, let `S(s, k)` be the set of spans with key `k` that cover `s`. The span identity is its `OperationId`. The winner is chosen as follows:

1. `M(s, k)` is the set of causally maximal spans in `S(s, k)`: a span `x` is in `M` if no span `y` in `S(s, k)` has `x happens-before y`.
2. The winner is the member of `M(s, k)` with the greatest `OperationId`, compared by lexicographic bytes.
3. If the winner's value is Clear, `s` has no value for `k`. Otherwise its value is the winner's value.

Why this rule. For every pair of spans the rule agrees with `CausalThenOperationId` in SPEC-002 section 13: if `x` happens before `y`, then `x` is not maximal and `y` wins; if `x` and `y` are concurrent, both can be maximal, and the greater `OperationId` wins. A set winner needs only this pairwise agreement and a deterministic choice among pairwise concurrent maxima. Pairwise folding is delivery-order dependent (ADR-0013), and this rule never folds, so it is delivery-order independent.

Provenance. Happens-before is the relation of the accepted change graph, including the exact dependencies of compacted actor-clock entries in the snapshot (SPEC-002, "Exact compacted causality"; ADR-0013 option 5). Canonical state stores no per-mark causal vector. The `OperationId` of each span is already stored (`snapshot-mark`).

Complexity. Each happens-before pair query costs O(1) after the per-change version vectors of ADR-0022 decision 8.6 are built. The winner of one scalar and key with `m` covering spans costs O(m^2) pair queries in the worst case. Mark projection visits only the spans that cover the requested range.

Oracle boundary. `collab-text` receives a happens-before oracle through a trait that collab-runtime implements. `collab-text` keeps no dependency on networking, history storage, or database drivers, as the architecture rules of `AGENTS.md` require.

Projection. The runtime emits maximal visible spans with identical winning sets (SPEC-005 section 13.4). Projection honors `boundary_mode` (SPEC-005 section 13.1), which the audit found ignored (CO8). Projection is computed over the requested view (decision 6), and the canonical state is not.

Idempotence. A span whose `OperationId` already exists with identical content is a no-op. With different content it is structurally invalid (the same rule as ADR-0013 step 2).

Patches. A change to a winner emits `MarksChanged` over the affected range (ADR-0022 decision 9, kind 2). A change that does not alter any winner in the requested view emits no patch.

### 5. Comment threads

Comments are durable and replicated. Presence is not (SPEC-010). The comment identity is derived from the OperationId of its creating operation (ADR-0022 decision 2.1), so no comment payload carries an identity.

```cddl
; Amends comment-create in place (ADR-0022 decision 1). Operations 81 and 82 are new.
comment-create = [80, comment-thread-create]
comment-thread-create = [
  anchor: text-range,
  status: comment-status,            ; the initial candidate of the status register
  message: comment-message,          ; exactly one initial message, identified by this operation
  quoted-context: (tstr / null),
  created-by: metadata-value
]
comment-append-message = [81, [comment-id, comment-message]]
comment-set-status = [82, [comment-id, comment-status]]
comment-status = 0 / 1                ; 0 Open, 1 Resolved (CommentStatus declaration order)
comment-message = [metadata-value, body: tstr]     ; unchanged from schemas/wire-protocol.cddl

; Canonical comment state, replacing snapshot-comment = comment-thread.
; The comments are sorted by comment-id bytes and each comment-id is unique.
snapshot-comment = [
  comment-id,
  anchor: text-range,
  status: [+ [operation-id, comment-status]],       ; antichain, ADR-0022 rules R1 to R3
  messages: [+ [operation-id, comment-message]],    ; sorted by operation-id bytes, unique
  quoted-context: (tstr / null),
  created-by: metadata-value
]
```

Rules:

- K1. `comment-create` creates the thread and its single initial message. The comment identity is derived from the create's OperationId, and the message's identity is that same OperationId. The anchor is a text range admitted by SPEC-010 and SPEC-005 section 11 at creation.
- K2. `comment-append-message` adds a reply. It is valid on an open and on a resolved thread. The 80 of the thread is in the causal past or earlier in the same change (rule O4 of ADR-0022).
- K3. `comment-set-status` writes the status register. Concurrent resolve and reopen converge by the register rule: the visible value is the candidate with the greatest OperationId in the antichain.
- K4. The anchor is immutable. Its behavior under deletion and insertion is SPEC-010's, and it does not change with replies or status.
- K5. A message or status operation names a thread whose 80 is in the causal past or earlier in the same change. Otherwise the change is pending or invalid (rule O4 of ADR-0022).
- K6. Display order of messages is a linear extension of the message happens-before relation, computed by the procedure of ADR-0018 section 3 step 2 (Kahn's algorithm with lexicographic `OperationId` ties). It is not a pairwise `CausalThenOperationId` sort, because that comparator is not transitive. Discussion views and open-thread lists are derived.
- K7. Canonical admission. Every status and message OperationId is covered by the accepted actor clock, and each list holds unique OperationIds. The comments are sorted by comment identity, and each comment identity is unique. The 80 that derives a comment identity is the creating operation of that comment's first message.

Plate's replies, resolved threads, and range or change targets (`comment.mdx`, `discussion.mdx`) map to K1 to K3 and to SPEC-010 anchors. A change target is a suggestion (decision 6) and not a comment anchor.

### 6. Suggestions

Suggestions are durable proposals with an author and causal provenance. Every effect of a suggestion is derived from its status and its proposal records. Accept and reject are transactions, and deciding all suggestions at once gives the same document as deciding them one by one in any order, for every suggestion kind (rule C1).

```cddl
; field-name is defined in ADR-0022 decision 1.
suggestion-id = id16                   ; derived from the 84's OperationId (ADR-0022 decision 2.1)
suggestion-status = 0 / 1 / 2          ; 0 pending, 1 accepted, 2 rejected
suggestion-ref = suggestion-id         ; the identity of an earlier 84 in the causal past

suggestion-create = [84, [author: metadata-value]]
suggestion-set-status = [85, [suggestion-ref, status: suggestion-status]]
suggestion-add-field-proposal = [86, [
  suggestion-ref,
  component-id,
  field: field-name,
  key: (tstr / null),
  value-or-clear: mark-value
]]

; Canonical suggestion record. Canonical state holds
; suggestions: [* snapshot-suggestion], sorted by suggestion-id bytes and unique.
snapshot-suggestion = [
  suggestion-id,
  author: metadata-value,
  status: [+ [operation-id, suggestion-status]],          ; antichain, ADR-0022 rules R1 to R3
  proposals: [* [operation-id, component-id, field-name, (tstr / null), mark-value]]
                                                          ; one entry per 86, sorted, unique
]

; Reserved durable key "core.block-suggestions" of every component (ADR-0022 decision 4).
; Its value is profile-map-registers: a profile_map keyed by the 32-character lowercase
; hexadecimal form of a suggestion-id. Each entry is a register of mark-values whose
; Set value is [kind]: 0 insert, 1 delete.
block-suggestion-entry = [kind: 0 / 1]
```

Rules:

- S1. `suggestion-create` creates the record. Its own OperationId is the initial status candidate with value 0 (pending). The suggestion identity is derived from that OperationId.
- S2. `suggestion-set-status` writes the status register. Accept, reject, and reopen are all writes of this register. The 84 of the suggestion is in the causal past or earlier in the same change (rule O4 of ADR-0022).
- S3. Each decision is a transaction. Undo of a decision is a new `suggestion-set-status` that writes the previously visible status. No field write is needed for undo, because field effects are derived from status (rule F4). Undo never removes an operation from the causal history.
- S4. `suggestion-add-field-proposal` (86) records one proposal. Its operation identity is the proposal's identity. Its field, key, and value are validated when written under rules P2 to P6 of ADR-0022: the field must be a profile_state or profile_map field of the component's definition, and an immutable field cannot be proposed. The component's 129 and the suggestion's 84 are in the causal past or earlier in the same change (rule O4 of ADR-0022).
- S5. Canonical admission. Every status, proposal, and inline OperationId is covered by the accepted actor clock. Each list holds unique OperationIds, and the lists are sorted. The suggestions are sorted by suggestion identity, and each suggestion identity is unique. A suggestion mark key whose suggestion record is absent from canonical state is invalid (rule M2).

Text suggestion encodings:

- An insert suggestion covers the inserted atoms with the mark `core.suggestion:<hex>` whose Set value is int 0, encoded `[1, 0]`. Insert means the atoms are proposed content.
- A delete suggestion covers existing visible atoms with the same key and Set value int 1, encoded `[1, 1]`. The atoms stay in the text until a decision.
- A format suggestion covers the affected range with `core.suggestion-format:<hex>` whose Set value is `[proposed-key, proposed-value]`. The proposed value may be Clear.

Block suggestion encodings:

- A block insert is a component created by a 129, followed in the same change by a 130 write of `core.block-suggestions` at the key of the suggestion's hexadecimal identity, with the Set encoding `[1, [0]]` (the entry value is `[0]`, which is kind 0). A block delete is a 130 write of the same key with the Set encoding `[1, [1]]` (kind 1) on a component that already exists. The outer `1` is the Set tag of `mark-value`, so these encodings are distinct from Clear `[0]`.
- The block's visible state is derived from all of its `core.block-suggestions` entries together, as rule B-DERIVED below states.

Field-value suggestions:

- F1. A field-value proposal is recorded by a 86 operation and lives in the `proposals` list of its suggestion record. There is one representation for every proposal, and no profile map holds a second copy.
- F2. An accepted proposal contributes a virtual candidate to its register. The candidate is `[o86, value-or-clear]`, where `o86` is the proposal's own OperationId, and it joins the register of (component, field, key). The virtual candidate is not stored. The visible value of the register is computed over the stored candidates and the virtual candidates together, under rules R2 and R3 of ADR-0022: the maximal elements under happens-before are taken first, and the greatest OperationId among them wins.
- F3. A pending or rejected proposal contributes nothing. Accepting a proposal writes no operation to the component: the only write is the status 85. Undo is the status 85 of rule S3.
- F4. Field effects are derived. Field-value acceptances therefore do not depend on the order in which they are decided. The earlier rule that fixed the order of field acceptances is removed.

Derived block rule (rule B-DERIVED). Let the entries of `core.block-suggestions` of a component be the set E. Each entry's status is the visible status of its suggestion.

1. The block is hidden if any insert-kind entry has status rejected, or any delete-kind entry has status accepted.
2. Otherwise the block shows as proposed markup if any entry has status pending.
3. Otherwise the block is shown normally.

Effects are derived in projection from status and never emitted as compensating operations:

| Encoding | Status | Projection |
| --- | --- | --- |
| text insert | pending | shown as proposed insertion |
| text insert | accepted | shown normally |
| text insert | rejected | hidden (still canonical; origins remain valid) |
| text delete | pending | shown with proposed-deletion markup |
| text delete | accepted | hidden |
| text delete | rejected | shown normally |
| text format | pending | proposed formatting markup; the proposed mark is not applied |
| text format | accepted | the proposed mark is applied as a candidate of its key, with the OperationId of the suggestion span |
| text format | rejected | not applied |
| block (rule B-DERIVED) | derived from all entries | hidden, proposed markup, or normal |
| field value (F1 to F3) | pending | shown as proposed value |
| field value | accepted | the virtual candidate of F2 is the visible value, unless a causally later or greater stored candidate wins |
| field value | rejected | not shown |

An accepted format suggestion competes by the OperationId of its span, and an accepted field proposal competes by the OperationId of its 86. A stale acceptance therefore loses to any causally later real span or write. This follows from rule R3 of ADR-0022 and is informative, not a special rule.

Convergence rules:

- C1. For every suggestion kind, deciding all pending suggestions at once gives the same document as deciding them one by one in any order. Every effect depends only on the visible status of each suggestion, on the accepted change set, and on the identities of the proposals and spans. The status registers merge by ADR-0022 rule R2, so their visible values do not depend on delivery order. Field effects are derived from the same statuses, so they inherit the same property.
- C2. Concurrent accept and reject of one suggestion resolve by the status register (greatest OperationId in the antichain). Every replica shows the same effects.

Views. A host requests one projection view. The view changes projections and patches only, and never canonical state:

- markup: pending effects are shown as proposed markup, accepted effects are applied, and rejected effects are removed;
- accepted: pending suggestions are treated as rejected, and accepted effects are applied;
- proposed: pending suggestions are treated as accepted, and rejected effects are removed.

The three views correspond to the accepted, proposed, and markup views of `suggestion.mdx` (Examples). Index units and UTF-16 patch offsets (SPEC-005 section 12, SPEC-006) are computed over the requested view. The `KernelStateHash` never depends on the view.

Plate contrast. Plate documents a "decide all" equivalence with one structural exception (`suggestion.mdx`, Accept all). ArcaNine has no operation that splits a block, so that exception cannot arise. Plate's `stale`, `blocked`, and `invalid` results have no counterpart, because a decision does not depend on positions and every decision is applied. The schema of a decided document always holds, because effects are derived, block and field writes are validated when written, and no decision writes a field.

Patches. `SuggestionChanged(suggestion-id)` (kind 10) is emitted for create, status, and proposal operations. A text effect that changes visible text emits `TextInserted` or `TextDeleted`, and an effect that changes decoration emits `MarksChanged`. A block effect emits `DerivedChanged` for the component. A field effect emits `ComponentChanged` (kind 8) when the visible value of the field changes.

### 7. Split and merge text model (BK10)

The text model is one RText per text-bearing component. This is the model that ADR-0022 and ADR-0023 use, and it is recorded here as the decision that the owner's BK10 item required.

A single document text with block markers was rejected for these reasons:

- Nested containers (blockquote, callout, column, details, and table cells) and the Block Kernel tree do not map onto one flat sequence without re-encoding the whole component model.
- A block's identity would depend on the positions of its markers, so a concurrent edit of a marker would change which block a comment or suggestion belongs to.
- Placement (ADR-0018) would have two owners, the marker sequence and the component tree.

Identity-preserving split and merge is a later amendment, and it MUST be accepted before the first release (owner decision 4). Its scope is a range-relocation operation that moves atoms, marks, inline atoms, comments, and suggestion marks from one owned RText to another, preserving `AtomId`s and anchors.

Until that amendment is accepted, SPEC-005 section 15 governs. A provisional split migrates affected comments explicitly in the same transaction, or it reports the operation as unsupported for anchored ranges. Inline atoms, marks, and suggestion marks move under the same rule.

## Alternatives considered

1. Represent an inline element as an element node in the text (the Plate structure). Rejected. It would make inline identity and placement depend on the element tree, and it conflicts with the text model of SPEC-005, where only atoms carry identity. An atom with an immutable payload keeps the identity inside the existing RText model.
2. Represent a link as an inline atom. Rejected. A link covers a range of text, and SPEC-005 section 13.2 already models ranges as valued marks. The Plate link element maps to the `core.link` mark.
3. Pick the winning mark by greatest `OperationId` (the current behavior). Rejected. A concurrent high identity would mask a causally later write (ADR-0013).
4. Pick the winning mark by a pairwise `CausalThenOperationId` fold. Rejected. The comparator is not transitive, so the winner depends on delivery order (ADR-0013).
5. Store a causal vector with every mark span. Rejected. It repeats metadata per span, and happens-before already comes from the change graph (ADR-0013 option 4).
6. Emit compensating operations for each suggestion decision (for example, a delete to accept an insert). Rejected. Compensating operations make the decision order matter, and they duplicate state. Derived effects avoid both problems.
7. Store pending suggestions as Plate does, in a node property. Rejected. A node property is a last-writer value per node, which cannot hold concurrent proposals from several authors.
8. A single document text with block markers (see decision 7). Rejected.
9. Store comment replies as a register of messages. Rejected. Messages are never overwritten. A set of immutable messages, each with its own identity, is the correct model.
10. Accept a field-value proposal with an explicit 130 write (the earlier draft). Rejected. It adds a second write per decision, and accepted proposals for one field would then depend on the order of their writes. A derived virtual candidate carries no extra write and no order dependence (rule F2 and rule F4).
11. Keep field-value proposals in a reserved profile map on the component (the earlier `core.suggestion-proposals`). Rejected. It duplicates the suggestion record and creates a second representation. The proposal list of the suggestion record is the only representation.
12. Keep a block suggestion as one register under `core.suggestion` (the earlier draft). Rejected. Concurrent block suggestions by several authors would lose all but one candidate under rule R3 of ADR-0022. A keyed profile map keeps each suggestion independent.
13. Give suggestions and comments author-chosen identities. Rejected. See ADR-0022 Alternatives 12. Identities are derived from their creating operations (ADR-0022 decision 2.1).

## Consequences

- RM4 implements operations 35, 81, 82, 84, 85, and 86, the canonical text `inlines` field, the `suggestions` field of canonical state, the comment ordering by comment identity, the causal mark winner of decision 4 with the happens-before oracle, the mark catalog and its limits (decision 3), the comment and suggestion records, the derived effects of decision 6, and the views of decision 6.
- RM4 regenerates goldens that contain a mark winner, a text canonical state, a comment, a suggestion, or a patch encoding (ADR-0022 decision 12). Affected files include `tests/conformance/vectors/text-v1-cases.json` (mark and clear cases), `replication-v1-cases.json`, `block-kernel-v4-goldens.json`, `binary-v1-goldens.json`, and `contract-goldens.json`. New vectors cover operations 35, 81, 82, 84, 85, and 86.
- The abstract case file `text-v1-cases.json` uses the bare mark key `bold` in its mark cases. Under decision 3 that key becomes `core.bold`, and a bare key is rejected. RM4 renames it in the same change that adds the catalog check.
- RM4 amends these specs by section:
  - `specs/005-text-engine.md`: section 5 gains the inline-atom operation; section 12 counts inline atoms as one scalar and one UTF-16 unit; section 13.2 replaces the winner rule with decision 4; section 13.5 adds `inlines`; section 18 becomes normative for the mark limits and adds the inline value limits.
  - `specs/010-presence-comments-anchors.md`: the comment operations and status register, the single initial message, the derived discussion views, and the removal of dataset anchor kinds (ADR-0022 decision 6 and ADR-0023).
  - `specs/006-transactions-commands-patches.md`: decisions are transactions, undo of a decision is a new write (decision 6, rule S3), the projection views of decision 6, and the patch names follow ADR-0022 decision 9.
  - `specs/002-replication-model.md`, section 13: a note that a set winner uses the causal antichain and the pairwise rule as a consistency condition.
- RM4 amends `schemas/wire-protocol.cddl` with the grammars of this ADR and ADR-0022, and it updates `schemas/contract-versions.json` for the new text fields and the operation tags of ADR-0022 decision 2.
- RM5 has no frame changes from this ADR.
- RM6 exposes mark spans, inline atoms, comment bodies, and suggestion records through the read surface (AB3), it names the suggestion decisions and the field proposal as commands, and it accepts the view parameter of decision 6.
- RM7 renders mark winners from real mark data and draws inline atoms as their payloads (SW5).
- RM8 adds the inline, mark, comment, and suggestion vector families, including the convergence cases of decision 6 for every delivery permutation, and the three views.
- SPEC-011 compaction may later remove atoms hidden by decided suggestions. That is a compaction level 4 decision and is not in this ADR.
- Inherited by RM4: the audit items CO2 and CO8, and the projection rule for `boundary_mode`.

### Owner acceptance points

1. Field-value suggestions are derived virtual candidates. Their proposals are recorded by a new operation 86 (a new operation code), and accepting one needs no explicit 130 write. The fixed order of field acceptances of the earlier draft is removed (decision 6, rules F1 to F4).
2. Block suggestions use the reserved profile map `core.block-suggestions`, with the derived combination rule B-DERIVED of decision 6. The earlier single `core.suggestion` register is removed.
3. Suggestion insert and delete marks are allowed on plain texts as review metadata. Format suggestions and formatting marks stay rejected on plain texts (decision 3, rule M3).
4. The suggestion views (markup, accepted, and proposed) change only projections and patches, and the canonical state hash never depends on the view (decision 6).
5. The canonical state gains `suggestions`, sorted by suggestion identity, and comments are sorted by comment identity. These are new canonical grammars (decisions 5 and 6).
6. The comment and suggestion identities are derived from their creating operations, as ADR-0022 decision 2.1 states (decisions 5 and 6).

## Revisit when

- The identity-preserving split and merge amendment of decision 7 is proposed. It MUST be accepted before the first release.
- A new inline kind, a new mark key, or a new suggestion encoding is needed.
- Comments or suggestions must anchor to table cells or blocks. That needs component or cell anchors, which ADR-0016 defers.
- Hidden suggestion atoms are compacted (SPEC-011 level 4).
- Plate changes its suggestion or comment document model in a way that parity depends on.
