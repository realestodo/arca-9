# ADR-0022: Generic Component Contract, Registry Append and Placement Corrections

Status: Accepted
Accepted: 2026-11-08 (owner, with every owner acceptance point listed in Consequences)
Date: 2026-11-08
Owners: RM3 pre-SwiftUI library remediation slice
Amends: ADR-0021 single current contract (in place). Supersedes in part: ADR-0011 section 2 (patch encoding and kinds 4 to 8), ADR-0013 (dataset operations 112 and 113 and the dataset profile payload), ADR-0016 (decision 2 on immutable `(type_id, schema_version)` keys, and the frozen format-1 clause of the initial definitions), ADR-0017 (typed profile payloads, the epoch-1 registry seed, and the registry identity carried by the Hello frames), ADR-0018 (sections 2 and 3 on typed creation, creation order, and Restore).

Owner note (2026-11-15): ADR-0024 decision 6 (suggestions) is deferred beyond the first release. Where this ADR names operation 84, 85, or 86, `SuggestionId` and the `suggestion-id` domain, the reserved key `core.block-suggestions`, the commands `ProposeSuggestion`, `ProposeFieldValue`, and `DecideSuggestion`, or patch kind 10, it describes that deferred design. None of it is implemented. The three commands are not in the generic command table of the first release, so a definition that names one of them is refused like any unknown command; the future ADR that adds suggestions adds them to the table.

Amendment RR1 (owner acceptance 2026-11-16): rule R-i is amended. The canonical registry state is `[official, entries, diagnostics]`. `official` is the SHA-256 of the official registry file of rule R-a that the writer was built with, the value that Hello carries under rule H1. `entries` holds only the definitions introduced by operation 131, sorted by definition hash, each with its provenance; no definition of the official set O appears in it, and an entry whose hash is a hash of O is invalid. The effective registry of a document is O plus the entries, and the diagnostics are recomputed from it. Admission refuses a state whose `official` value differs from the SHA-256 of the reader's official file as a registry mismatch. Rule R-p is amended with it: a hash of O has no provenance, and an admitted 131 that carries a definition of O adds nothing for that definition. Where rule R-i below says that the state carries every entry and that every hash of O is present with O's definition, this amendment replaces it. A snapshot therefore does not carry the text of the official definitions: a build with a changed official registry reads an older document only if it also ships the registry that the document names, under a rule that a future ADR defines.

## Context

The 21-10-2026 audit (`briefs/21-10-2026-pre-swiftui-library-remediation.md`, Findings catalog) found that the Block Kernel cannot admit a new block type without a contract version bump. The block set is closed and compiled into the core (BK11). The epoch-2 registry is a Rust literal (BK9). Creation is typed and its validation is duplicated (BK3, BK14). The Hello handshake requires exact registry equality (SY5), so a document cannot adopt a definition that its peers do not already pin.

The owner decisions of 08-11-2026 recorded in the brief are binding for this ADR: BK2 (decision 1), BK6 (decision 2), BK11 (decision 3), BK10 (decision 4, later amendment, the text-model choice recorded here), SY1 (decision 6, realized by RM5), and decision 10 (inline elements, marks, block styles, comments, and suggestions, realized by ADR-0023 and ADR-0024). The brief also requires that, after RM4, adding a block type that composes an existing state profile needs a manifest, a registry append, and optional renderer code only.

Plate.js parity (RM8, ADR-0023) needs document tables whose cells hold blocks, per-element Excalidraw state, a mark-free text policy, blob references, view-local open state, and durable proposal records. The current contract has no keyed per-field state, so each of those would otherwise add a typed profile and a new version.

The audit target shape (brief, "Target shape for the generic component contract") said to keep every current operation and add the generic ones. ADR-0021 changes that premise: before the first release, a change amends the single contract in place, with no compatibility reader and no transition. Typed creation operations 96 and 112 to 115 can therefore be removed instead of kept beside the generic path. The reasons are recorded under Alternatives considered.

Current behavior this ADR relies on, read at the repository state of this slice:

- Change-body 2 operation codes are `merge-barrier` 0, `text-insert-run` 32, `text-delete-atoms` 33, `text-mark-span` 34, `comment-create` 80, `text-block-create` 96, `dataset-create` 112, `dataset-set-cell` 113, `table-view-create` 114, `chart-view-create` 115, and `component-placement` 128. They are listed in `schemas/wire-protocol.cddl` (rule `operation`), in `schemas/contract-versions.json` (`/artifacts/change-body/versions/2/operation_tags`), and in `specs/002-replication-model.md` section 7.
- The envelope durable state is `{ * tstr => canonical-value }` (`schemas/wire-protocol.cddl`, rule `component-envelope-v1`; `specs/003-document-component-model.md` section 2).
- The official registry is built by `ComponentRegistry::official()` (`runtime/crates/collab-snapshot/src/kernel.rs`) from `official_json()`, the copy in `OUT_DIR` that `runtime/crates/collab-snapshot/build.rs` assembles from `schemas/component-catalog.json`, its `registry_epoch`, and the manifests it names under `schemas/examples/`. Each manifest is checked against its `source_sha256`. `official()` then appends `core.paragraph@2` and `core.heading@2`, whose slots `children` and `aside` are declared as a Rust literal in `build_official`.
- `schemas/component-registry-epoch-1.json` is a different input. `ComponentDefinition::from_json` (near lines 200 to 250) builds the expected template of each built-in profile from it. `ComponentRegistry::new` (near lines 367 to 395) checks the retained definitions, the epoch-1 count, and the epoch against it. `build.rs` asserts that its definitions are retained by the catalog. `ComponentRegistry::new` rejects duplicate keys with `ComponentDefinitionConflict`.
- `ClientHello` and `ServerHello` carry `registry: component-registry-identity` (`specs/007-sync-protocol.md`, frame table and Handshake). `schemas/contract-versions.json` records the capability `component-registry-attestation` and the flag `requires_component_registry_identity` on `sync-protocol-frame@4`.
- Placement diagnostics are `CycleDetected` 0, `TargetUnavailable` 1, `SlotConstraintViolation` 2, `InvalidAnchorOrder` 3, and `InvalidLifecycleTransition` 4 (`placement-conflict-reason` in the CDDL; `conflict_reason_to_cbor` in kernel.rs).
- Lifetime caps are `MAX_COMPONENTS = 65_536` and `MAX_PLACEMENT_LOG = 16_384` (`kernel.rs` lines 21 and 22).
- `cascade_detach_descendants` (`kernel.rs`, near line 1892) enumerates the names of `def.slots` only. The children of a slot family, named `<family>:<hex>`, are not reached by it.
- `specs/003-document-component-model.md` section 4 lets a text block adopt a same-scope, root-owned TextId when it is created.
- `adrs/0011-binding-boundary-encodings.md` section 2 encodes each patch as a flat array whose first element is its kind. Kinds run from 0 to 8, and kind 8 is `ComponentPlacementChanged`.

### Conflicts found while drafting

These conflicts are not resolved silently. Each is resolved by a decision below, and RM4 or RM5 must apply the named change.

