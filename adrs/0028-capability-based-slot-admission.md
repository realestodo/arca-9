# ADR-0028: Capability-Based Slot Admission for Official and Custom Containers

Status: Accepted
Accepted: 2026-12-05 (owner approval of Wave 1 single pre-1.0 contract cut)
Date: 2026-12-05
Owners: Wave 1 Pre-1.0 Contract Cut
Amends: [ADR-0021](./0021-single-current-contract-before-first-release.md) (single current contract, in place), [ADR-0022](./0022-generic-component-contract.md) (manifest format 1 `component-slot` and official definition set `O`), [ADR-0023](./0023-predefined-catalog-plate-parity.md) (official FLOW container slots and FLOW definition capabilities), [SPEC-003](../specs/003-document-component-model.md).

## Context

Under [ADR-0022](./0022-generic-component-contract.md) and [ADR-0023](./0023-predefined-catalog-plate-parity.md), every component slot declares only an explicit `allowed_definitions` list of exact `(type_id, schema_version)` keys. The six official FLOW container slots in `schemas/component-registry-official.json` — `core.blockquote@1.content`, `core.callout@1.content`, `core.column@1.content`, `core.details@1.content`, `core.footnote-definition@1.content`, and `core.table-row@1.cell` — hardcode only the 20 official `core.*@1` FLOW definitions.

Because the official definition set `O` is pinned by SHA-256 at build time and attested during the sync handshake (ADR-0022 rules R-a and H2), and because `core.*` definitions may not be modified via operation `131` (`RegistryAppend`), hosts cannot place custom app-defined content blocks (such as `com.irrumpe.gallery@1`, `com.irrumpe.bookmark@1`, or `com.irrumpe.figma-embed@1`) inside official callouts, blockquotes, columns, details bodies, footnote definitions, or table cells. At the same time, structural container slots (`core.details@1.summary`, `core.column-group@1.columns`, `core.table@1.columns`, `core.table@1.rows`) must remain strictly closed to their specific structural children, and host-defined top-level sections (such as `com.irrumpe.section@1`) must NOT be permitted to nest inside official FLOW containers.

## Decision

