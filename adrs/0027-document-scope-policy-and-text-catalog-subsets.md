# ADR-0027: Document Scope Policy, Sibling Field Uniqueness, Protected Definitions, and Owned Text Catalog Subsets

Status: Accepted
Accepted: 2026-12-05 (owner approval of Wave 1 single pre-1.0 contract cut)
Date: 2026-12-05
Owners: Wave 1 Pre-1.0 Contract Cut
Amends: [ADR-0021](./0021-single-current-contract-before-first-release.md) (single current contract, in place), [ADR-0022](./0022-generic-component-contract.md) (manifest format 1, `definition.commands` clarification, placement conflict reasons, and `text_policy`), [ADR-0026](./0026-sealed-documents-and-successors.md) (successor genesis policy carry-forward and reapply skip), [SPEC-003](../specs/003-document-component-model.md), [SPEC-005](../specs/005-text-engine.md), [SPEC-013](../specs/013-security-authz.md).

## Context

Collaborative document hosts need structural document invariants enforced by the ArcaNine engine and sync relay for every client surface (browser React/TypeScript, standalone thin clients, native SwiftUI, headless AI agents, and raw WebSocket peers), rather than relying on UI-only client guards:

1. **Scope-root structure and constrained leading area (Item 1a + Addition B):** A document may restrict `ScopeRoot` to a specific set of top-level definitions or capabilities (for example, host-defined section blocks), bound total root children, and permit a bounded leading prefix (for example, a leading `core.heading@1` with `level = 1`, optionally accompanied by empty `core.paragraph@1` spacer blocks during migration, or a single title-only heading) while banning arbitrary body blocks, `h2..h6`, or non-empty paragraphs at the root.
2. **Sibling field uniqueness (Item 1b):** A container or root scope may require that sibling components of a given definition carry unique identifying keys (for example, `section_key` on `com.irrumpe.section@1`), rejecting duplicate keys locally and at the relay while converging deterministically under concurrent offline creation.
3. **Structural protection of definitions (Item 1c):** Ordinary collaborators and AI agents with standard `"write"` tickets must be able to edit content inside protected structural containers without being able to create, attach, move, detach, tombstone, restore, or overwrite protected fields of those structural containers, whereas backend seeders and administrators must still be able to seed and reorganize them.
4. **Fine-grained owned-text mark and inline allowlists (Item 1d):** Before this ADR, `owned_resource` RText fields supported only `"rich"` (all 14 active formatting marks and all 4 inline kinds) or `"plain"` (neither). Hosts need per-field mark and inline allowlists both on custom definitions (at manifest admission) and as per-document overrides on official definitions (such as restricting heading marks or disallowing mentions in a title).

Two latent traps verified in the repository before this ADR are resolved here as well:

- **Declarative `definition.commands`:** Under [ADR-0022](./0022-generic-component-contract.md) decision 5, `component-definition-v1.commands` is validated at manifest admission and not retained on the in-memory `ComponentDefinition`. Omitting `MoveComponent`, `DetachComponent`, or `TombstoneComponent` from a manifest enforces nothing. This ADR clarifies `definition.commands` as declarative metadata only; action-level protection is governed exclusively by `scope_policy.protected_definitions` and the `SPEC-013` `"structural"` permission.
- **`TextPolicy::Plain` suggestion mismatch:** Prior to this ADR, snapshot admission exempted `MarkKeyClass::Suggestion` on `TextPolicy::Plain` while change materialization rejected all `TextMarkSpan` (`34`) operations on `Plain` (and ADR-0024 decision 6 suggestions are deferred beyond the first release). This ADR unifies `Plain` enforcement identically across command lowering, change materialization, and snapshot admission.

## Decision