1. ADR-0016 decision 2 says every `(type_id, schema_version)` names one immutable definition. Concurrent appends can now make one key carry two definitions, and pre-release amendments change the content of official definitions. Resolved by decisions 4 and 6 and by ADR-0021 decision 5 before the first release. ADR-0016 immutability is restored by the first release (Revisit when).
2. ADR-0016 ("Format-1 manifest/catalog schemas and their interpretation are frozen"), SPEC-003 section 3 (frozen format 1 with Git-baseline retention), and `tools/validate_component_manifests.py` (`FROZEN_REGISTRY_PATH`, the frozen format-1 schema check, and the baseline check) conflict with ADR-0021 decision 5, which amends in place without a new version. This ADR keeps `manifest_format` at 1 and amends the format in place. RM4 changes SPEC-003 section 3 and the validator.
3. ADR-0017 ("Epoch 1 is exactly the frozen `schemas/component-registry-epoch-1.json` artifact") and SPEC-011 (the epoch-1 registry seed "is a retained immutable artifact") conflict with decision 6, which replaces that file. The template role of the file in `ComponentDefinition::from_json` and the retained-minimum checks of `ComponentRegistry::new` move to the per-profile shape check of decision 6, step 8. RM4 removes the `build.rs` assertion.
4. SPEC-003 section 3 says a registry epoch is a positive u64 naming exact semantic content, and that two conflicting definitions for one key are `ComponentDefinitionConflict`. Decision 6 replaces epochs with a grow-only, content-addressed set and reports conflicts as `DefinitionKeyConflict`. `ComponentDefinitionConflict` remains only for duplicate keys inside the single official registry file.
5. ADR-0018 section 2 says `TextBlockCreate` seeds an initial `ScopeRoot` `Attach`, and that `DatasetCreate`, `TableViewCreate`, and `ChartViewCreate` start `Detached`. ADR-0018 section 3 item 1 gives the initial creation `Attach` a causal edge. Operations 96 and 112 to 115 are removed by decision 1, so creation and first placement become two explicit operations (decision 8.1).
6. ADR-0018 section 3 says `(before, after)` is inverted only for End before Start or the same component on both sides. The implementation records `InvalidAnchorOrder` for positionally inverted anchors, in the `(Some(l), Some(r))` arm with `l >= r` of `runtime/crates/collab-snapshot/src/kernel.rs` (BK2; the audit cites lines 1551 to 1566 at ce69aac, and the arm is near lines 1490 to 1500 at this slice). The ADR text matches owner decision 1. The code is wrong, and decision 8.2 is the correction.
7. The patch vocabularies disagree. `specs/006-transactions-commands-patches.md` lists `ComponentInserted`, `ComponentMoved`, and `ComponentStateChanged` as examples and, in its K2 section, names `ComponentPlacementChanged`. ADR-0011 defines kinds 0 to 8. The BK8 finding says the first three are unimplemented. Decision 9 is the single list.
8. `specs/010-presence-comments-anchors.md` lists dataset cell, dataset record, dataset field, and chart datum anchors as supported initial kinds. ADR-0016 says component, field, and cell anchor resolution remains deferred. This ADR keeps it deferred. RM4 corrects SPEC-010.
9. SPEC-003 section 4 lets a text block adopt a root-owned TextId. Decision 2 removes that adoption path from the 129, because an author would then name an existing identity. Root-owned free text is unchanged (ADR-0016 decision 3). RM4 amends SPEC-003 section 4.
10. The brief's `[0]` notation for suggestion kinds collides with the mark-value grammar, where `[0]` is Clear. ADR-0024 decision 6 encodes the kinds as Set values.
11. The brief asks that block-kernel-v4 goldens stay byte-identical under ADR-0021 decision 6. RM1 used them for that proof. This ADR changes registry and state bytes on purpose, as the brief's registry decision (BK9, the @1 duplicates) and the owner's in-place amendment rule allow. The change is listed under Consequences.
12. `cascade_detach_descendants` enumerates `def.slots` keys only, so it cannot reach the children of a slot family (ADR-0023 decision 2). Decision 8.3 requires the cascade to cover slot families, and RM4 corrects the function.
13. `schemas/contract-versions.json` records the Hello registry identity (`requires_component_registry_identity`, the capability `component-registry-attestation`) and the supporting profile `component-registry-hash-profile`. Decision 7 reinstates an equality check on the official base under a new field name. RM4 updates those entries; it does not retire the capability.

## Decision

### 1. Operation set

The change-body version stays 2 (ADR-0021). The operation codes after this ADR are:

| Code | Operation | Status after this ADR |
| --- | --- | --- |
| 0 | `merge-barrier` | unchanged |
| 32 | `text-insert-run` | unchanged |
| 33 | `text-delete-atoms` | unchanged |
| 34 | `text-mark-span` | unchanged grammar; key catalog and causal resolution per ADR-0024 |
| 80 | `comment-create` | amended by ADR-0024 (no identity field; one initial message) |
| 128 | `component-placement` | unchanged grammar; reducer rules in decision 8 |
| 129 | `component-create` | new |
| 130 | `component-set-field` | new |
| 131 | `registry-append` | new |
| 96, 112, 113, 114, 115 | `text-block-create`, `dataset-create`, `dataset-set-cell`, `table-view-create`, `chart-view-create` | removed without a reader |

Code 83 is unassigned. ADR-0024 adds codes 35, 81, 82, 84, 85, and 86.

```cddl
; Operation union after ADR-0022. ADR-0024 adds text-insert-inline (35),
; comment-append-message (81), comment-set-status (82), suggestion-create (84),
; suggestion-set-status (85), and suggestion-add-field-proposal (86).
operation =
    merge-barrier
  / text-insert-run
  / text-delete-atoms
  / text-mark-span
  / comment-create
  / component-create
  / component-set-field
  / component-placement
  / registry-append

component-create = [129, [
  definition-key: pinned-definition-key,
  initial-fields: { * field-name => canonical-value },
  references: { * field-name => component-reference }
]]

component-set-field = [130, [
  component-id,
  field: field-name,
  key: (tstr / null),
  value-or-clear: mark-value
]]

registry-append = [131, [definitions: [+ component-definition-v1]]]

field-name = tstr .size (1..64)
type-id = tstr .size (1..128)
definition-hash = id32
pinned-definition-key = [type-id, component-schema-version, definition-hash]
```

Rules:

- O1. Every operation that names a component (128 or 130) requires that component's 129 to be either in the operation's causal past or earlier in the same change at a lower `operation_index`. A missing causal predecessor makes the change pending under SPEC-002 section 5. A same-change predecessor at a higher index is invalid and rejects the whole change.
- O1a. Snapshot admission applies rule O1 to the recorded state (RM4.5 review fix F2). Through the actor clock of the snapshot, every register candidate of a component is the creating 129 itself (the initial values) or happens after it, and every placement-log entry happens after the 129 of the component that it places and of each component that its action names (the parent of a slot and the block anchors) that the snapshot holds. A register violation is `InvalidComponentEnvelope`, and a placement violation is `InvalidComponentPlacement`. The check runs after the actor clock is validated, so a malformed clock keeps reporting its wrapper class, and an anchor that names no component of the snapshot stays the diagnostic of decision 8.2. Accepted by the owner 11-11-2026.
- O2. Lifecycle state never rejects a 130 or a 131 from a replicated change. A tombstoned component still admits concurrent writes, which stay in its registers. Lifecycle rejection is a local authoring rule (ADR-0018 section 2). Operation 128 is interpreted by the reducer (decision 8).
- O3. Any violation of this ADR's rules rejects the whole containing change, never a single operation. This matches ADR-0013 and SPEC-005 section 18.
- O4. Causal predecessor rule. An operation whose validity depends on the identity-creating operation of another object requires that operation in its causal past, or earlier in the same change at a lower `operation_index`. The dependencies are: the 129 of every component named by a strong_local reference and of every dataset source column (ADR-0023 decision 1, rules V1, V2, and D2); the 129 whose `text_policy` governs an operation 34 or 35 on its text; the 80 of a comment thread named by 81 or 82; and the 84 of a suggestion named by 85, 86, a suggestion mark, or a `core.block-suggestions` entry (ADR-0024 decision 6). A missing predecessor makes the change pending. A predecessor at a higher operation index of the same change makes it invalid. A registry dependency of a 129 is governed by rule R-h instead.

### 2. Component creation (129) and derived identities

#### 2.1 Identities

Identities are derived from the OperationId of the operation that creates them. No creating operation carries an identity field, and no host chooses an identity.

```text
ComponentId  = first 16 bytes of SHA-256(UTF8("collab-runtime/component-id/v1") || 0x00 || canonical_cbor(operation-id of the 129))
OwnedTextId  = first 16 bytes of SHA-256(UTF8("collab-runtime/owned-text-id/v1") || 0x00 || canonical_cbor([operation-id of the 129, field-name]))
CommentId    = first 16 bytes of SHA-256(UTF8("collab-runtime/comment-id/v1") || 0x00 || canonical_cbor(operation-id of the 80))
SuggestionId = first 16 bytes of SHA-256(UTF8("collab-runtime/suggestion-id/v1") || 0x00 || canonical_cbor(operation-id of the 84))
```

- I1. The 129, 80, and 84 payloads carry no identity. Their identities are the values above.
- I2. The derivation is a pure function of the creating OperationId, which already is the identity of a real operation. Nothing is fabricated, and no author chooses an identity. A derived value that equals an existing identity of the same kind is structurally invalid. With distinct OperationIds this requires a SHA-256 collision.
- I3. Each `owned_resource` field of a created component gets one fresh RText whose identity is `OwnedTextId`. No 129 names or adopts a TextId. Root-owned free text is unchanged: it stays root-owned and is created by the root text rules of ADR-0016 decision 3. The adoption sentence of `specs/003-document-component-model.md` section 4 is removed.
- I4. Hosts learn each new identity from the commit result. A later operation in the same change MAY name an identity created earlier in that change only if its host applied the derivation above to the OperationId that the operation will receive. The reducer verifies the match and rejects a mismatch as structurally invalid.