The single pre-1.0 contract is amended in place per [ADR-0021](./0021-single-current-contract-before-first-release.md) decision 5 in the same Wave 1 cut as [ADR-0027](./0027-document-scope-policy-and-text-catalog-subsets.md) and [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 1. Zero new opcodes, zero sync handshake schema changes, and zero C ABI changes are introduced.

### 1. `capability-id` and `component-slot.allowed_capabilities`

1. **`capability-id` grammar:** Define `capability-id = tstr .size (1..128)` in `schemas/wire-protocol.cddl` and `$defs.capability_id` in `schemas/component-manifest.schema.json`, sharing the exact `type-id` identifier grammar `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$` (1 to 128 ASCII bytes). `component-definition-v1.capabilities` uses `[* capability-id]`.
2. **Extended `component-slot` grammar:**
   ```cddl
   component-slot = {
     allowed_definitions: [* component-definition-key],
     ? allowed_capabilities: [+ capability-id],
     min: uint, max: uint / null,
     ? slot_family: slot-family-rule
   }
   ```
   - `allowed_definitions` is relaxed from `[+ component-definition-key]` (`minItems: 1`) to `[* component-definition-key]` (`minItems: 0`, maximum `64` entries).
   - `allowed_capabilities` is optional; when present it MUST contain `1..=64` unique valid `capability-id` strings.
   - **Non-empty admission invariant:** At least one of `allowed_definitions` or `allowed_capabilities` MUST be non-empty. A slot with `allowed_definitions: []` and no `allowed_capabilities` (or with `allowed_capabilities: []`) is refused at manifest and operation `131` admission with `InvalidComponentDefinition`.
   - `allowed_capabilities` does not name specific definitions, so it imposes no ADR-0022 rule R-h definition-visibility requirement at operation `131` admission.

### 2. Deterministic Placement Admission Rule

`ComponentDefinition` retains its parsed `capabilities: BTreeSet<String>` set in runtime memory rather than discarding it after manifest validation.

In `PlacementReducer::step()` and `restore_cascade()`, a component `child` whose pinned definition has key `K = (type_id, schema_version)` and capability set `C` is admitted by a parent slot (static slot or slot-family rule) with `(allowed_definitions, allowed_capabilities)` if and only if:

```text
K ∈ allowed_definitions  ∨  (∃ cap ∈ allowed_capabilities : cap ∈ C)
```

If neither holds, the placement is skipped with `PlacementConflictReason::SlotConstraintViolation` (`2`) (and refused locally by `placement_would_skip` with `InvalidComponentPlacement`).

This predicate is 100% deterministic and delivery-order independent: by ADR-0022 rules O1 and R-h, both the parent's pinned definition and the child's pinned definition (along with its immutable content-addressed `capabilities` set) are always fixed in the causal past of any operation `128` placement.

### 3. Official Registry `O` Updates (`core.flow-block`)

1. **Six official FLOW container slots ONLY** gain `"allowed_capabilities": ["core.flow-block"]` alongside their existing 20 explicit `allowed_definitions`:
   - `core.blockquote@1`: slot `content`
   - `core.callout@1`: slot `content`
   - `core.column@1`: slot `content`
   - `core.details@1`: slot `content`
   - `core.footnote-definition@1`: slot `content`
   - `core.table-row@1`: slot family `cell`
2. **All 20 official FLOW definitions** add `"core.flow-block"` (with each definition's `capabilities` array sorted cleanly) to their `capabilities` list:
   `core.audio@1`, `core.blockquote@1`, `core.callout@1`, `core.chart-view@1`, `core.code-block@1`, `core.column-group@1`, `core.details@1`, `core.equation@1`, `core.excalidraw@1`, `core.file@1`, `core.footnote-definition@1`, `core.heading@1`, `core.horizontal-rule@1`, `core.image@1`, `core.media-embed@1`, `core.paragraph@1`, `core.table@1`, `core.table-view@1`, `core.toc@1`, and `core.video@1`.
3. **Four non-FLOW official definitions** MUST NOT declare `"core.flow-block"`:
   `core.column@1`, `core.dataset@1`, `core.table-column@1`, and `core.table-row@1`.
4. **Structural slots remain strictly closed** (NO `allowed_capabilities`):
   - `core.details@1.summary` (`core.paragraph@1`, `core.heading@1` only)
   - `core.column-group@1.columns` (`core.column@1` only)
   - `core.table@1.columns` (`core.table-column@1` only)
   - `core.table@1.rows` (`core.table-row@1` only)
5. **Custom host usage and reserved `core.*` capability namespace (Decision D5, `2026-12-06`):**
   - Custom flow blocks (for example, `com.irrumpe.gallery@1`, `com.irrumpe.bookmark@1`) include `"core.flow-block"` in `capabilities` to become placeable inside all six official FLOW containers with zero future changes to `O`.
   - Custom top-level structural containers (for example, `com.irrumpe.section@1`) omit `"core.flow-block"` so they cannot nest inside callouts, blockquotes, columns, details bodies, footnote definitions, or table cells, while their own `content` slot may declare `"allowed_definitions": [], "allowed_capabilities": ["core.flow-block"]` (or mix explicit keys and capabilities).
   - **Reserved `core.*` capability identifiers (Tier 1 manifest admission):** Any capability identifier starting with `"core."` in `capabilities` or `slots.<name>.allowed_capabilities` MUST belong to the closed 10-item official `core.*` capability set declared in `O` (`core.chart-projection`, `core.comments`, `core.container`, `core.dataset-view`, `core.flow-block`, `core.shared-views`, `core.structured-data`, `core.table-projection`, `core.text-input`, `core.text-marks`). Undeclared `core.<unknown>` capability identifiers are rejected with `InvalidComponentDefinition` across `collab-snapshot`, `schemas/component-manifest.schema.json`, `tools/validate_component_manifests.py`, and `tools/oracle`. Custom definitions remain free to declare any of the 10 official `core.*` capabilities and any valid non-`core.*` vendor capabilities.

## Alternatives considered

1. **Host-side container cloning (hosts define custom `com.example.callout`, `com.example.table`, etc.).** Rejected: forces every host to fork all six official container definitions and duplicate rich React and SwiftUI container/table renderers while breaking portability with official `core.*` documents.
2. **Child-declared `extends_slots` (a custom definition names arbitrary official slots it wants to enter).** Rejected: inverts container ownership by letting any child manifest inject itself into structural slots such as `core.table@1.rows` or `core.details@1.summary` unless an additional slot opt-in flag is added anyway; capability matching expresses container opt-in directly and composes cleanly with custom containers and [ADR-0027](./0027-document-scope-policy-and-text-catalog-subsets.md) `scope_root.allowed_capabilities`.
3. **Allowing wildcard `"*"` in `allowed_definitions`.** Rejected: admits non-flow structural types (`core.table-row@1`, `core.column@1`, `com.irrumpe.section@1`) into flow containers, violating structural invariants.

## Consequences

- `schemas/component-manifest.schema.json`, `schemas/wire-protocol.cddl`, `tools/validate_component_manifests.py`, `tools/oracle/catalog.py`, and `tools/oracle/official.py` are updated to support `capability-id` and `allowed_capabilities`.
- `schemas/component-registry-official.json` (and its vendored copy in `runtime/crates/collab-snapshot/schemas/component-registry-official.json`) updated in the bundled Wave 1 cut (together with [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 1; superseded before `0.1.0-alpha.4` by [ADR-0023](./0023-predefined-catalog-plate-parity.md) Amendment 2, pinning `schemas/contract-versions.json` to `3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282`).
- After this Wave 1 cut, hosts can register unlimited custom flow blocks via operation `131` with zero future `O` churn and zero handshake breakage.
- Connectors that inspect slot eligibility (for example, slash menus, drag-and-drop targets, and block insertion guards) check `allowed_definitions` OR `allowed_capabilities` intersection against the candidate definition's `capabilities`.

## Revisit when

- Additional official container families introduce new well-known `core.*` capability namespaces beyond `core.flow-block` (for example, `core.inline-card` or `core.summary-block`), which requires an accepted ADR.
- A host needs negative capability exclusions (`denied_capabilities`) on a slot rather than explicit opt-in capability allowlists.