The single pre-1.0 contract is amended in place per [ADR-0021](./0021-single-current-contract-before-first-release.md) decision 5 in one coordinated Wave 1 cut together with [ADR-0028](./0028-capability-based-slot-admission.md) and [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 1. `change-body` stays version `2`, `canonical-state` stays epoch `4`, `snapshot-blob` stays version `4`, `sync-protocol-frame` stays version `4`, `manifest_format` stays `1`, and frozen wire/environment tokens and C ABI v1.2 layouts stay unchanged.

Replicated change admission in ArcaNine MUST remain a pure function of `(change, causal_past)` so every replica reaches identical admission verdicts and identical `KernelStateHash` under every delivery permutation (ADR-0022 rules O1–O4, R-h, B-1). Enforcement is therefore separated into three CRDT-safe tiers.

### 1. Operation 132 (`scope-policy-set`), Canonical `scope_policy`, Host Command 19, and Read Query 9

#### 1.1 Wire grammar (`schemas/wire-protocol.cddl`)

```cddl
; Added to `operation` union in change-body@2 (schemas/contract-versions.json operation_tags += 132)
scope-policy-set = [132, scope-policy-v1]

scope-policy-v1 = {
  ? scope_root: scope-root-policy,
  ? protected_definitions: [+ protected-definition-rule],
  ? text_policy_overrides: [+ text-policy-override]
}

scope-root-policy = {
  allowed_definitions: [* component-definition-key],
  ? allowed_capabilities: [+ capability-id],
  ? max: uint,
  ? leading: scope-root-leading
}

scope-root-leading = {
  entries: [+ scope-root-leading-entry],
  max: uint .gt 0
}

scope-root-leading-entry = {
  definition: component-definition-key,
  ? field_equals: { * field-name => canonical-value },
  ? empty_texts: [+ field-name]
}

protected-action =
    "create"
  / "attach"
  / "move"
  / "detach"
  / "tombstone"
  / "restore"
  / "set_field"

protected-definition-rule = {
  definition: component-definition-key,
  protected_actions: [* protected-action],
  ? protected_fields: [+ field-name]
}

text-policy-override = {
  definition: component-definition-key,
  field: field-name,
  ? allowed_marks: [* mark-catalog-key],
  ? allowed_inlines: [* inline-kind-id]
}

scope-policy-entry = [operation-id, scope-policy-v1]
scope-policy-state = [entries: [+ scope-policy-entry]]

; Added to `canonical-state` map (omitted when no operation 132 has been admitted)
; ? scope_policy: scope-policy-state

; Added to `host-step-command` union (contract-versions.json host_command.command_tags += 19)
host-set-scope-policy = [19, [scope-policy-v1]]

; Added to `read-query` union (contract-versions.json generic-reads.query_tags += 9)
; / [9]   ; answered by scope-policy-view
scope-policy-view = scope-policy-state / null
```

#### 1.2 Canonicalization, bounds, and genesis-only admission (Rules SP1–SP5)

- **SP1 (Well-formed canonical `scope-policy-v1`):** Every optional map key whose value is absent or empty (`scope_root`, `protected_definitions`, `text_policy_overrides`, `allowed_capabilities`, `max`, `leading`, `field_equals`, `empty_texts`, `protected_fields`, `allowed_marks`, `allowed_inlines`) MUST be omitted from the CBOR map, giving a single bijective canonical encoding (`decode` -> `encode` is byte-identical):
  - `scope-policy-v1` MUST contain at least one of `scope_root`, `protected_definitions`, or `text_policy_overrides` (an empty map `{}` is rejected).
  - `scope_root.allowed_definitions`: `0..=64` unique `component-definition-key` entries, each with valid `type_id` (`^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$`, `1..=128` ASCII bytes) and `schema_version` (`1..=4294967295`), sorted ascending by `(type_id, schema_version)`. An empty list `[]` is permitted (for example, when root membership is granted via `allowed_capabilities` or `leading`, or when `ScopeRoot` is locked empty).
  - `scope_root.allowed_capabilities`: when present, `1..=64` unique valid `capability-id` entries, sorted ascending.
  - `scope_root.max`: when present, `0..=65,536`.
  - `scope_root.leading`: when present, `max` MUST be in `1..=65,536` (`>= 1`) and `entries` MUST have `1..=64` unique entries. For each entry: `definition` is a valid `component-definition-key`; `field_equals`, when present, MUST be non-empty (`1..=64` entries) with valid `field-name` keys (`^[a-z][a-z0-9_]*$`, `1..=64` bytes); `empty_texts`, when present, MUST have `1..=64` unique valid `field-name` entries sorted ascending and disjoint from `field_equals` keys.
  - `protected_definitions`: when present, `1..=64` rules with unique `definition` keys sorted ascending by `(type_id, schema_version)`. Each rule MUST declare at least one action in `protected_actions` (`0..=7` unique `protected-action` values sorted ascending) or at least one field in `protected_fields` (when present, `1..=64` unique valid `field-name` entries sorted ascending).
  - `text_policy_overrides`: when present, `1..=64` entries with unique `(definition.type_id, definition.schema_version, field)` tuples sorted ascending. Each entry MUST specify at least one of `allowed_marks` or `allowed_inlines`. `allowed_marks`, when present, MUST have `0..=14` unique values from the 14 active formatting `mark-catalog-key` values sorted ascending (suggestion keys are rejected). `allowed_inlines`, when present, MUST have `0..=4` unique values from the 4 `inline-kind-id` values sorted ascending.
  - Definitions named in `scope-policy-v1` need not be appended before operation `132`, allowing hosts to emit `131` (`RegistryAppend`) and `132` (`ScopePolicySet`) in either order at genesis.
- **SP2 (Pure causal-past genesis admission):** Operation `132` is admitted if and only if it satisfies SP1 AND neither a prior operation `132` nor any `ScopeRoot` placement (operation `128` whose `placement-action` targets `PlacementTarget::ScopeRoot`, i.e. `[0]`) exists in its causal past or earlier in the same change at a lower `operation_index`. Violations reject the entire change (ADR-0022 rule O3). Because this predicate depends solely on `(change, causal_past)`, every replica reaches the identical admission verdict in every delivery order.
- **SP3 (Concurrent offline genesis races and effective policy):** Two offline replicas may concurrently author distinct genesis operation `132` changes before any `ScopeRoot` placement. Both are causally valid under SP2 and both are retained in canonical `scope_policy = [entries]`, sorted ascending by `OperationId` bytes (`actor_id`, `actor_sequence`, `operation_index`). An idempotent replay of the same `(operation_id, policy)` is a no-op; the same `operation_id` with a different payload is structurally invalid. The **effective policy** of the scope is deterministically `entries[0].policy` (minimum `OperationId`). A relay MAY refuse a second conflicting operation `132` arriving after one is already durable in the room via terminal `RelayError::PolicyRefused` (mirroring ADR-0022 rule R-e for conflicting definitions).
- **SP4 (Canonical state omission & snapshot admission):** When no operation `132` has been admitted, the `scope_policy` key MUST be omitted from `canonical-state` (preserving existing canonical state hashes for scopes without a policy). When present, `scope_policy` MUST have non-empty `entries` strictly sorted and unique by `OperationId`, every `OperationId` MUST be covered by the snapshot's `actor_clock`, no two entries may be causally ordered (every pair is concurrent), no `ScopeRoot` placement entry in `component_placement.log` may causally precede any entry in `scope_policy.entries`, and every policy MUST satisfy SP1. `component_placement` `(states, diagnostics)` is recomputed under the effective policy `entries[0]` and verified for exact equality.
- **SP5 (Host command 19, undo, and read query 9):** `host-set-scope-policy = [19, [scope-policy-v1]]` lowers to operation `132`, creates no identities, has no undo (like operation `131`, scope policy is immutable once established), and requires local structural privilege (`AuthoringPrivileges { structural: true }`) and the `SPEC-013` `"structural"` permission on the relay. Read query `[9]` (`ScopePolicy`) returns canonical CBOR `scope-policy-view = scope-policy-state / null`, a pure function of canonical state.

### 2. Tier 1: Owned-Text Mark and Inline Subsets (`allowed_marks`, `allowed_inlines`) and Unified `Plain` Policy

1. **Manifest extension (`component-owned-field`):** An `owned_resource` RText field in `manifest_format: 1` gains two optional keys:
   - `allowed_marks`: optional array of `0..=14` unique active formatting `mark-catalog-key` strings (`core.bold`, `core.italic`, `core.underline`, `core.strikethrough`, `core.code`, `core.subscript`, `core.superscript`, `core.highlight`, `core.kbd`, `core.color`, `core.background-color`, `core.font-size`, `core.font-family`, `core.link`). Suggestion mark keys are refused.
   - `allowed_inlines`: optional array of `0..=4` unique `inline-kind-id` strings (`core.mention`, `core.date`, `core.inline-equation`, `core.footnote-reference`).
   - **Plain-text prohibition:** When `text_policy == "plain"`, BOTH `allowed_marks` and `allowed_inlines` MUST be absent; declaring either on a `"plain"` field (even as `[]`) is refused at manifest and operation `131` admission with `InvalidComponentDefinition`.
   - **Defaults on `"rich"`:** Omitting `allowed_marks` on `"rich"` permits all 14 active formatting marks (`MarkMask::ALL`); specifying `allowed_marks: []` permits zero marks (`MarkMask::NONE`). Omitting `allowed_inlines` on `"rich"` permits all 4 inline kinds (`InlineMask::ALL`); specifying `allowed_inlines: []` permits zero inline atoms (`InlineMask::NONE`).
2. **Zero-allocation enforcement:** In the runtime kernel, `TextPolicy` is represented as `Plain | Rich { marks: MarkMask, inlines: InlineMask }`. Because the creating operation `129` is always in the causal past of operations `34` (`TextMarkSpan`) and `35` (`TextInsertInline`) (ADR-0022 rules O4 and T3), checking `marks` on operation `34` and `inlines` on operation `35` in command lowering (`lower.rs`), change materialization (`materialize.rs`), snapshot admission (`generic.rs`), and the relay is 100% deterministic and delivery-order independent. Both `Set` and `Clear` of a disallowed mark key are refused.
3. **Unified `Plain` suggestion handling:** While suggestion marks (ADR-0024 decision 6) remain deferred beyond the first release, `TextPolicy::Plain` MUST reject ALL `TextMarkSpan` (`34`) operations (including `MarkKeyClass::Suggestion` and `MarkKeyClass::SuggestionFormat`) and ALL `TextInsertInline` (`35`) operations identically across `lower.rs`, `materialize.rs`, and `generic.rs`.
4. **Per-document narrowing (`scope_policy.text_policy_overrides` — Tier 2):** Official definitions in `O` keep their full `"rich"` manifests while individual documents may narrow them via `scope_policy.text_policy_overrides`. The effective authoring policy for `(definition, field)` is the **intersection** of the manifest's `TextPolicy` and the matching override's `allowed_marks` / `allowed_inlines` (an override can only narrow, never widen a `"plain"` field or a custom manifest's subset). `text_policy_overrides` are enforced at local authoring and at the relay durability gate (`RelayError::PolicyRefused`); they MUST NOT reject replicated changes during offline merge (`apply_change` / `apply_changes`) so hypothetical concurrent `132` vs `34`/`35` races never diverge.

### 3. Tier 2: Sibling Field Uniqueness (`unique_among_siblings`) and Scope-Root / Leading-Area Policy (Addition B)

#### 3.1 Sibling field uniqueness (`PlacementConflictReason::DuplicateSiblingKey = 5`)

- `component-profile-field` gains optional `unique_among_siblings: bool` (default `false`).
- **Admission rule:** `unique_among_siblings: true` is valid ONLY when `required: true` AND `immutable: true`. Declaring `unique_among_siblings: true` on an optional or mutable `profile_state` field is rejected at manifest and operation `131` admission with `InvalidComponentDefinition`. Requiring immutability guarantees a sibling key is fixed at operation `129` and can never collide retroactively through a later `SetField` (`130`).
- **Deterministic placement reduction:** In `PlacementReducer::step()` (`Attach`, `Move`, `Restore`) and `restore_cascade()`, for every `profile_state` field on the placed component's pinned definition with `unique_among_siblings == true`, the reducer compares the field's canonical CBOR bytes against every currently `Attached` sibling in the target slot (excluding the moving component itself on an in-slot `Move`) that shares the same `(type_id, schema_version)` definition key. If any sibling carries identical canonical CBOR bytes for that `(definition_key, field_name)`, the placement is deterministically skipped and records `PlacementDiagnostic { reason: PlacementConflictReason::DuplicateSiblingKey (5) }`.
- **Local authoring and relay enforcement:** Local authoring dry-runs `placement_would_skip` and refuses the command immediately with `InvalidComponentPlacement` (`DuplicateSiblingKey`), mutating nothing. The relay inspects `staged_placement_diagnostics()` before durable append and rejects batches that produce `DuplicateSiblingKey` with terminal `RelayError::PolicyRefused`. Under concurrent offline duplicate creation, canonical `Kahn + min OperationId` order elects one deterministic winner and leaves the loser `Detached` with `DuplicateSiblingKey` across every replica.

#### 3.2 Scope-root allowlist and CRDT-safe 2-layer leading-area enforcement (Addition B)

When an effective `scope_policy` contains `scope_root`:

- **Layer 1 — Deterministic `PlacementReducer` (100% replay-deterministic on live apply and `Snapshot::decode_canonical`):**
  - Layer 1 reads ONLY snapshot-durable immutable properties of each component: its pinned `(type_id, schema_version)` key, its pinned definition's `capabilities`, `scope_root.max`, `leading.max`, and any `leading.entries[*].field_equals` predicate whose target field is declared `immutable: true` in the component's pinned definition (whose single creation-time `Set` candidate is guaranteed preserved forever in `component-envelope-v1.durable_state` by ADR-0022 rule P4). Mutable `field_equals` entries and `empty_texts` are NOT evaluated by Layer 1 because snapshot state does not retain overwritten creation-time register values or pre-edit text contents.
  - When a `ScopeRoot` `Attach`, `Move`, or `Restore` is evaluated (with the moving component temporarily excluded from `siblings` on an in-root `Move`):
    1. If `scope_root.max` is `Some(max)` and `siblings.len() >= max` (for an attachment that adds a child to `ScopeRoot`), skip with `SlotConstraintViolation` (`2`).
    2. Classify the placed component against `scope_root`:
       - `matches_body`: its `(type_id, schema_version)` is in `scope_root.allowed_definitions`, OR its definition's `capabilities` intersects `scope_root.allowed_capabilities`.
       - `matches_leading`: `scope_root.leading` is `Some(leading)` AND at least one entry in `leading.entries` matches the component's `(type_id, schema_version)` AND every `immutable: true` field listed in `entry.field_equals` equals the component's immutable value.
    3. If `!matches_body && !matches_leading`, skip with `SlotConstraintViolation` (`2`).
    4. If `scope_root.leading` is `Some(leading)`, compute `k` = length of the maximal leading prefix of `siblings` whose elements satisfy `matches_leading`, and resolve the target insertion `index` from `(before, after)`:
       - Leading-only (`matches_leading && !matches_body`): requires `index <= k && k < leading.max`.
       - Body-only (`matches_body && !matches_leading`): requires `index >= k`.
       - Both (`matches_leading && matches_body`): requires `index >= k || k < leading.max`.
       - Any violation skips with `SlotConstraintViolation` (`2`).
  - Note that the placement kernel strictly rejects equal neighbor anchors (`before == after`) with `InvalidRange`. Authoring a leading title at `ScopeRoot` index `0` therefore uses `(before: Start, after: Component(root_children[0]))` when `ScopeRoot` is non-empty, and `(before: Start, after: End)` when `ScopeRoot` is empty.
- **Layer 2 — Live-state gate at local authoring (`DocumentRuntime`) and relay durability point (`RelayError::PolicyRefused`):**
  - On `Attach`, `Move`, or `Restore` targeting `ScopeRoot`: evaluates ALL `field_equals` predicates against **live** visible `fields` (including mutable fields such as `core.heading@1.level == 1`) AND evaluates ALL `empty_texts` predicates against **live** owned RText state (`visible_len == 0 && inlines.is_empty()`, e.g., `core.paragraph@1.text`). Using the live `matches_leading_live` predicate, computes `k_live` and enforces the exact same prefix and `leading.max` placement bounds: if the placement would fail Layer 2 (for example, placing `core.heading@1` with `level = 2` or a non-empty `core.paragraph@1` into the leading area, or placing a body block before a leading-only block), local authoring refuses immediately with `InvalidComponentPlacement` and the relay refuses with `RelayError::PolicyRefused`.
  - On `SetField` (`130`), `InsertText` (`32`), or `InsertInline` (`35`) targeting a component currently `Attached` in `ScopeRoot`: if the mutation would cause the post-mutation `ScopeRoot` children list to violate the live leading-prefix invariant (for example, changing a leading-only `core.heading@1`'s `level` from `1` to `2`, inserting text or an inline atom into a leading-only `core.paragraph@1`'s `empty_texts` `"text"` field, or mutating a leading component positioned before a leading-only sibling so it breaks prefix contiguity), local authoring refuses immediately and the relay refuses with `RelayError::PolicyRefused`.
  - During replicated offline merge (`apply_change` / `apply_changes`), Layer 2 NEVER rejects `SetField`, `InsertText`, or `InsertInline`, preserving delivery-order independence and bit-for-bit convergence across all replicas.
- **Irrumpe modes supported cleanly:**
  - *Stage 1 migration compatibility:* `leading: { entries: [{ definition: core.heading@1, field_equals: { level: 1 } }, { definition: core.paragraph@1, empty_texts: ["text"] }], max: 16 }` preserves empty spacer paragraphs while forbidding `h2..h6` and non-empty root paragraphs.
  - *Title-only mode:* `leading: { entries: [{ definition: core.heading@1, field_equals: { level: 1 } }], max: 1 }` restricts the leading prefix to a single `h1` title.

### 4. Tier 3: Protected Definitions and `SPEC-013` `"structural"` Permission

- **Room Ticket permission (`SPEC-013`):** Adds `"structural"` to the closed Room Ticket `perms` allowlist (`["read", "write", "comment", "seal", "presence", "structural"]`). `"write"` does **NOT** imply `"structural"` (`allows_structural()` is true iff `"structural"` is explicitly granted).
- **Protected rule semantics:** For each rule `{ definition, protected_actions, ? protected_fields }` in `scope_policy.protected_definitions`:
  - `"create"` protects operation `129` (`CreateComponent`) for `definition`.
  - `"attach"`, `"move"`, `"detach"`, `"tombstone"`, `"restore"` protect the corresponding operation `128` (`ComponentPlacement`) actions on any component whose pinned definition matches `definition`.
  - `CreateComponent` (`129`) `initial_fields` and `SetField` (`130`) on any component whose pinned definition matches `definition`:
    - When `protected_fields` is present (non-empty): ONLY `CreateComponent` `initial_fields` entries and `SetField` writes whose `field` is listed in `protected_fields` are protected (regardless of whether `"set_field"` is also in `protected_actions`).
    - When `protected_fields` is omitted (empty): ALL `CreateComponent` `initial_fields` entries and `SetField` writes on that component are protected if and only if `"set_field"` is listed in `protected_actions`.
- **Operations `131` (`RegistryAppend`) and `132` (`ScopePolicySet`) authorization:**
  - Operation `132` (`ScopePolicySet`) always requires `"structural"` on the relay and `AuthoringPrivileges { structural: true }` locally.
  - Operation `131` (`RegistryAppend` / `AppendRegistryDefinitions`) unconditionally requires `"structural"` on the relay (both before and after `scope_policy` is established) and requires `AuthoringPrivileges { structural: true }` locally whenever an effective `scope_policy` is established. In addition, `RelayRoomConfig::default().refuse_conflicting_definitions` defaults to `true` (fail-closed) so redefining an existing `(type_id, schema_version)` key is refused unless `--allow-conflicting-definitions` is explicitly passed.
- **Enforcement points:**
  - **Relay (`collab-ws` / `collab-relay`):** Evaluates `"structural"` authorization on BOTH embedded `ChangeBatch` and thin `CommandRequest` (including `Execute`, `Undo`, `Redo`, and `ExecuteReapplyPlan`) before durable append, refusing unauthorized operations with non-transient `Nack("Forbidden")`.
  - **Local runtime (`DocumentRuntime`):** Carries session-scoped `AuthoringPrivileges { structural: bool }` (default `false`; never canonical state) and refuses protected local commands and `SetScopePolicy` when `structural == false`. Connectors mirror the effective `scope_policy` read via query `[9]` for UX affordances.
  - **Replicated merge:** Offline replicated `apply_change` never gates on local `AuthoringPrivileges`, preserving CRDT convergence.

### 5. `ADR-0026` Seal and Restore Carry-Forward

- `seed_successor_from_snapshot` (used by both `ADR-0026` budget sealing and future checkpoint-seeded restore) MUST emit operation `132` (`ScopePolicySet`) carrying the predecessor snapshot's effective `ScopePolicyV1` (`entries[0].policy`) in the successor's genesis seed sequence — after any appended `131` definitions and strictly BEFORE any `ScopeRoot` placement `128` — whenever the source snapshot carries a non-empty `scope_policy`.
- `plan_refused_changes_reapplication` / `plan_refused_commands_reapplication` MUST skip operation `132` (`reapply-step` does not emit tag `19`), because the successor's genesis seed has already established its `scope_policy` before any user re-application runs.

### 6. Clarification of `ADR-0022` `definition.commands`

`component-definition-v1.commands` is **declarative metadata only** (describing generic runtime command bindings for tooling and manifest validation). Omitting a generic command such as `MoveComponent`, `DetachComponent`, or `TombstoneComponent` from a definition's `commands` array does NOT restrict runtime mutations. Enforcement of structural protection MUST use `scope_policy.protected_definitions` and `SPEC-013` `"structural"` tickets.

## Alternatives considered

1. **Enforce `definition.commands` omission as a hard kernel ban on `Move`/`Detach`/`Tombstone`.** Rejected: unconditional manifest bans would lock out backend seeders, template editors, and administrators from reorganizing or replacing sections, whereas `protected_definitions` + `"structural"` separates ordinary collaborators/agents from privileged structural writers.
2. **Enforce mutable `field_equals` and `empty_texts` inside `PlacementReducer::step()` using live state.** Rejected: `Snapshot::decode_canonical` replays `component_placement.log` against the post-edit canonical snapshot, where overwritten mutable register values and pre-edit text contents no longer exist; reading mutable state inside the placement reducer would cause snapshot decode to compute a different lifecycle state than live replay and fail snapshot admission. The 2-layer design keeps `PlacementReducer` 100% replay-deterministic while still blocking mutable violations at local authoring and the relay durability gate.
3. **Allow `unique_among_siblings: true` on mutable or optional `profile_state` fields.** Rejected: concurrent `SetField` writes could retroactively create key collisions between already-attached siblings without any placement operation, requiring non-local displacement rules. Restricting uniqueness to `required: true && immutable: true` makes sibling keys permanent creation-time facts checked solely at placement time.
4. **Enforce `text_policy_overrides` during replicated offline `apply_change`.** Rejected: a hypothetical concurrent offline race between genesis op `132` and a text operation `34`/`35` would make admission order-dependent. Custom definitions use Tier 1 manifest `allowed_marks`/`allowed_inlines` (always in causal past of `34`/`35`), while per-document narrowing of official definitions uses Tier 2 local + relay enforcement.

## Consequences

- `schemas/wire-protocol.cddl` adds `scope-policy-set` (`132`), `scope-policy-v1`, `scope-root-policy`, `scope-root-leading`, `scope-root-leading-entry`, `protected-action`, `protected-definition-rule`, `text-policy-override`, `scope-policy-entry`, `scope-policy-state`, `placement-conflict-reason` value `5` (`DuplicateSiblingKey`), optional `? scope_policy` on `canonical-state`, `host-set-scope-policy` (`19`), and `read-query` tag `9` (`scope-policy-view`).
- `schemas/component-manifest.schema.json` and `tools/validate_component_manifests.py` add `unique_among_siblings` on `profile_state` fields (requiring `required: true && immutable: true`) and `allowed_marks`/`allowed_inlines` on `owned_resource` fields (forbidden on `"plain"`).
- `schemas/contract-versions.json` (and its vendored copy in `runtime/crates/collab-snapshot/schemas/`) registers operation tag `132`, host command tag `19`, and read query tag `9` (`wire-protocol.cddl#scope-policy-view`).
- `specs/003-document-component-model.md`, `specs/005-text-engine.md`, and `specs/013-security-authz.md` are amended normatively.
- Native C ABI v1.2 structs and symbols remain unchanged in Wave 1; optional additive `arca_runtime_set_authoring_privileges` is deferred to Wave 5 (`native-abi` v1.3).
- Golden vectors and Python oracle probes are updated once across the bundled Wave 1 cut (ADR-0021).

## Revisit when

- A host requires mutable policy upgrades after genesis (which would require a versioned, causally ordered policy transition model with retroactive conflict resolution).
- ADR-0024 decision 6 (suggestions) is accepted and implemented, at which point `TextPolicy::Plain` suggestion mark handling is explicitly revisited for review metadata.
- Multi-scope documents introduce cross-scope structural policies.