#### 2.2 Creation admission

A 129 operation is admitted only if all of the following hold. Failure rejects the change.

- C1. The derived ComponentId is not an existing identity (rule I2).
- C2. `definition-key` names exactly one entry of the effective registry (decision 6): the entry's `type_id`, `schema_version`, and `definition_hash` all match. The entry satisfies rule R-h.
- C3. Every key of `initial-fields` is a `profile_state` field of the definition. Each value validates against the field's `value_schema` (rule R4). Every required `profile_state` field is present. `profile_map` fields never appear, because maps start empty, and no reserved key appears in `initial-fields`.
- C4. Each `owned_resource` field of the definition gets one fresh RText (rule I3). The 129 always creates them, so no owned field can be missing.
- C5. `references` keys are exactly the `reference` fields of the definition. Each target satisfies the field's `target_definitions`, `scope_policy`, and `integrity` (`specs/003-document-component-model.md` section 5). A required reference must be present, and rule O4 applies to each strong_local target.
- C6. The envelope's `created-by` equals the operation's own OperationId. No provenance is fabricated.
- C7. The new component starts `Detached`. Placement is a separate 128 operation (decision 8.1).

```cddl
; Component envelope after ADR-0022. Keys of durable-state are field names
; or reserved core.* keys (core.block-suggestions, ADR-0024). The component
; identity is the derived ComponentId of rule I1.
component-envelope-v1 = [
  1, component-id, type-id, component-schema-version, state-scope: scope-id,
  created-by: operation-id,
  definition-hash: definition-hash,
  durable-state: component-durable-state,
  owned-resources: { * field-name => component-resource-identity },
  references: { * field-name => component-reference },
  extensions: { * tstr => canonical-value }
]
```

#### 2.3 Root texts (RT1, accepted by the owner 11-11-2026)

A root text is a free-standing RText that belongs to the document root and to no component. Before this addendum a root text came into existence when the first operation named its TextId, and a host chose that TextId. Both are removed. A root text has a creating operation and a derived identity, as every other created object does (rules I1 and I2). This addendum completes rule I3: root-owned free text stays root-owned and no component owns it, and its creation is the operation 36 below, not the first operation that names it. It also supersedes the `[0, TextId]` shape of the `root_owned_resources` entries of ADR-0017.

Operation 36, `root-text-create`, joins the operation set of decision 1 and the operation union.

```cddl
root-text-create = [36, []]
```

```text
RootTextId = first 16 bytes of SHA-256(UTF8("collab-runtime/root-text-id/v1") || 0x00 || canonical_cbor(operation-id of the 36))
```

- T1. Creation admission. A 36 is admitted only if its payload is the empty array and its derived RootTextId is not the identity of an existing text, root or owned (rule I2). A 36 carries no identity, and no host chooses one. Failure rejects the whole change (rule O3).
- T2. No implicit creation. A text exists only if its creating operation, the 36 of a root text or the 129 that owns it (rule C4), is part of the accepted history. No operation creates a text by naming it, and a TextId that no accepted operation created names no text.
- T3. Causal predecessor rule (extends rule O4). An operation 32, 33, 34, or 35 requires the creator of its text, the 36 or the owning 129, in its causal past or earlier in the same change at a lower `operation_index`. The causal past of a change is the set of changes reachable through its declared dependencies. A change whose declared dependencies are not all accepted is pending under SPEC-002 section 5, so a creator that has not arrived yet is awaited through the dependency that names it. A change whose dependencies are all accepted and whose text creator is not in its causal past is structurally invalid and rejects the whole change: the creator is concurrent with the change, absent from the accepted history, or at a higher `operation_index` of the same change. An operation on a text that no operation created is the absent case. By rule O4, operation 80 (comment-create) follows the same rule for the texts of both anchors.
- T4. Delivery independence. T3 is a function of the causal past of the change and of nothing else, so every replica reaches the same verdict for the same change in every delivery order. A forged operation that names a predicted RootTextId or OwnedTextId (any host can compute either, rule I4) without the creator in its causal past is refused identically on every replica, whether it arrives before or after the creator. The creating 36 or 129 stays accepted on every replica, and the text is created by it alone.
- T5. Root texts are rich: no `text_policy` restricts their operations 34 and 35.
- T6. Local authoring. A text command that names a text that no accepted operation created is refused with `InvalidRange` and creates nothing. The generic host command surface (decision 5) gains the step command `CreateRootText`, which lowers to one 36 and reports the created RootTextId. A later step of the same transaction names the reported identity, or applies rule I4. Its undo is a no-op (planner decision in RM4.6 P1; accepted by the owner 13-11-2026): the text stays, and the operations that wrote it are undone by their own entries.

```cddl
; host-command grammar (wire-protocol.cddl): tag 14 stays the atomic batch.
host-create-root-text = [15, []]

; created-identities list: kinds 0 (component), 1 (owned text), 2 (comment thread), and now
; 3 (root text).
created-kind = 0 / 1 / 2 / 3

; Canonical state: root_owned_resources holds one entry per root text, sorted by text-id.
root-owned-resource = [0, text-id: id16, created-by: operation-id]
```

- T7. Snapshot admission. Every entry of `root_owned_resources` records the OperationId of its creating 36. Admission checks, in this order: (a) each `text-id` equals the RootTextId derived from its `created-by`, the entries are unique, and root texts and owned texts form an exact disjoint partition of the texts of the snapshot; a violation is `OwnershipConflict`; (b) each `created-by` is covered by the actor clock of the snapshot, otherwise `InvalidSnapshot` with the invariant `operation_identity`; (c) rule O1a for texts: every run and every mark operation recorded in a text happens after the creator of that text through the actor clock, otherwise `InvalidSnapshot` with the invariant `text_ownership`. Check (c) also covers an owned text against its 129.
- T8. Migration. Fixtures and goldens that used a host-chosen text create that text first. Nothing verified becomes deferred, and no expected hash or class is edited by hand: every hash is regenerated from the reference implementation and re-verified by the independent oracle.

### 3. Field writes (130)

A 130 operation is admitted only if all of the following hold.

- P1. The component exists in the scope through an earlier 129 (rule O1).
- P2. `field` names a `profile_state` field or a `profile_map` field of the definition, or the reserved key `core.block-suggestions` (ADR-0024 decision 6). Owned, reference, and local fields are never written by 130, and text changes use operations 32 to 35.
- P3. `key` is null for a `profile_state` field and non-null for a `profile_map` field. Any other combination is invalid.
- P4. An immutable `profile_state` field rejects every 130 write. Immutability starts at creation.
- P5. A Set value validates against `value_schema`. For a `profile_map` field, the key validates against `key_schema` and the value against `value_schema`.
- P6. Clear is valid only for an optional `profile_state` field or a `profile_map` key. Clear on a required field is invalid. A profile that forbids clearing (ADR-0023, the dataset cell rule) rejects Clear for its keys.
- P7. The write is applied through the register rules of decision 4. Lifecycle does not gate it (rule O2).

### 4. Field kinds and causal registers

Every `profile_state` value and every `profile_map` entry is one causal multi-value register. The rules generalize ADR-0013 exactly: the algorithm, the antichain, the visible-value rule, and the non-truncation rule are those of ADR-0013 with the dataset cell replaced by any register.

The field kinds are:

| Kind | Canonical | Written by | Notes |
| --- | --- | --- | --- |
| `owned_resource` | yes, as the `owned-resources` binding | text operations | `primitive` is `RText`; `text_policy` is `rich` or `plain` |
| `profile_state` | yes, one register | 129 (initial value) and 130 | immutable flag per field |
| `profile_map` | yes, one register per key | 130 with a key | `key_schema` and `value_schema`; never required |
| `reference` | yes, in `references` | 129 only | non-owning; immutable |
| `local` | no | local state only | `derived`, `user_scoped`, or `presence` |

`text_policy` has two values. `rich` allows formatting marks (34), inline atoms (35), and suggestion marks. `plain` rejects formatting marks, format suggestions, and inline atoms, so a `plain` RText carries no formatting and no inline atoms. A `plain` RText admits the insert and delete suggestion marks `core.suggestion:<hex>` of ADR-0024 decision 3, because those are review metadata and not content formatting. ADR-0023 uses `plain` for code and equation text. The policy of the owning definition is checked for operations 34 and 35 under rule O4.

Register rules:

- R1. A register is a non-empty set of candidates `[operation-id, mark-value]`. Candidates are pairwise causally concurrent, and they are sorted by OperationId bytes. OperationIds are unique within one register. One OperationId MAY appear in several registers of one component (for example, the initial values of a 129) and in the message, status, and inline lists of ADR-0024. Every candidate OperationId is covered by the accepted actor clock (the identity rule of ADR-0013). A snapshot that violates R1 is structurally invalid.
- R2. Applying a write W with OperationId w to register r:
  1. If a candidate with OperationId w exists and has the same value, the write is an idempotent no-op. If it has a different value, the state is structurally invalid.
  2. If W happens before any existing candidate, W is discarded.
  3. Otherwise every candidate that happens before W is removed, and W is inserted.
  Operations inside one change use `operation_index`: an earlier operation in the same change happens before a later one.
- R3. The visible value is the value of the candidate with the greatest OperationId in the antichain. If that candidate's mark-value is Clear, the field or key has no value. Candidates are compared only by OperationId, because all candidates are pairwise concurrent. This resolves the non-transitivity noted in ADR-0013 without a pairwise winner.
- R4. Every candidate value validates against the field's `value_schema` (or the key and value schemas of a `profile_map`) when the write is admitted. An invalid value rejects the whole containing change.
- R5. The register is never capped or truncated. Growth is bounded by the snapshot admission budget and by whole-document live-state quotas (S0), as ADR-0013 requires.
- R6. A write that changes the antichain but leaves the visible value unchanged changes canonical state and its hash, and emits no `ComponentChanged` patch (decision 9).

The canonical durable state is:

```cddl
; Every profile_state value and every profile_map entry is one register.
; A profile_state field maps to profile-register; a profile_map field maps to
; profile-map-registers. The kind is fixed by the definition and checked at admission.
component-durable-state = { * field-name => (profile-register / profile-map-registers) }
profile-map-registers = { * tstr => profile-register }
profile-register = [+ register-candidate]   ; sorted by operation-id bytes, pairwise concurrent
register-candidate = [operation-id, mark-value]

; value-or-clear encoding, unchanged: [0] is Clear, [1, value] is Set.
mark-value = [0] / [1, canonical-value]
```

Keys beginning with `core.` are reserved for the official kernel. The reserved durable key `core.block-suggestions` (ADR-0024 decision 6) is a `profile_map` that any component may carry. Manifest field names cannot contain a dot (`^[a-z][a-z0-9_]*$`), so no definition can collide with a reserved key.

The `value-schema` grammar below is closed. It replaces the open `{"type":"object"}` form of `value_schema` in `schemas/component-manifest.schema.json`. A value that does not match its schema is invalid.

```cddl
value-schema =
    { type: "null" }
  / { type: "bool" }
  / { type: "int", ? min: i64, ? max: i64 }
  / { type: "text", ? max_bytes: uint .le 65536, ? enum: [+ tstr], ? format: text-format }
  / { type: "bytes", ? exact_size: uint, ? max_bytes: uint .le 65536 }
  / { type: "array", items: value-schema, ? max_items: uint .le 65536 }
  / { type: "record", fields: { * tstr => record-field }, ? open: true }
  / { type: "one_of", options: [2* value-schema] }
  / { type: "any" }

record-field = { schema: value-schema, optional: bool }
key-schema = { type: "text", max_bytes: uint .le 512 }
; text-format is defined by ADR-0023 decision 4.
```

Records are closed by default. `open: true` admits additional keys whose values are unconstrained canonical values, within the global value limits. Canonical values contain no floats (`schemas/wire-protocol.cddl`, rule `canonical-value`). A manifest value schema therefore never admits a float, and a number that a host model stores as a float is represented by a canonical decimal text (ADR-0023 decision 4).

### 5. Profiles

`ComponentProfile` names a reviewed reusable state profile. It is not one Rust enum variant per block type. The closed set of profile identifiers after this ADR is:

```cddl
state-profile-id = "core.generic.v1" / "core.dataset.v3" / "core.derived-view.v1"
```

- `core.generic.v1` supports `profile_state`, `profile_map`, `owned_resource` (up to 64 per component), `reference`, and `local` fields, and the slot model of decision 8. It has no semantic rules beyond the field and slot rules.
- `core.dataset.v3` extends `core.generic.v1` with dataset invariants. It has the immutable `columns` field and the `cells` profile map. Its rules are stated in ADR-0023 decision 1.
- `core.derived-view.v1` extends `core.generic.v1` with reference-driven projections. It has the `source` reference and projection-local derived output. Its rules are stated in ADR-0023 decision 1.

Every profile supports the same generic command names, which the catalog lists per profile (replacing the typed Rust command names of the current catalog):

| Generic command | Operation |
| --- | --- |
| `CreateComponent` | 129 |
| `SetField` | 130 |
| `AppendRegistryDefinitions` | 131 |
| `InsertText`, `DeleteText` | 32, 33 |
| `SetMark`, `ClearMark` | 34 with Set or Clear |
| `InsertInline` | 35 (ADR-0024) |
| `CreateComment`, `AppendComment`, `SetCommentStatus` | 80, 81, 82 (ADR-0024) |
| `AttachComponent`, `MoveComponent`, `DetachComponent`, `TombstoneComponent`, `RestoreComponent` | 128 |

A definition's `commands` entries may name only these generic commands, and only those that its profile lists. A manifest therefore cannot introduce a command that needs Rust code.

Changed payload or command semantics of a profile require a new profile identifier. New profiles require an accepted ADR and code (brief requirement; SPEC-003 section 3).

### 6. Registry: official base, content addressing, provenance, and append

R-a. Official base. The base of every document is the official definition set O. O is the set of definitions in the file `schemas/component-registry-official.json` (`registry_format` 1; `definitions` sorted by `type_id` and then `schema_version`) that the binary is built with. The SHA-256 of that file's bytes is pinned in `schemas/contract-versions.json`, and the build fails on a mismatch. O is a contract constant. It is not chosen per document, it is not reduced, and no document keeps a different base. Growth after creation happens only through 131 (rule R-d). A new official definition after the first release reaches existing documents as a 131 that carries the official bytes, or through a new O at a release boundary. This file replaces `schemas/component-registry-epoch-1.json` and the `build_official` literal in `kernel.rs`. The `@1` paragraph and heading definitions are not carried forward: they duplicate the `@2` definitions, and RM1's byte-preservation constraint ended with RM1.

R-b. Definition hash. Each definition is content-addressed:

```text
definition_hash = SHA-256(
  UTF8("collab-runtime/component-definition/v1") || 0x00 || canonical_definition_bytes
)
canonical_definition_bytes = deterministic CBOR of the component-definition-v1 map,
  with text keys sorted by encoded bytes and no floats.
```

R-c. Pinning. Every envelope pins `[type_id, schema_version, definition_hash]`. Every 129 names the same triple (decision 2). Resolution compares the exact hash. A component never resolves to the newest installed definition of its key.

R-d. Grow-only set. The effective registry of a document is O plus every definition introduced by an admitted 131. Entries are never removed or rewritten. Each entry outside O carries its provenance (rule R-p); O has none (amendment RR1).

R-p. Provenance. Every registry entry is `[definition-hash, definition, introduced-by]`, where `introduced-by` is a sorted set of distinct OperationIds. An admitted 131 that contains a definition hash adds its own OperationId to that hash's `introduced-by`, even when the definition is already present. The definition is then a no-op, but the provenance is not. A hash of O has no `introduced-by` list, and a 131 that carries a definition of O adds nothing for it (amendment RR1).

R-e. Key conflicts. Two different definitions with the same `(type_id, schema_version)` may both be in the set. Each keeps its own hash, and each component resolves its own hash. The reducer records a `DefinitionKeyConflict` diagnostic for every entry whose key is shared with another entry. The relay MAY refuse a later append that reuses a key already present in the room with different content. That refusal is a relay policy decision, not a merge rule.

R-f. Admission of 131. The operation is admitted only if every definition in it passes all of the following:

1. Manifest format 1 rules: identifier grammars, limits of `specs/003-document-component-model.md` section 9 (64 KiB per manifest; 256 fields, 32 slots, 64 commands, 64 capabilities), closed value schemas (decision 4), no reference to another schema, and `migration_policy` equal to `explicit_only`.
2. `state_profile` is one of the three identifiers of decision 5.
3. `type_id` matches `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$` and is at most 128 ASCII bytes.
4. A `type_id` with prefix `core.` is admitted only if the same definition hash is in O. Otherwise it is rejected. Integrators use a reverse-domain prefix (for example `com.irrumpe.kanban-card`) and SHOULD do so.
5. A definition whose hash is already in the set is an idempotent no-op for the definition, and its provenance is recorded (rule R-p). The same hash twice inside one 131 is rejected.
6. Removed. Count budgets are not checked at change admission. They are enforced as decision 8.5 states.
7. Each definition's generic command names belong to its profile (decision 5), and each capability identifier matches the identifier grammar.
8. Per-profile shape. `core.dataset.v3` requires exactly the fields `columns` (immutable, required, with the schema of ADR-0023 rule D1) and `cells` (a `profile_map` with the key and value schemas of ADR-0023 rules D2 and D3), and no other `profile_state` or `profile_map` field. `core.derived-view.v1` requires exactly one immutable `reference` field named `source` with `integrity` `strong_local`, `scope_policy` `same_scope`, and `target_definitions` equal to `[core.dataset@1]`. `core.generic.v1` has no extra requirement. A definition that fails this step is rejected at append. The check reads the change's own content, not the receiver's state.

R-g. Scope of app definitions. An app definition composes the existing profiles only. It has no custom reducer, no executable code, no remote schema URL, and no replication algorithm. This follows the non-goals of `VISION.md` ("Non-goals for the first implementation": arbitrary user-defined replication algorithms, and a complete plugin marketplace) and owner decision 3 (BK11). An app definition MUST NOT use a `core.` type identifier.

R-h. Causality. A 129 that names hash `h` is valid if and only if one of the following holds: `h` is in O; the entry for `h` has an `introduced-by` member that happens before the 129; or the entry has an `introduced-by` member that is an earlier operation of the same change. A hash of O is always a valid target; it has no `introduced-by` list (amendment RR1). Without that clause, a base definition carried by a later 131 would be invalid for every 129 that does not causally follow that 131.

R-i. Snapshot admission. (Amended by RR1, at the top of this ADR: the state names O by the SHA-256 of the official file and carries only the appended entries; the sentences below about entries of O are replaced by it.) The canonical registry state carries every entry, its provenance, and every diagnostic. Admission recomputes each `definition_hash` and validates each definition under rule R-f. It checks that every hash of O is present with exactly O's definition, and that every entry not in O has a non-empty `introduced-by` list. It checks that each `introduced-by` list is sorted, that its members are distinct, and that each member is covered by the accepted actor clock (the identity rule of ADR-0013). It recomputes the `DefinitionKeyConflict` diagnostics from the entries and rejects any mismatch exactly. A snapshot whose base is not O is refused as `ComponentRegistryMismatch`.

```cddl
; Document registry state, a field of canonical-state. Replaces component-registry-v1.
component-registry-state = [
  official: official-registry-sha256,   ; SHA-256 of the official registry file (amendment RR1)
  entries: [* registry-entry],          ; definitions appended by 131, sorted by definition-hash bytes
  diagnostics: [* registry-diagnostic]  ; recomputed from O plus the entries at admission
]
registry-entry = [definition-hash, definition: component-definition-v1, introduced-by: [* operation-id]]
registry-diagnostic = [definition-hash, reason: registry-diagnostic-reason]
registry-diagnostic-reason = 0          ; 0 = DefinitionKeyConflict

component-definition-v1 = {
  manifest_format: 1,
  type_id: tstr,
  schema_version: component-schema-version,
  state_profile: state-profile-id,
  fields: { * field-name => component-field },
  slots: { * field-name => component-slot },
  commands: [* component-command],
  anchors: [* anchor-family],
  capabilities: [* tstr],
  ? root_placeable: bool,              ; default true; see decision 8.2
  migration_policy: "explicit_only"
}

component-field =
    component-owned-field
  / component-profile-field
  / component-profile-map-field
  / component-reference-field
  / component-local-field

component-owned-field = {
  kind: "owned_resource", state_class: "replicated", required: bool,
  primitive: "RText", text_policy: "rich" / "plain"
}
component-profile-field = {
  kind: "profile_state", state_class: "replicated", required: bool,
  immutable: bool, value_schema: value-schema
}
component-profile-map-field = {
  kind: "profile_map", state_class: "replicated", required: false,
  key_schema: key-schema, value_schema: value-schema
}
component-reference-field = {
  kind: "reference", state_class: "replicated", required: bool,
  target_definitions: [+ component-definition-key],
  integrity: "strong_local" / "soft_loadable",
  scope_policy: "same_scope" / "same_document", immutable: bool
}
component-local-field = { kind: "local", state_class: "derived" / "user_scoped" / "presence", required: bool }

component-slot = { allowed_definitions: [+ component-definition-key], min: uint, max: uint / null }
component-definition-key = { type_id: tstr, schema_version: component-schema-version }
component-command = { name: field-name, runtime_command: generic-command-name, atomic: true }
generic-command-name = tstr              ; one name from decision 5
anchor-family = "text_point" / "text_range"
```

`anchor-family` is closed at text point and text range. Component, field, and cell anchors stay deferred (ADR-0016), and SPEC-010 is corrected by RM4.

The shared rules are in the CDDL above. `component-profile-field` and `component-owned-field` differ from the format-1 schema by two changes: `value_schema` is now required, and owned fields carry `text_policy`. `root_placeable` is an optional key. Each change is an in-place amendment under ADR-0021.

### 7. Hello negotiation (semantics; frames implemented by RM5)

The Hello frames carry two checks on the registry and one on profiles. The protocol version stays 4 (ADR-0021 decision 5), and RM5 implements the frames.

- H1. `ClientHello` carries `official-registry-sha256`, the SHA-256 of the official file of rule R-a, and `state-profiles`, the sorted set of state profile identifiers the client executes.
- H2. The server rejects the session with `ComponentRegistryMismatch` if the client's official SHA-256 differs from the room's. The rejection is terminal and is followed by `Close`. Its Nack carries the room's official SHA-256 in `required-official-registry`. This is the only registry equality at the handshake. It covers the base O and nothing else.
- H3. The server rejects the session with `UnsupportedStateProfile` only if some definition in the room's effective registry names a profile absent from the client set. The Nack carries the missing profiles in `required-state-profiles`.
- H4. A difference in appended definitions is never a handshake failure. Missing 131 operations arrive through change exchange and through the client catch-up of RM5 (SY1).
- H5. `ServerHello` carries the room's official SHA-256 and state-profile set. The client rejects the session if the official SHA-256 differs from its own, or if the profile set is not a subset of its own set.
- H6. A client that receives a 131 naming a profile it does not execute cannot validate it. It MUST NOT admit the change as mutable. It closes the session with `UnsupportedStateProfile` as a terminal failure. This implements ADR-0016 decision 5 and `specs/003-document-component-model.md` section 6.
- H7. A missing renderer is never a validation failure (ADR-0016 decision 5).
- H8. The registry identity of the earlier protocol (`component-registry-identity`, which carried an epoch) is removed. The recovery API adopts the registry state inside the stored snapshot and checks the official SHA-256 of rule R-a.

```cddl
; Replaces the registry fields of client-hello-frame and server-hello-frame in
; schemas/wire-protocol.cddl. Frame tags and the envelope are unchanged.
official-registry-sha256 = id32          ; SHA-256 of schemas/component-registry-official.json
state-profile-id-set = [+ state-profile-id]     ; sorted, no duplicates
client-hello-frame = frame-envelope<1, [
  max-frame-bytes: uint,
  presence: bool,
  change-body-versions: version-set,
  canonical-state-epochs: version-set,
  snapshot-blob-versions: version-set,
  official-registry-sha256: official-registry-sha256,
  state-profiles: state-profile-id-set
]>
server-hello-frame = frame-envelope<2, [
  max-frame-bytes: uint,
  presence: bool,
  change-body-version: uint16,
  canonical-state-epoch: uint16,
  snapshot-blob-version: uint16,
  kernel-state-hash,
  official-registry-sha256: official-registry-sha256,
  state-profiles: state-profile-id-set
]>
nack-frame = frame-envelope<9, [
  code: tstr,
  diagnostic: tstr,
  artifact: (artifact-kind / null),
  offered-versions: [* uint16],
  supported-versions: [* uint16],
  required-state-profiles: [* state-profile-id],
  required-official-registry: (official-registry-sha256 / null)
]>
; UnsupportedStateProfile requires a non-empty required-state-profiles list and a null
; required-official-registry. ComponentRegistryMismatch requires a non-null
; required-official-registry and an empty required-state-profiles list. Every other
; code uses null and empty lists.
```

### 8. Placement corrections (ADR-0018 amended in place)

8.1. One ordering rule (BK3). The placement reducer is the only ordering rule. The creation-order rule of `text_block_order`, of lowering, and of `validate_block_references` is removed. Initial placement is an explicit 128 `Attach`, in the same change as the 129 or in a later change. Rule O1 makes the 129 a causal predecessor of every 128 naming its component. The reducer therefore needs no synthetic log entry for creation, and `text_block_order` with an empty log returns an empty order.

8.2. Inverted anchors (BK2, owner decision 1), and root placement. For `Attach`, `Move`, and `Restore`, the rules are applied in the order of the table. The first matching row decides the result.

| Condition | Result |
| --- | --- |
| `target` is `ScopeRoot` and the component's definition has `root_placeable` false | skip, record `SlotConstraintViolation` |
| `before` is `End` and `after` is `Start` | skip, record `InvalidAnchorOrder` |
| `before` and `after` name the same component | skip, record `InvalidAnchorOrder` |
| a component anchor names the component being placed | skip, record `InvalidAnchorOrder` |
| a component anchor is not placed in `target` at least once before this step | skip, record `InvalidAnchorOrder` |
| both anchors are in `target` and `pos(before) < pos(after)` | insert immediately before `after` |
| otherwise, `before` is in `target` | insert immediately after `before` |
| otherwise, `after` is in `target` | insert immediately before `after` |
| otherwise | append at the end of `target` |

`root_placeable` is an optional manifest key (decision 6). It defaults to true. Only definitions that are meaningful solely inside a parent slot set it to false (decision 1 of ADR-0023). The flag does not restrict placement into a slot.

The positionally inverted case (`pos(before) > pos(after)`) falls through to the row that inserts after `before`, exactly as initial creation does today.

8.3. Restore re-attaches the tombstone cascade (BK6, owner decision 2). A `Tombstone` of component X cascades its attached descendants to `Detached`, as ADR-0018 section 3 already requires. The reducer records, as derived state for the replay of that step, the cascade set of the tombstone: each descendant D with its prior parent target, prior slot, prior index, and its position in the top-down (pre-order) traversal. The traversal enumerates every slot of a definition, including slot-family children named `<family>:<hex>`. The reference implementation's `cascade_detach_descendants` enumerates `def.slots` keys only and does not reach family children, so RM4 corrects it. The cascade record is derived, is never canonical, and is rebuilt on every replay.

A `Restore` of X runs as follows.

1. X is placed by the restore's own action, under the rules of decision 8.2 and the ordinary rules of section 3 of ADR-0018. If that placement is skipped, steps 2 and 3 do not run.
2. Let T be the latest accepted `Tombstone` of X that precedes the restore in the reducer's total order. For each descendant D of T's cascade set, top-down:
   1. If D is not `Detached` at this step, skip it silently. This covers concurrent restores, where the first restore already re-attached D.
   2. If any placement-log entry for D is ordered strictly between T and this restore in the total order, skip D and leave it `Detached`. The owner decision excludes components placed, detached, or tombstoned after that tombstone.
   3. If D's prior parent is not `Attached` after its own step, skip D, leave it `Detached`, and record `TargetUnavailable`.
   4. Otherwise insert D into its prior parent's prior slot, immediately after the nearest sibling that precedes D in its recorded prior order and is currently attached in that slot, or at the start of the slot if there is none. If the insertion would violate the slot's `allowed_definitions` or `max`, leave D `Detached` and record `SlotConstraintViolation`.
3. A descendant that was tombstoned after T is excluded by rule 2.2, because its own tombstone entry is ordered between T and the restore. A descendant that was detached or tombstoned by T itself is not in T's cascade set, because the cascade records only attached descendants. Neither is re-attached.

A restore never re-attaches a component whose prior parent was removed by an ordered operation after T, because rule 2.3 fails for it. The key-component check of ADR-0023 decision 2 (rule F2) is not applied to a cascade re-attach. A restored slot family is restored as it was.

8.4. Detach cascades are unchanged. Only tombstone cascades are reversible, by owner decision 2.

8.5. Budgets (BK7, with owner acceptance point 4). The caps of `specs/003-document-component-model.md` section 9 change, and the following budgets apply to each document.

| Budget | Limit | Scope |
| --- | ---: | --- |
| Components in state `Attached` or `Detached` | 65,536 | per scope |
| Components in state `Tombstoned` | 65,536 | per scope |
| Definitions in the effective registry | 1,024 | per document |
| Canonical-state values | 1,048,576 | per snapshot (accepted 20-11-2026, ADR-0025) |
| Encoded snapshot admission bytes | 64 MiB | per snapshot |

`MAX_PLACEMENT_LOG` (16,384) is removed. The placement log is bounded only by the 64 MiB snapshot admission budget. Placement-log compaction requires causal stability and is specified with SPEC-011 level 4.

- B-1. Budgets are not validity rules of a change. A valid, causally ready change is never rejected because a budget is reached. A count-based rejection would make acceptance depend on delivery order, which is the argument of ADR-0013.
- B-2. Local authoring keeps a reserve. It rejects a local command once the replica is within 1% of any count budget, that is, when a count reaches 99% of its limit, rounded up, and once the encoded state is within 1 MiB of the byte budget.
- B-3. The relay is the room's durability point. It refuses with the terminal Nack `LimitExceeded` any change whose admission would push the room past a budget in the table. The refusal is relay policy and not a merge rule. Local commit admits a change before the relay sees it (local commit never waits for the network), so the refused author's replica briefly holds a change the room does not have. The accepted sets converge once that author resynchronizes under rule B-5; every other replica only ever admits what the relay admitted. The relay applies the same refusal to a 131 that conflicts under rule R-e, when its policy refuses such appends.
- B-4. Snapshot admission refuses any state past a budget with `LimitExceeded`. Rule B-3 prevents a room from reaching such a state.
- B-5. The client path for a terminal refusal belongs to RM5. The refused change and its local dependents are reported to the host as rejected, and the client resynchronizes from the room.

8.6. Complexity inputs (BK4, BK5). These are design inputs that RM4 proves with deterministic tests (operation counts, bounded allocation, and asymptotic property tests). They do not authorize benchmarks.

- The placement reducer is incremental. It MUST produce the same `(states, diagnostics)` as a batch reference oracle that does not call the incremental code. The oracle is built in RM4 (BK13).
- Happens-before queries between placement entries use per-change version vectors, so they do not run a graph breadth-first search per pair. Compacted changes use the exact dependencies of the snapshot actor clock (SPEC-011). Two arbitrary compacted identities are never inferred to be causally related.
- Happens-before queries for register writes (rule R2) and for mark winners (ADR-0024 decision 4) cost O(1) per pair after the per-change version vectors are built. Each vector is built once per change and is derived, not canonical. A register write against c candidates costs O(c) pair queries. The winner of a scalar and key with m covering spans costs O(m^2) pair queries in the worst case.
- Kernel commits validate the candidate state incrementally, using the change delta and the affected components. They do not clone the runtime or validate a full snapshot per commit (BK5).

8.7. Diagnostics. The five placement reasons keep their codes 0 to 4. `DefinitionKeyConflict` is a registry diagnostic (decision 6, rule R-e), not a placement reason.

### 9. Patch list (patch-list version 1, amended in place)

Patches are projection-local and are never durable (SPEC-006 section "Patch examples"). The list is encoded as a definite CBOR array. Each patch is `[kind, payload]`, for every kind, including kinds 0 to 3.

| Kind | Patch | Payload |
| --- | --- | --- |
| 0 | `TextInserted` | `[text-id, start: uint, len: uint, text: tstr]` |
| 1 | `TextDeleted` | `[text-id, start: uint, len: uint]` |
| 2 | `MarksChanged` | `[text-id, start: uint, len: uint]` |
| 3 | `CommentChanged` | `[comment-id]` |
| 4 | `InlineChanged` (ADR-0024 decision 1) | `[text-id, start: uint, len: uint]` |
| 5 | `ComponentInserted` | `[component-id, parent: placement-target, index: u32]` |
| 6 | `ComponentRemoved` | `[component-id, old-target: placement-target / null, old-index: u32 / null, new-state: 1 / 2]` |
| 7 | `ComponentMoved` | `[component-id, old-target: placement-target, old-index: u32, new-target: placement-target, new-index: u32]` |
| 8 | `ComponentChanged` | `[component-id, field-paths: [+ field-path]]` |
| 9 | `DerivedChanged` | `[component-id]` |
| 10 | `SuggestionChanged` (ADR-0024 decision 6) | `[suggestion-id]` |
| 11 | `RegistryChanged` | `[definition-hashes: [+ definition-hash]]` |

`new-state` is 1 for `Detached` and 2 for `Tombstoned`. A `field-path` is `[field-name, key: (tstr / null)]`. Text positions are UTF-16 code units (ADR-0011 section 2 and SPEC-006).

```cddl
; suggestion-id is defined by ADR-0024 decision 6.
patch-list = [* patch]
patch =
    [0, [text-id, start: uint, len: uint, text: tstr]]
  / [1, [text-id, start: uint, len: uint]]
  / [2, [text-id, start: uint, len: uint]]
  / [3, [comment-id]]
  / [4, [text-id, start: uint, len: uint]]
  / [5, [component-id, parent: placement-target, index: u32]]
  / [6, [component-id, old-target: placement-target / null, old-index: u32 / null, new-state: 1 / 2]]
  / [7, [component-id, old-target: placement-target, old-index: u32, new-target: placement-target, new-index: u32]]
  / [8, [component-id, field-paths: [+ field-path]]]
  / [9, [component-id]]
  / [10, [suggestion-id]]
  / [11, [definition-hashes: [+ definition-hash]]]
  / [uint .gt 11, any]        ; unknown kind, tolerated (see rule P-U)
field-path = [field-name, key: (tstr / null)]
```

Rules:

- P-V. The kinds 0 to 3 keep their numbers, but every patch, including those kinds, is encoded as `[kind, payload]`. The kinds 4 to 8 of ADR-0011 section 2 are reassigned as listed above. `TextBlockChanged`, `DatasetChanged`, `TableViewChanged`, `ChartViewChanged`, and `ComponentPlacementChanged` are removed. Pre-release, no consumer depends on the old numbers or the old encoding (ADR-0021).
- P-I. Indices are positional. Siblings shift implicitly and get no patch of their own. Every cascaded or restored descendant whose state changes gets its own patch (BK8).
- P-C. `ComponentChanged` is emitted only when the visible value of a named field or key changes. A hidden candidate change emits no patch (rule R6, and the rule of ADR-0013 "Patch behavior").
- P-D. `DerivedChanged` is emitted when a projection derived from a component's state changes (for example table and chart projections from a dataset, or a table of contents from headings). The derived projection is not canonical.
- P-U. Unknown kinds MUST be tolerated. A consumer keeps the raw encoded bytes of an unknown patch, does not fail, and resynchronizes the target. The target is the component or text named by `payload[0]` when that element is a 16-byte identifier, and the whole document otherwise. A future kind that targets one component MUST place its target identifier first in its payload.

### 10. Limits

These limits are added to or replace the table of `specs/003-document-component-model.md` section 9. Hosts may only tighten them.

| Resource | Maximum |
| --- | ---: |
| Canonical definition bytes (`canonical_definition_bytes`) | 64 KiB |
| Definitions in the effective registry | 1,024 (budget, decision 8.5) |
| Components in state `Attached` or `Detached` in a scope | 65,536 (budget, decision 8.5) |
| Components in state `Tombstoned` in a scope | 65,536 (budget, decision 8.5) |
| `profile_map` key (`key_schema`) | 512 bytes |
| Fields and slots per definition | 256 and 32 (unchanged) |
| `value-schema` nesting depth | 32 (manifest JSON depth rule) |
| Owned RText per component | 64 (unchanged) |
| Register candidates per register | unbounded per decision 4, rule R5, within the snapshot budget |
| Encoded snapshot admission bytes | 64 MiB (unchanged; budget, decision 8.5) |

`MAX_PLACEMENT_LOG` and the separate per-operation caps are removed.

### 11. Add-a-block-type procedure

This is the brief's requirement, stated as a checklist. A block type that composes an existing profile follows it without any other change.

1. Choose one existing profile: `core.generic.v1` for fields, slots, and owned texts; `core.derived-view.v1` for reference-driven projections; `core.dataset.v3` for datasets. If no profile fits, stop. A new profile needs an accepted ADR and code.
2. Write the definition as manifest format 1, using only the closed value schemas, the generic command names of the profile, text-only anchors, and the capability grammar.
3. Validate it with the manifest validator (`tools/validate_component_manifests.py`, updated by RM4) and compute its `definition_hash`.
4. For a core type, add the definition to `schemas/component-registry-official.json`, the single source of official definitions. The manifests under `schemas/examples/` are folded into that file by RM4, and `schemas/component-catalog.json` keeps only the state profile command table of decision 5. For an app type, the integrator submits a 131 with the definition, using a reverse-domain `type_id`.
5. Add the optional renderer in the connector. A missing renderer does not change any contract.
6. Add conformance vectors for the definition, run the six-surface conformance runner, and confirm identical hashes across Rust, C, WASM, TypeScript, and Swift.

Forbidden for this procedure: a Rust enum variant, a new operation code, an FFI constant, a connector enum, or a new canonical version.

### 12. Goldens and independent verification (ADR-0021 decisions 4 and 5)

- G1. RM4 regenerates every golden whose bytes contain a removed operation, a changed canonical state, a registry hash, a Hello payload, a Nack payload, or a patch encoding. The affected files are `tests/conformance/vectors/block-kernel-v4-goldens.json`, `binary-v1-goldens.json`, `contract-goldens.json`, `contract-rejections.json`, `snapshot-rejections.json`, and the abstract command files `replication-v1-cases.json` and `text-v1-cases.json`, where a mark or a placement outcome changes. The patch encodings of kinds 0 to 3 change as well, because every patch is now `[kind, payload]`.
- G2. Every regenerated golden is produced or verified by an independent oracle. `tests/conformance/vectors/README.md` states that the binary goldens are generated by the reference implementation and that their SHA-256 domains were re-verified with Python `hashlib`. No tracked program does that today: `tools/` holds manifest validators and the conformance runner, and no golden generator. RM4 therefore builds an independent Python implementation under `tools/`. It covers strict deterministic CBOR encoding and decoding for change-body 2, canonical state 4, snapshot blob 4, and text-anchor 1. It covers every SHA-256 domain of `schemas/contract-versions.json`, including `collab-runtime/component-definition/v1`. It implements the register rules of decision 4, the batch placement reducer of decision 8.6, and a verifier for each golden family. It imports nothing from the runtime. RM4 records its size (source lines and vector families) in the brief's preflight before accepting it. This ADR does not estimate that size.
- G3. Literal negative vectors cover: a duplicate definition key with two hashes; a `core.` type identifier outside O; an unsupported profile in a 131; a 129 whose definition is not in the causal past; a 129 that carries an identity field; a 130 with Clear on a required field; a 130 with a mismatched key null; a register that is not an antichain; a 131 that repeats a hash in one operation; and a snapshot with a wrong `definition_hash`.

## Alternatives considered

1. Keep every current operation and add the generic ones (the audit target shape). Rejected. Typed creation remains a second ordering and validation path. BK3 and BK14 persist, and each new block type keeps a typed creation. ADR-0021 removes the pressure to keep the old path, because nothing persisted depends on it.
2. One operation per field kind (for example `set-text-field`, `set-list-field`, `set-map-entry`). Rejected. Each kind would be a new opcode, and each new kind would change the closed operation union. A keyed field write with a schema-checked value covers every kind.
3. Registry epochs advanced by `RegistryAppend` (the audit target shape). Rejected. A global epoch serializes independent appends from two replicas into a conflict, and it forces a whole-registry replacement. A content-addressed, grow-only set makes concurrent appends commute, and each component pins its exact hash.
4. Exact registry equality at Hello, over the whole effective registry (the earlier protocol). Rejected. A document cannot adopt a definition its peers do not yet pin, which is the SY5 failure. Profile capability negotiation admits every definition that the client can execute. Equality remains only for the official base O, which is a contract constant (decision 7).
5. Last-writer-wins for each field. Rejected. ADR-0013 already shows that a pairwise or greatest-identity winner diverges under concurrency. The register keeps the antichain and derives the visible value from it.
6. Storing a causal vector beside every candidate. Rejected. ADR-0013 option 4 repeats causal metadata per touched value. Happens-before comes from the change graph and version vectors instead (decision 8.6).
7. Keeping a typed profile per block type next to generic fields. Rejected. It keeps the typed match sites that BK11 and BK14 identify.
8. Keeping the creation-order rule as a fallback when the placement log is empty. Rejected. Two ordering rules give two answers for the same state (BK3). Decision 8.1 has one rule.
9. A count-based rejection of a replicated change when a budget is reached. Rejected for replicated admission, for the reason given in rule B-1. Budgets apply through local authoring, relay refusal, and snapshot admission (decision 8.5).
10. Keeping the `@1` paragraph and heading definitions beside `@2`. Rejected. They duplicate the current definitions, and RM1 ended the byte-preservation constraint that kept them (BK9).
11. Letting Restore re-attach every former descendant regardless of later operations. Rejected by owner decision 2, which excludes components placed, detached, or tombstoned after the tombstone.
12. Explicit identities chosen by the author, with a deterministic loser rule when two creations collide. Rejected. Collision handling would be a merge rule over identities, and a losing creation would silently lose its content. A derived identity has no collisions by construction (decision 2.1).
13. Adopting a root-owned TextId from a 129 (the SPEC-003 section 4 rule). Rejected. Adoption requires the author to name an existing identity, which reintroduces author-chosen identity. Root-owned text stays root-owned (ADR-0016 decision 3).

## Consequences

- RM4 regenerates the goldens listed in decision 12. The block-kernel-v4 literals change on purpose. This is the owner-approved end of the RM1 byte-preservation constraint, not a violation of ADR-0021 decision 6.
- RM4 amends these specs by section:
  - `specs/003-document-component-model.md`: section 2 (envelope with `definition-hash`, register durable state, derived identities); section 3 (grow-only registry, content addressing, provenance, `DefinitionKeyConflict`, the in-place format-1 rule, and the removal of the frozen format-1 clause); section 4 (no adoption; owned RText created by 129); section 5 (unchanged rules, reference fields pinned at creation); section 8 (the built-in table lists the three profiles and the definitions of ADR-0023); section 9 (limits of decision 10); section 10 (rules 8.1 to 8.5, the Restore cascade, root placement, and the budgets).
  - `specs/002-replication-model.md`: section 7 closes the operation-tag list at 0, 32 to 35, 80 to 82, 84 to 86, 128 to 131 (83 is unassigned), and removes 96 and 112 to 115; section 13 gains a note that a set winner uses the causal antichain (ADR-0024 decision 4). No change to the state or blob domains.
  - `specs/004-replicated-primitives.md`: section "Dataset cell register v1" is rewritten as the generic register rules of decision 4, with the dataset as one profile.
  - `specs/006-transactions-commands-patches.md`: the patch list (decision 9) replaces the examples and the K2 patch names.
  - `specs/008-sync-relay.md`: the relay refusal with `LimitExceeded` of decision 8.5 (rules B-3 and B-4) and the terminal Nack class.
  - `specs/007-sync-protocol.md` (implemented by RM5): the frame table, the Handshake section (decision 7), the Nack classes (`ComponentRegistryMismatch` and `UnsupportedStateProfile` are terminal), and the Room registry and recovery section.
  - `specs/011-snapshots-compaction.md`: the paragraphs on the epoch-1 registry seed and on Block Kernel state (`component_registry`, `component_placement`), and the counting of the snapshot budget.
- RM4 amends `schemas/wire-protocol.cddl` as shown in decisions 1 to 7, removes `component-registry-v1` and `component-registry-identity`, and changes `component-envelope-v1` and `canonical-state`.
- RM4 amends `schemas/component-manifest.schema.json` (closed `value-schema`, the `profile_map` kind, `text_policy`, `root_placeable`, the state profile enum, generic command names) and `schemas/component-catalog.json` (keeps only the state profile command table of decision 5).
- RM4 adds `schemas/component-registry-official.json` as the single source of official definitions. It folds the manifests under `schemas/examples/` into that file and removes them, removes `schemas/component-registry-epoch-1.json`, removes the `build_official` literal in `runtime/crates/collab-snapshot/src/kernel.rs`, replaces the template role of the epoch-1 file in `ComponentDefinition::from_json` with the per-profile check of rule R-f step 8, and updates `runtime/crates/collab-snapshot/build.rs`.
- RM4 updates `schemas/contract-versions.json`:
  - `/artifacts/change-body/versions/2/operation_tags` gains 35, 81, 82, 84, 85, 86, 129, 130, and 131, and loses 96 and 112 to 115.
  - `/artifacts/sync-protocol-frame/versions/4/requires_component_registry_identity` is replaced by the official-SHA-256 requirement, and the capability `component-registry-attestation` is re-described as the official-base check.
  - The supporting profile `component-registry-hash-profile` is retired, and the domain `collab-runtime/component-registry/v1` is removed.
  - The domain `collab-runtime/component-definition/v1` is added, and the registry file checksum and the patch-list write version are recorded.
- RM4 updates `tools/validate_component_manifests.py`, which currently enforces the frozen format-1 schema and the frozen epoch-1 registry (`FROZEN_REGISTRY_PATH`).
- RM4 corrects `cascade_detach_descendants` in `runtime/crates/collab-snapshot/src/kernel.rs` so that the cascade covers slot-family children (decision 8.3).
- RM4 migrates `runtime/crates/collab-runtime/src/kernel_tests.rs`, whose tests use the `children` and `aside` slots of the `@2` paragraph and heading definitions that decision 6 removes. The tests move to appended test definitions that the test declares through 131.
- RM4 regenerates the connector digest pins that the patch encoding and the registry bytes change. They are in `connectors/typescript/src/index.test.ts`, `connectors/react/src/index.test.tsx`, `connectors/swiftui/Sources/ArcaNineSwiftUI/ArcaConformanceRunner.swift`, `connectors/swiftui/Sources/ArcaNineSwiftUI/ArcaAbiTypes.swift`, and `connectors/swiftui/Tests/ArcaNineSwiftUITests/F1ConformanceVectorRunnerTests.swift`, and they are regenerated from the Rust suite output, as RM1 did.
- RM4 implements decision 8 with the incremental reducer, the batch oracle, and the version-vector causality described in decision 8.6.
- RM5 implements decision 7 (Hello frames), the relay refusal and its client path (decision 8.5, rules B-3 to B-5), and the catch-up paths of SY1, in the single protocol version 4. RM5 also amends SPEC-009 for blob storage where ADR-0023 decision 5 requires it.
- RM6 inherits the generic command set of decision 5 for the C ABI and WASM surfaces, including `AppendRegistryDefinitions`. RM6 exposes the registry state read and the block tree read (AB2).
- RM8 inherits the registry append path for every catalog definition (no epoch) and the three profiles.
- Superseded parts of ADR-0011, ADR-0013, ADR-0016, ADR-0017, and ADR-0018 are listed in the header. RM4 updates their status headers. This ADR does not edit them.
- Open risks: the owner acceptance points below. The field-value order dependence of the earlier draft is removed by ADR-0024 decision 6 and is no longer a risk.

### Owner acceptance points

1. Identities are derived from the creating OperationId: ComponentId, owned TextId, CommentId, and SuggestionId (decision 2.1). The 129 carries no identity field and no adoption path. The explicit-identity option with a loser rule was rejected (Alternatives 12).
2. The base registry is one contract constant O, and both Hello frames carry the official registry SHA-256. A base mismatch is the terminal `ComponentRegistryMismatch` Nack. This reinstates a check that an earlier draft of this ADR removed.
3. Registry entries carry `introduced-by` provenance, and a 129 for an appended definition needs a causal introducer (decision 6, rules R-p and R-h).
4. Count and byte budgets are not validity rules. The relay refuses, with terminal `LimitExceeded`, any change that would push a room past a budget. Local authoring keeps a reserve of 1% of each count budget and 1 MiB of bytes. The relay may refuse a conflicting 131 (decision 8.5).
5. The general causal-past rule O4: a dependent operation requires its predecessor in causal past or earlier in the same change, and otherwise the change is pending or invalid (decision 1).
6. `root_placeable` is a manifest flag, and the reducer skips a root placement of a definition that sets it false (decision 8.2).

## Revisit when

- The first release is prepared. ADR-0016 immutability of `(type_id, schema_version)` and the post-release compatibility policy (including whether to renumber to 1, ADR-0021) are reinstated by an accepted ADR. Content changes to an official definition then require a new `schema_version`.
- A state profile beyond the three in decision 5 is needed, or a generic operation beyond 128 to 131 is needed.
- The overflow policy beyond the relay refusal of decision 8.5 is revised.
- SPEC-011 level 4 placement-log compaction is specified.
- An identity-preserving split or merge is specified (ADR-0024 decision 7). That amendment must land before the first release (owner decision 4).
