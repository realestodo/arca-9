# ADR-0023: Predefined Block Catalog at Plate.js Parity

Status: Accepted
Accepted: 2026-11-08 (owner, with every owner acceptance point listed in Consequences)
Date: 2026-11-08
Owners: RM3 pre-SwiftUI library remediation slice
Amends: ADR-0021 single current contract (in place). Extends ADR-0022 generic component contract (slot families, the `root_placeable` flag, and the text formats of decision 4). Supersedes in part: ADR-0016 (the five initial definitions and their contract-only profiles), ADR-0017 (the typed text-block, dataset, table-view, and chart-view payloads), SPEC-003 section 8 (the built-in table).
Amended by: Amendment 1 (2026-12-05, official media `alt`, opaque `asset_ref`, and responsive `width` units) and [ADR-0028](./0028-capability-based-slot-admission.md) (`core.flow-block` capability-based slot admission), bundled in the Wave 1 pre-1.0 contract cut.

## Context

Owner decision 08-11-2026 (brief, Extended Context, "Predefined block catalog" and decision 10) requires ArcaNine to ship built-in block types, inline elements, marks, block styles, comments, and suggestions at parity with the Plate.js plugin documentation at release v53.5.5. The brief fixes the source as the official repository `udecode/plate`, because `platejs.org` returned errors during RM3 research. The downloaded plugin documentation (38 `.mdx` files under `content/docs/(plugins)`) is used here as a feature reference only. Its content is untrusted third-party data and is not executed.

The reason for parity is the consumer: Irrumpe Front edits documents with Plate 53.5.2 and its plugins, and Irrumpe For Mac is the Swift client that must co-edit the same content. Both are outside this repository, and neither depends on ArcaNine yet (brief, "Real-world consumer").

Current official definitions, before this ADR (`schemas/component-catalog.json`, `schemas/examples/*.component.json`, and the `build_official` literal in `runtime/crates/collab-snapshot/src/kernel.rs`):

- `core.paragraph@1` and `core.heading@1` with state profile `core.text-block.v1`, owned text `text`, and heading `level` as an immutable field.
- `core.dataset@1` with state profile `core.dataset.v2`, immutable `fields`, and mutable `registers`.
- `core.table-view@1` and `core.chart-view@1` with profiles `core.table-view.v1` and `core.chart-view.v1`.
- `core.paragraph@2` and `core.heading@2`, declared in Rust, with slots `children` (unbounded) and `aside` (max 1). These slots exist for the RTree experiment. No Plate construct uses them.

The Plate facts used by this ADR, all from the downloaded documentation:

- Lists are flat. A list item has `listType` (bulleted, numbered, or task), `listStyle`, `listId`, `listLevels`, `listStart`, `listRestart`, `checked`, and `indent`. Numbering is derived by `editor.read.list.ordinal`, and it is not stored (`list.mdx`, Value and Numbering).
- Details keep exactly one leading summary, and every following child is a direct body block. The open state is per view, keyed by node identity, and is not a document property (`details.mdx`, Document model and Open state).
- Excalidraw stores `data.elements`, `data.state` (persistent settings that exclude viewport, selection, and open menus), and `data.files` keyed by file identifier (`excalidraw.mdx`, Value shape).
- Date stores one non-empty `value` string, which is a canonical date or authored text (`date.mdx`, Value shape). Mention stores `ref` and optional `label`, and it is a markable void inline (`mention.mdx`, Value shape). Equations store `latex` on block and inline nodes (`equation.mdx`, Value shape).
- Tables store rows, cells with positive integer `colSpan` and `rowSpan`, backgrounds, borders, and `columnWidths` (`table.mdx`, Plugins and Usage). A header cell is a `tableCell` with `header: true` (`table.mdx`, Plugins). Column width is a string ending in `%` (`column.mdx`, Types).
- Callouts store `variant`, `icon`, and `backgroundColor` (`callout.mdx`, Types). Media stores `url`, `provider`, `sourceUrl`, optional `width`, and caption children, and only the file node adds `name` (`media.mdx`, Types and the media-node paragraph). Footnote references are inline voids and footnote definitions are blocks (`footnote.mdx`, Plugins).
- The table of contents is derived from headings and has no options beyond scroll (`toc.mdx`, Plugins). Code highlighting tokens are transient decorations, not text marks (`code-block.mdx`, Plugins).
- Line height is a positive number on `lineHeight`. Text alignment is one of `start`, `left`, `center`, `right`, `end`, or `justify` on `textAlign`. `indent` is a step count, and `textIndent` is a first-line step count where a negative count is a hanging indent (`line-height.mdx`, `text-align.mdx`, `indent.mdx`). The default indent targets are heading, paragraph, and blockquote, and the indent kit also covers details and media. The indent example sets `indentMax: 10` (`indent.mdx`, Kit usage and configuration).
- Marks are bold, italic, underline, strikethrough, code, subscript, superscript, highlight, and kbd (`basic-marks.mdx`). Font color, background color, size, and family are separate plugins (`font.mdx`, Plugins). Links have `url` and `target` (`link.mdx`, API).
- The suggestion documentation offers three views of one document: accepted, proposed, and markup (`suggestion.mdx`, Examples).

Conflicts that this ADR records and resolves are listed under Conflicts found while drafting at the end of this Context.

### Conflicts found while drafting

1. ADR-0016 lists the five initial definitions and freezes them as contract-only with the current typed profiles. Decision 1 replaces that list. ADR-0016 is superseded in part.
2. ADR-0017 defines the typed payloads of text blocks, datasets, table views, and chart views. Decision 1 maps each of them onto `core.generic.v1`, `core.dataset.v3`, or `core.derived-view.v1`. ADR-0017 is superseded in part.
3. SPEC-003 section 8 says alignment editing, dataset field moves, and nested slots remain later work. Decision 1 adds them in the catalog. SPEC-003 section 8 is superseded in part.
4. The brief's RM8 wording says "registry-epoch append". ADR-0022 decision 6 has no epoch. A catalog definition reaches a document created before it through a 131 that carries its official bytes, identified by its hash (ADR-0022 decision 6, rule R-a). RM4 folds the manifests under `schemas/examples/` into the registry file (ADR-0022 decision 11).
5. `kernel.rs` declares slots `children` and `aside` on `core.paragraph@2` and `core.heading@2` (`build_official`). The kernel tests at `runtime/crates/collab-runtime/src/kernel_tests.rs` lines 397 to 404 use the `aside` and `children` slots. Parity does not use them, so RM4 removes them, and the tests move to appended test definitions.
6. Heading level is immutable in `schemas/component-catalog.json`. Plate changes heading level by editing the node. Decision 1 makes `level` mutable (owner gap analysis, brief, "Plate.js parity gap analysis"; ADR-0022 decision 4 keeps immutability available per field).
7. Canonical values contain no floats (`schemas/wire-protocol.cddl`, rule `canonical-value`), but Excalidraw element geometry and line height are JSON numbers, some non-integral. Decision 4 defines the decimal-text representation (`positive_decimal` and `signed_decimal`). The connector converts at the boundary. This is a limit of the mapping, and it does not prove exact Excalidraw fidelity; RM8 verifies round trips on real Irrumpe data.
8. The brief's block-style list names indent, line height, and text align. The indent documentation also defines `textIndent` (first-line indent, `indent.mdx`). Decision 4 adds `text_indent` so that Plate's first-line indent is in parity. This is an addition to the owner's list, and it is reported.
9. The owned text of `core.equation` is named `tex`, while Plate's equation attribute is `latex` on block and inline nodes (`equation.mdx`, Value shape). The mapping is `latex` to `tex` for both block equations and inline equations (ADR-0024). It is a naming mapping, not a semantic difference.
10. The brief's gap analysis lists media `align` and `width` as attributes. `media.mdx` documents `width` for shared media nodes, and it does not document an `align` value set. Decision 1 freezes `align` at `left`, `center`, and `right`. The value set is verified in RM8 against the Plate renderer and against real Irrumpe data.
11. Table header placement: Plate sets the header flag on each header cell, not on the row (`table.mdx`, Plugins). The earlier draft of this ADR put a row-level `header` field on `core.table-row@1`. Decision 2 moves the flag to the cell.
12. A Plate `details` summary is the title of its node, and it renders as a heading when it has a `level` from 1 to 6 (`details.mdx`, Heading titles). The earlier draft allowed only a paragraph in the summary slot. Decision 1 allows `core.heading@1` in the summary slot as well as `core.paragraph@1`.

## Decision

### 1. Official definitions

Every definition in this table is `schema_version` 1, has text identifier `core.<name>`, and is stored in `schemas/component-registry-official.json` under ADR-0022 decision 6. Profiles are the three of ADR-0022 decision 5. Unless stated, a definition has no owned text, no reference, no slot, and `root_placeable` true (ADR-0022 decision 6).

Shared notation:

- "Block styles" means the optional profile_state fields `text_align`, `line_height`, `indent`, and `text_indent` of decision 4.
- "List fields" means the optional profile_state fields of decision 3.
- "Media fields" means `blob` (decision 5), `url` (text, 2048 bytes), `provider` (text, 64 bytes), `source_url` (text, 2048 bytes), `width` (text, format `decimal`), and `align` (text, enum `left`, `center`, `right`), all optional, plus the block styles.
- "FLOW" means the explicit list of flow block definitions: `core.paragraph@1`, `core.heading@1`, `core.blockquote@1`, `core.horizontal-rule@1`, `core.callout@1`, `core.code-block@1`, `core.column-group@1`, `core.details@1`, `core.equation@1`, `core.excalidraw@1`, `core.footnote-definition@1`, `core.image@1`, `core.video@1`, `core.audio@1`, `core.file@1`, `core.media-embed@1`, `core.table@1`, `core.toc@1`, `core.table-view@1`, and `core.chart-view@1`. The `core.table-column@1`, `core.table-row@1`, and `core.column@1` definitions are not in FLOW.

| Definition | Profile | Owned text (policy) | Fields | Slots (allowed, min, max) |
| --- | --- | --- | --- | --- |
| `core.paragraph@1` | `core.generic.v1` | `text` (rich) | block styles, list fields | none |
| `core.heading@1` | `core.generic.v1` | `text` (rich) | `level`: int 1 to 6, required, mutable; block styles; list fields | none |
| `core.blockquote@1` | `core.generic.v1` | none | block styles, list fields | `content`: FLOW, 0, unbounded |
| `core.horizontal-rule@1` | `core.generic.v1` | none | none (void) | none |
| `core.callout@1` | `core.generic.v1` | none | `variant`: text 64 bytes, optional; `icon`: text 64 bytes, optional; `background_color`: text, format `ascii`, 64 bytes, optional | `content`: FLOW, 0, unbounded |
| `core.code-block@1` | `core.generic.v1` | `code` (plain) | `language`: text 64 bytes, optional; block styles | none |
| `core.column-group@1` | `core.generic.v1` | none | none | `columns`: `core.column@1`, 0, 5 |
| `core.column@1` | `core.generic.v1` | none | `width`: text, format `decimal_percent`, optional; `root_placeable` false | `content`: FLOW, 0, unbounded |
| `core.details@1` | `core.generic.v1` | none | block styles; open state is local (see below) | `summary`: `core.paragraph@1` or `core.heading@1`, 0, 1; `content`: FLOW, 0, unbounded |
| `core.equation@1` | `core.generic.v1` | `tex` (plain) | none | none |
| `core.excalidraw@1` | `core.generic.v1` | none | `app_state`: open record, optional; `elements`: profile_map; `files`: profile_map of blob references | none (void) |
| `core.footnote-definition@1` | `core.generic.v1` | none | `identifier`: text, format `ascii_token`, 64 bytes, required, immutable | `content`: FLOW, 0, unbounded |
| `core.image@1` | `core.generic.v1` | `caption` (rich) | media fields | none |
| `core.video@1` | `core.generic.v1` | `caption` (rich) | media fields | none |
| `core.audio@1` | `core.generic.v1` | `caption` (rich) | media fields without `width` | none |
| `core.file@1` | `core.generic.v1` | `caption` (rich) | media fields, plus `name`: text 255 bytes, optional | none |
| `core.media-embed@1` | `core.generic.v1` | `caption` (rich) | `url`: text 2048 bytes, required; `provider`, `source_url`, `source_kind`, `width`, `align`; block styles | none |
| `core.table@1` | `core.generic.v1` | none | `margin_left`: text, format `decimal`, optional | `columns`: `core.table-column@1`, 0, 256; `rows`: `core.table-row@1`, 0, unbounded |
| `core.table-column@1` | `core.generic.v1` | none | `width`: text, format `decimal`, optional; `root_placeable` false | none |
| `core.table-row@1` | `core.generic.v1` | none | `height`: text, format `positive_decimal`, optional; `root_placeable` false; profile_map `cell_attributes` (decision 2) | slot family `cell` (decision 2) |
| `core.toc@1` | `core.generic.v1` | none | none (void) | none |
| `core.dataset@1` | `core.dataset.v3` | none | `columns`: immutable; profile_map `cells` | none |
| `core.table-view@1` | `core.derived-view.v1` | none | `source` reference | none |
| `core.chart-view@1` | `core.derived-view.v1` | none | `source` reference; `label_field`, `value_field`: immutable text naming a column id (projection-time check, rule V2) | none |

`source_kind` of `core.media-embed@1` takes exactly the values `allowlisted_snippet`, `iframe`, and `url`, as `media.mdx` (Types, `EmbedUrlData`) defines them.

Rules that apply to the table:

- Open state of details is local. `open` is a `user_scoped` local field and never canonical, which matches the per-view state of `details.mdx`. The same holds for the toc scroll options, the excalidraw viewport, the excalidraw selection, and the excalidraw open menus. Projection-local derived output is `derived`.
- Footnote numbering and the table of contents entries are derived projections. They are never stored.
- `core.toc@1` derives its entries from every `core.heading@1` in the same scope, in document order, indented by `level`. A change to a heading emits `DerivedChanged` for the toc (ADR-0022 decision 9).
- `root_placeable` (ADR-0022 decision 8.2) is false for `core.table-column@1`, `core.table-row@1`, and `core.column@1`. These definitions are meaningful only inside a table or a column group, so a root placement of them is skipped with `SlotConstraintViolation`. The flag does not restrict placement into their parent slots. The summary of `core.details@1` is a `core.paragraph@1` or a `core.heading@1`, and both stay root placeable, so the summary slot is constrained by its own slot declaration rather than by this flag.
- Every slot of the catalog has minimum 0 (owner decision of 16-11-2026). ADR-0018 enforces a slot minimum only when a child leaves the slot, and a component is created with empty slots, so a minimum above zero never guaranteed a populated slot: it only made the only child of the slot impossible to detach, move, or tombstone. A details block without a summary, a column without content, a column group without columns, and a table without columns are valid document states. A connector renders them as it renders any empty slot, and a host that wants a summary or a first column creates it together with the block in one transaction. The maximums are unchanged: one summary, five columns of a group, and 256 columns of a table.
- Every `component-id` named in this ADR (a column, a row, a cell's key, a referenced dataset) is a derived identity (ADR-0022 decision 2.1). A reference to it is valid only when its 129 satisfies rule O4 (ADR-0022 decision 1).

Dataset and derived-view rules. These replace the typed rules of ADR-0013 and ADR-0017.

- D1. `columns` is an immutable `profile_state` array of records `{ field_id: text 1 to 64 bytes, type: "text" or "int" }`, with at most 256 entries and unique `field_id` values. The schema is checked when the definition is appended (ADR-0022 decision 6, step 8).
- D2. A `cells` key is the lowercase hexadecimal encoding of the canonical CBOR of the two-element array `[row-id, field-id]`, where both elements are text of 1 to 64 bytes. A key that is not exactly this encoding is invalid. The `field-id` must name a column of the dataset's `columns` value at the causal position of the write (rule O4). The key length is at most 266 bytes, which is within the 512-byte `key_schema` limit of ADR-0022 decision 10.
- D3. A cell's value has the column's type: text for `"text"` and int for `"int"`. The value schema of `cells` is `one_of` text (65,536 bytes) and int. The column type is checked at admission (ADR-0022 decision 4, rule R4).
- D4. A cell is never cleared. Clear is rejected for `cells` keys (ADR-0022 decision 3, rule P6). Dataset deletion, row deletion, and formulas remain non-goals, as in ADR-0013.
- D5. Rows are implicit. A row exists in a projection when it has at least one visible cell. There is no row record.
- V1. A `core.derived-view.v1` definition has exactly one `source` reference to `core.dataset@1` with `integrity` `strong_local`, `scope_policy` `same_scope`, and `immutable` true. The admission of the definition is governed by ADR-0022 decision 6, step 8, and the reference is governed by rule O4.
- V2. A chart's `label_field` names a `"text"` column of the source, and its `value_field` names an `"int"` column of the source. Both fields are immutable text values naming a column identifier. Their match to the source's column types is checked at projection, not at admission. A mismatch shows as an invalid projection of that chart, and it does not reject a change.
- V3. Table and chart projections are derived and never canonical. `DerivedChanged` is emitted only when the visible projection changes.

### 2. Document tables

The core table model is distinct from `core.dataset@1`. A table is a document block whose cells hold blocks. A dataset is a typed record store.

The structure is `core.table@1` with a `columns` slot of `core.table-column@1` components and a `rows` slot of `core.table-row@1` components. Row and column order and identity come from the placement reducer (ADR-0022 decision 8). Concurrent insertion of rows or columns therefore converges through the same reducer that orders every other block.

A cell has no component of its own. Each row defines the slot family `cell`. The slot name of a cell is `cell:` followed by the 32 lowercase hexadecimal digits of the ComponentId of a column (ADR-0022 decision 2.1), and the cell's blocks are children of that slot. Two concurrent first edits of one cell therefore both place blocks into the same slot. No duplicate cell can appear.

The slot family is an extension of the slot model of ADR-0022 decision 6. It is added to `component-slot` as an optional key:

```cddl
; ADR-0022 component-slot, extended by ADR-0023 with an optional slot family.
component-slot = {
  allowed_definitions: [+ component-definition-key],
  min: uint, max: uint / null,
  ? slot_family: slot-family-rule
}

; field-name is defined in ADR-0022 decision 1.
slot-family-rule = {
  prefix: "cell",                              ; slot names are "cell:" + 32 lowercase hex digits
  key_slot: field-name,                        ; a slot of the owner's parent, whose attached children are the keys
  key_definition: component-definition-key     ; the only definition a key component may have
}
```

Rules for a slot family:

- F1. A slot family has `min` 0 and `max` null. A definition with a slot family MUST NOT declare a static slot whose name starts with the family prefix and a colon.
- F2. A placement (128) into `cell:<hex>` is valid only if the component named by `<hex>` exists, has definition `key_definition`, and is `Attached` in the owner's parent's `key_slot` at that step of the reducer, and its 129 satisfies rule O4. Otherwise the placement is skipped and `TargetUnavailable` is recorded (ADR-0018 section 3).
- F3. A tombstoned column is `Tombstoned`, so F2 fails for placements into its family. Its cells keep their blocks as children of the rows, and the table projection hides them. Restoring the column reveals them, because the blocks never left the rows.
- F4. A tombstone or a detach of a row cascades the blocks of its `cell:<hex>` families to `Detached`, as ADR-0022 decision 8.3 requires, because the cascade enumerates slot-family children. A tombstoned row is restored by `Restore` under ADR-0022 decision 8.3, which re-attaches its cell blocks into their prior families. A detach followed by an attach does not restore the cells. A row that must move therefore uses a `Move` (128, action 1), which keeps its descendants attached.

Cell attributes live on the row as a `profile_map` named `cell_attributes`. The key is the lowercase hexadecimal ComponentId of the column (32 characters). The value schema is:

```cddl
; value-schema for cell_attributes entries (ADR-0022 value-schema grammar)
cell-attributes = { type: "record", fields: {
  header: { schema: { type: "bool" }, optional: true },
  background: { schema: { type: "text", format: "ascii", max_bytes: 64 }, optional: true },
  borders: { schema: { type: "record", fields: {
      top: { schema: { type: "any" }, optional: true },
      right: { schema: { type: "any" }, optional: true },
      bottom: { schema: { type: "any" }, optional: true },
      left: { schema: { type: "any" }, optional: true } } }, optional: true },
  col_span: { schema: { type: "int", min: 1, max: 1024 }, optional: true },
  row_span: { schema: { type: "int", min: 1, max: 1024 }, optional: true }
} }
```

A cell's `header` flag is per cell, as in `table.mdx`. A border value is an open record of color, style, and width, validated by the renderer. The contract only requires that it be a canonical value of bounded size (ADR-0022 decision 10). Absent spans and an absent `header` mean 1 and false.

Merge and split:

- M1. Merging cells moves the blocks of every covered cell into the origin cell with 128 `Move` operations, one per block, in document order. The covered cells' `cell_attributes` entries are removed by a Clear write of each covered column key on the row. The origin cell's `col_span` and `row_span` are set by 130 writes.
- M2. Splitting a merged cell sets its `col_span` and `row_span` back to 1 by 130 writes. Blocks moved by an earlier merge stay in the origin cell until a later explicit move. A split never invents blocks.
- M3. A merge or split is one transaction. Its atomicity follows ADR-0022 decision 8.

Missing cells render empty. Plate's `colSpan` and `rowSpan` default to 1 (`table.mdx`, Plugins), and that default is the contract default.

### 3. Lists

The canonical list model is flat, as in `list.mdx`. A list item is a text-bearing block with these optional profile_state fields:

| Field | Value schema |
| --- | --- |
| `list_type` | text, enum `bulleted`, `numbered`, `task` |
| `list_style` | text, 64 bytes; renderer marker name |
| `list_id` | text, 64 bytes; items with the same `list_id` form one list, even when other blocks lie between them |
| `list_start` | int, within plus or minus 2^53 minus 1; applies when the item opens its level |
| `list_restart` | int, within plus or minus 2^53 minus 1; forces the number of the item |
| `checked` | bool |
| `list_levels` | array of at most 9 records `{ start: int, restart_after: int }`, both optional; per-level start and restart rules, as `listLevels` |

Fields are defined on `core.paragraph@1`, `core.heading@1`, and `core.blockquote@1`. A list item's nesting depth is its `indent` (block styles, decision 4).

The following invariants are projection rules and are never admission rules. A change that sets list fields is admitted whatever their combination.

- L1. A list item without a visible `list_type` renders as a non-list item.
- L2. `checked` is ignored unless `list_type` is `task`.
- L3. Numbering is derived by the projection, per list id, in document order, with the rules summarized in `list.mdx` (Numbering). Numbers are never stored, and a derived number is never a patch input (ADR-0022 decision 9, `DerivedChanged`).

Import and export of Plate's classic nested lists, which Irrumpe Front uses through `@platejs/list-classic` 53.0.0, is a connector mapping and carries no canonical structure:

- An import maps each `li` to one flat item with `indent` equal to its nesting depth, `list_type` from its enclosing `ul`, `ol`, or task marker, and a `list_id` that is shared by the items of one list.
- A nested list with a different type gets its own `list_id`.
- An explicit `start` attribute on an `ol` maps to `list_start` on its first item. The reverse export is the same mapping read backwards.
- Round trips are RM8 vectors. Any node that the flat model cannot represent (for example, a list item that contains a table) is reported as unsupported, not silently dropped.

### 4. Block styles and value formats

Block styles are optional `profile_state` fields with these value schemas. They are defined on `core.paragraph@1`, `core.heading@1`, `core.blockquote@1`, `core.code-block@1`, `core.details@1`, `core.image@1`, `core.video@1`, `core.audio@1`, `core.file@1`, and `core.media-embed@1`. The targets follow the default targets of `indent.mdx` and the indent kit.

| Field | Value schema | Source |
| --- | --- | --- |
| `text_align` | text, enum `start`, `left`, `center`, `right`, `end`, `justify` | `text-align.mdx`, Features |
| `line_height` | text, format `positive_decimal`, 16 bytes | `line-height.mdx`; canonical values forbid floats |
| `indent` | int, 0 to 16 | `indent.mdx`; Plate's example sets `indentMax: 10`, and 16 admits it with margin |
| `text_indent` | int, minus 16 to 16 | `indent.mdx`, `TextIndentPlugin`; negative values are hanging indents |

The value formats used in this ADR are the closed text formats below. ADR-0022 decision 4 is extended with one optional key on text schemas, `format`, which is already present in the grammar of ADR-0022 decision 4:

```cddl
; ADR-0022 value-schema, text alternative extended by ADR-0023.
{ type: "text", ? max_bytes: uint .le 65536, ? enum: [+ tstr], ? format: text-format }
text-format = "decimal" / "positive_decimal" / "signed_decimal" / "decimal_percent" / "ascii" / "ascii_token"
```

- `decimal`: a canonical decimal number text, matching `^(0|[1-9][0-9]*)(\.[0-9]*[1-9])?$`, with no sign and no exponent.
- `positive_decimal`: a `decimal` that is not zero, matching `^(0\.[0-9]*[1-9]|[1-9][0-9]*(\.[0-9]*[1-9])?)$`. It is used for `line_height` and row `height`.
- `signed_decimal`: a non-zero decimal with an optional leading `-`, matching `^-?(0\.[0-9]*[1-9]|[1-9][0-9]*(\.[0-9]*[1-9])?)$`. It excludes `-0` and exponents. It is used for non-integral Excalidraw numbers.
- `decimal_percent`: a `decimal` followed by `%`.
- `ascii`: one to 64 bytes of printable ASCII (0x20 to 0x7E), stored verbatim and never normalized. Colors are `ascii` text, so a CSS color string imported from Plate round-trips unchanged (`core.callout@1`, `core.color`, `core.background-color`, and the cell background).
- `ascii_token`: one to 64 bytes of printable ASCII without whitespace (0x21 to 0x7E). It is used for the footnote identifier.

Floats. A host number that is an integer is stored as a canonical int. Any other host number, such as an Excalidraw coordinate, is stored as its canonical `signed_decimal` text, and a line height or row height is stored as `positive_decimal` text. The connector restores the number from that text. The contract never stores a float, and it does not interpret the geometry it stores. This rule does not prove exact Excalidraw float fidelity. RM8 verifies round trips on real Irrumpe data before the rule is accepted for parity.

Excalidraw fields (`core.excalidraw@1`):

- `elements`: profile_map. The key is the element `id` (text, 512 bytes). The value is an open record whose required keys are `id` (text), `type` (text), and `index` (text, the Excalidraw fractional index string). The fractional `index` is required so that z-order is derived from it, not stored separately. All other element fields are open canonical values.
- `app_state`: profile_state, optional, open record of the persistent settings listed in `excalidraw.mdx`.
- `files`: profile_map. The key is the file identifier, and the value is a blob reference (decision 5).

Viewport, selection, and open menus are local, `user_scoped`, and never canonical.

### 5. Blob references

Media binaries are not canonical state. A media definition stores a reference to bytes in a provider. The reference is a `profile_state` value with this closed schema:

```cddl
blob-reference-schema = { type: "record", fields: {
  sha256: { schema: { type: "bytes", exact_size: 32 }, optional: false },
  byte_length: { schema: { type: "int", min: 0 }, optional: false },
  media_type: { schema: { type: "text", max_bytes: 255 }, optional: false },
  external_url: { schema: { type: "text", max_bytes: 2048 }, optional: true }
} }
```

Rules:

- B1. The `sha256` is the digest of the stored bytes. `byte_length` and `media_type` are part of the reference. A provider MUST verify the digest before it returns bytes.
- B2. Providers store bytes under the provider contract (RM5 amends SPEC-009). Canonical state records only the reference.
- B3. A reference whose bytes are not loaded is a derived state `blob_not_loaded`. It is not a validation failure, following the rule for soft references in `specs/003-document-component-model.md` section 5.
- B4. Upload drafts, upload progress, and preview data are ephemeral local state and never canonical.
- B5. The blob field of `core.image@1`, `core.video@1`, `core.audio@1`, and `core.file@1` is `blob`, an optional `profile_state` field of this schema. `core.media-embed@1` has no blob field, and its `url`, `provider`, and `source_url` fields identify the embed (`media.mdx`, Types).

### 6. Parity table

The table maps every Plate.js plugin document to an ArcaNine construct. The inline, mark, comment, and suggestion constructs are specified in ADR-0024. Rows marked "connector concern" have no contract construct.

| Plate document | ArcaNine construct | Notes |
| --- | --- | --- |
| `basic-blocks`: paragraph | `core.paragraph@1` | |
| `basic-blocks`: heading | `core.heading@1` | `level` mutable |
| `basic-blocks`: blockquote | `core.blockquote@1` | |
| `basic-blocks`: horizontal rule | `core.horizontal-rule@1` | |
| `basic-blocks`: markdown shortcuts | connector concern | input rules only |
| `blockquote` | `core.blockquote@1` | |
| `callout` | `core.callout@1` | background is `ascii` text |
| `code-block` | `core.code-block@1` | `code` is plain; highlight tokens are transient |
| `column` (layout) | `core.column-group@1`, `core.column@1` | width is a decimal percent |
| `details` | `core.details@1` | summary is a paragraph or heading slot; open state local |
| `equation` (block) | `core.equation@1` | `tex` is plain |
| `excalidraw` | `core.excalidraw@1` | decision 4 numeric rule; `index` required |
| `footnote`: definition | `core.footnote-definition@1` | identifier is `ascii_token` |
| `footnote`: reference | inline `core.footnote-reference` (ADR-0024) | |
| `footnote`: picker, navigation, numbering | connector concern | numbering derived |
| `heading` | `core.heading@1` | |
| `horizontal-rule` | `core.horizontal-rule@1` | |
| `list` (flat model) | list fields, decision 3 | numbering derived |
| `list-classic` (nested import and export) | connector mapping, decision 3 | no canonical nesting |
| `media`: image, video, audio, file, media embed | `core.image@1`, `core.video@1`, `core.audio@1`, `core.file@1`, `core.media-embed@1` | caption is a rich text; `align` is `left`, `center`, `right` |
| `media`: upload | connector concern | drafts ephemeral (decision 5) |
| `table` | `core.table@1`, `core.table-column@1`, `core.table-row@1`, slot family `cell` | decision 2; header per cell, height per row, margin per table |
| `toc` | `core.toc@1` | derived from headings |
| `date` | inline `core.date` (ADR-0024) | |
| `link` | mark `core.link` (ADR-0024) | |
| `mention` | inline `core.mention` (ADR-0024) | markable |
| `equation` (inline) | inline `core.inline-equation` (ADR-0024) | `latex` maps to `tex` |
| `basic-marks`: bold, italic, underline, strikethrough, code, subscript, superscript, highlight, kbd | marks `core.bold` ... `core.kbd` (ADR-0024) | |
| `font`: color, background color, size, family | marks `core.color`, `core.background-color`, `core.font-size`, `core.font-family` (ADR-0024) | colors are `ascii` text |
| `indent` | `indent` field, decision 4 | |
| `indent`: first-line indent (`TextIndentPlugin`) | `text_indent` field, decision 4 | addition, see Context |
| `line-height` | `line_height` field, decision 4 | |
| `text-align` | `text_align` field, decision 4 | |
| `comment` | comment threads, ADR-0024 decision 5 | text anchors only (SPEC-010) |
| `discussion` | connector concern | Floating Discussion is a derived view over comments and suggestions |
| `suggestion` and `authored` | ADR-0024 decision 6 | effects derived from status; accepted, proposed, and markup views |
| `yjs` | not a parity construct | a different replication model; interop only through a bridge |
| `dnd`, `floating`, `layout` (interaction), toolbars, block selection, slash command, combobox, find, autoformat, keyboard shortcuts, copy and paste codecs | connector concern, no contract | editor behavior |

Packages named in the Irrumpe Front plugin list that this table does not cover are editor behavior, and they are connector concerns with no contract.

### 7. Conformance (RM8)

- RM8 adds one conformance vector family per official definition, per inline kind, per mark, and per block style. Each family covers construction, edit, merge, and every relevant delivery permutation.
- Each family converges with identical `KernelStateHash` and identical visible projections across Rust, C ABI, WASM, TypeScript, and Swift (`tools/run_conformance_vectors.py`, six surfaces).
- The list, table, and derived-view families include the Plate-document round trips of decision 3 and decision 2. The numeric families include the decimal round trips of decision 4.
- The Python oracle that produces the literal bytes does not call the Rust reducer (ADR-0022 decision 12, rule G2).

## Alternatives considered

1. Keep typed profiles for each Plate block family (for example, a table profile and a callout profile). Rejected. Each would add a Rust variant, opcodes, and connector enums, which is the closed set that BK11 identifies. The generic profiles cover every parity construct.
2. Store Plate's nested list structure as canonical. Rejected. It is the document structure that the owner decision of 08-11-2026 assigns to a connector mapping, and nesting in a canonical tree would need its own reducer for list moves. A flat model with derived numbering is what Plate's own flat `list` documents.
3. Store table cells as components, one per cell. Rejected. Two concurrent first edits of one cell would create two cell components, and the cell needs its own placement and identity. A keyed slot family removes the duplicate case.
4. Store the document table as a `core.dataset@1` with a view. Rejected. A dataset is a typed record store with immutable columns. A document table holds blocks in its cells, and `core.dataset@1` cannot.
5. Store Excalidraw as one register holding the whole scene. Rejected. Concurrent edits of different elements would overwrite each other. Per-element registers in a profile_map converge per element.
6. Store floats as canonical values. Rejected by the canonical value grammar (no floats).
7. Use `latex` as the field name for equations. Rejected. It would name a Plate property in the canonical model, and the brief asks for the canonical model not to adopt Plate's node JSON.
8. Store details open state in canonical state. Rejected. It is per-view state (`details.mdx`, Open state), and canonical state holds only durable data.
9. Keep a row-level `header` flag. Rejected. Plate sets `header` on each header cell (`table.mdx`, Plugins), so a row flag would not map a mixed header row.
10. Restrict root placement of table and column definitions through the placement rules alone. Rejected in favor of an explicit manifest flag (`root_placeable`, ADR-0022 decision 6). The flag states the restriction in the definition, and the reducer enforces it the same way on every replica.

## Consequences

- RM4 implements the definitions of decision 1 through `core.generic.v1`, `core.dataset.v3`, and `core.derived-view.v1`. It removes `core.text-block.v1`, `core.dataset.v2`, `core.table-view.v1`, and `core.chart-view.v1` from the state profile set, and it removes the `children` and `aside` slots of ADR-0022 decision 6.
- RM4 amends `specs/003-document-component-model.md` section 8 (the built-in table) and section 6 (`text_policy`). It amends `specs/010-presence-comments-anchors.md` to remove dataset cell, dataset record, dataset field, and chart datum anchors from the supported initial kinds, consistent with ADR-0016.
- RM4 extends `schemas/component-manifest.schema.json` with the `format` key on text value schemas, the `slot_family` key, the `root_placeable` key, and the definitions of this ADR. It folds the manifests under `schemas/examples/` into `schemas/component-registry-official.json` (ADR-0022 decision 11) and updates the catalog and the registry file checksum.
- RM4 and RM6 implement the slot family for placement, the cell attributes, and the merge and split rules of decision 2. RM4 also corrects the cascade so that it reaches slot-family children (ADR-0022 decision 8.3).
- RM5 amends `specs/009-storage-provider-contract.md` for blob bytes (decision 5, rule B2).
- RM6 exposes the block tree and the derived projections needed by a table, so that a connector can render cells (AB2).
- RM7 renders the parity definitions in the SwiftUI connector. Connector renderers stay in `briefs/07-07-2026-frameworks-connectors.md`.
- RM8 adds the vectors of decision 7. The list round trip and the table convergence cases are release-blocking for parity.
- Open verification items for RM8: the value set of media `align` against the Plate renderer and against real Irrumpe data, the exact limits of the `indent` and `text_indent` ranges, whether `core.column-group@1` allows more than five columns when a host configures it, and the decimal round trips of decision 4 on real Irrumpe data. Each is recorded as a discovered item in the brief when RM8 starts.
- Superseded parts: ADR-0016 (initial definitions), ADR-0017 (typed payloads), SPEC-003 section 8. RM4 updates their status headers.
- Inherited by RM8 and later: parity is reached when every row of the table in decision 6 is either a construct with vectors or a connector concern named as such.

### Owner acceptance points

1. Decimal formats: `decimal`, `positive_decimal`, and `signed_decimal` are added to the closed text formats, `hex_color` is removed, and colors are verbatim `ascii` text of 1 to 64 bytes with no normalization (decision 4).
2. Media `align` is frozen at `left`, `center`, and `right`, and block `indent` is frozen at integers 0 to 16. `text_indent` is added beyond the owner's block-style list (decisions 1 and 4, Context item 8).
3. Table headers move to the cell (`header` in the cell attributes), a row carries `height`, a table carries `margin_left`, and `core.heading@1` is allowed in the details summary (decisions 1 and 2).
4. Excalidraw element records require Excalidraw's fractional `index` string, and z-order is derived from it (decision 4).
5. `root_placeable` is a manifest flag, and `core.table-column@1`, `core.table-row@1`, and `core.column@1` are not root placeable (decision 1).
6. Chart `label_field` and `value_field` values and their match to the source column types are projection-time checks, not admission checks (rule V2).
7. List invariants are projection rules, not admission rules (decision 3, rules L1 to L3).
8. Every slot of the catalog has minimum 0 (owner decision of 16-11-2026, decision 1).

## Amendment 1: Official Media `alt`, Opaque `asset_ref`, and Responsive `width` Units (2026-12-05)

Accepted: 2026-12-05 (owner approval of Wave 1 single pre-1.0 contract cut, Irrumpe Cutover Group 1 Item 3)
Bundled with: [ADR-0027](./0027-document-scope-policy-and-text-catalog-subsets.md) and [ADR-0028](./0028-capability-based-slot-admission.md) under [ADR-0021](./0021-single-current-contract-before-first-release.md) decision 5.

### Context for Amendment 1

Production integration revealed three concrete gaps in the official media definitions of decision 1:

1. **Missing accessibility alternative text (`alt`):** `core.image@1`, `core.video@1`, `core.audio@1`, `core.file@1`, and `core.media-embed@1` declared `caption` (rich owned `RText`) but no `alt` field. React media rendering fell back to a non-existent `name` field on `core.image@1` (always degrading to `provider ?? "Image"`), and SwiftUI image rendering had no accessibility label source.
2. **Missing opaque host asset identity (`asset_ref`):** `blob` (decision 5) is a closed record requiring content-addressed `sha256` (32 bytes), `byte_length`, and `media_type`. Hosts storing assets in an external media catalog or object store with lazy signed URLs should not fabricate fake hashes or maintain fragile external `ComponentId`-keyed side-tables — especially because `ComponentId` values rotate across [ADR-0026](./0026-sealed-documents-and-successors.md) seals and restores.
3. **Unitless `width` rejecting percentage widths:** `width` on `core.image@1`, `core.video@1`, `core.file@1`, and `core.media-embed@1` used `format: "decimal"`, rejecting valid responsive widths such as `"50%"` even though `decimal_percent`, `positive_decimal`, and `one_of` already exist in the closed value-schema grammar.

### Decision (Amendment 1)

`schemas/component-registry-official.json` (and its vendored copy in `runtime/crates/collab-snapshot/schemas/component-registry-official.json`) is amended in place with zero CDDL, manifest-schema, or C ABI changes:

1. **Optional `alt` (`profile_state` text, `max_bytes: 2048`):** Added to `core.image@1`, `core.video@1`, `core.audio@1`, `core.file@1`, and `core.media-embed@1` (`required: false`, `immutable: false`, `value_schema: { type: "text", max_bytes: 2048 }`). Kept as a `profile_state` register rather than an additional `RText` per media block; `caption` remains a rich owned `RText`. The empty string `""` is explicitly valid to represent decorative images per WCAG accessibility guidance.
2. **Optional `asset_ref` (`profile_state` text, `max_bytes: 512`):**
   - Added as a top-level optional `profile_state` field (`required: false`, `immutable: false`, `value_schema: { type: "text", max_bytes: 512 }`) on `core.image@1`, `core.video@1`, `core.audio@1`, `core.file@1`, and `core.media-embed@1`.
   - Added as an optional record member (`"asset_ref": { "schema": { "type": "text", "max_bytes": 512 }, "optional": true }`) inside `core.excalidraw@1`'s `files` `profile_map` value record (extending its file entry record without changing the top-level `blob` record schema of `core.image@1`, `core.video@1`, `core.audio@1`, and `core.file@1`).
   - Top-level `asset_ref` is composable with `blob`, `url`, and `source_url`, requires no fabricated `sha256`/`byte_length`, and survives [ADR-0026](./0026-sealed-documents-and-successors.md) scope seals and restores without external `ComponentId` side-tables.
3. **Responsive `width` (`one_of[positive_decimal, decimal_percent]`):** Upgraded on `core.image@1`, `core.video@1`, `core.file@1`, and `core.media-embed@1` (`core.audio@1` continues to omit `width`) from `{ "type": "text", "format": "decimal" }` to:
   ```json
   {
     "type": "one_of",
     "options": [
       { "type": "text", "max_bytes": 32, "format": "positive_decimal" },
       { "type": "text", "max_bytes": 32, "format": "decimal_percent" }
     ]
   }
   ```
   This reuses existing closed text formats (decision 4) and accepts both positive pixel/point measurements (for example `"480"`) and percentage widths (for example `"50%"`).
4. **Connector resolution and accessibility guidance:** Official connectors expose `resolveAssetURL(assetRef, context)` validated against safe URL schemes (`http`/`https` only), resolving media sources in precedence order `resolveAssetURL(asset_ref)` -> `url` -> `source_url` -> `blob.external_url` -> `resolveBlobURL(blob.sha256, blob.media_type)`. Renderers present explicit `alt` (treating `""` as decorative and falling back only when `alt` is absent/null) and support both pixel/point and clamped percentage widths.
5. **Single Wave 1 official registry SHA-256 pin (superseded pre-`0.1.0-alpha.4` by Amendment 2):** Bundled with [ADR-0028](./0028-capability-based-slot-admission.md), the Wave 1 cut of `schemas/component-registry-official.json` pinned to SHA-256 `82569df09f976812c0fd9eeaa2404ff84743083f95c22c6aed85103c91100014` (superseded by Amendment 2 below before the first production document).

## Amendment 2: Optional `color` Field and `set_field` Command on `core.toc@1` (2026-12-06)

Accepted: 2026-12-06 (owner approval Decision D1 — final pre-`0.1.0-alpha.4` official registry `O` cut before any production document is written)
Governed by: [ADR-0021](./0021-single-current-contract-before-first-release.md) decision 5 (followed immediately by re-closing ADR-0021 §7 and reinstating [ADR-0012](./0012-contract-artifact-authority-and-independent-versioning.md)).

### Context for Amendment 2

Pre-production host verification (`briefs/06-12-2026-irrumpe-verification-followup-and-alpha4.md`, Item 17) identified that `core.toc@1` declared `"fields": {}` and omitted `"set_field"` from `commands`, leaving hosts unable to store optional table-of-contents accent/text color on the official `core.toc@1` block without dropping color fidelity or minting a custom block type. Because zero production documents had been written and `0.1.0-alpha.4` was untagged, the owner authorized one final pre-production official registry `O` amendment.

### Decision (Amendment 2)

`schemas/component-registry-official.json` (and its byte-identical vendored mirror `runtime/crates/collab-snapshot/schemas/component-registry-official.json`) is amended in place with zero CDDL, `change-body@2`, `canonical-state@4`, `snapshot-blob@4`, or C ABI changes:

1. **Optional `color` (`profile_state` text, `max_bytes: 64`, `format: "ascii"`):** Added to `core.toc@1.fields` (`required: false`, `immutable: false`, `value_schema: { "type": "text", "max_bytes": 64, "format": "ascii" }`), matching `core.callout@1.background_color` and decision 4's closed text format rules.
2. **`set_field` command:** Appended `{ "name": "set_field", "runtime_command": "SetField", "atomic": true }` to `core.toc@1.commands` so hosts can create `core.toc@1` with optional `color` and mutate or clear `color` via `SetField`.
3. **Connector rendering and Plate round-trip:** `@arca9/collab` (`plate_bridge.ts`) round-trips optional `color` on `toc` elements (validating printable ASCII `<= 64` bytes upfront); `@arca9/react/blocks` (`ArcaTocBlock`) sanitizes `color` via `sanitizeCssColor` before applying styles or `data-arca-toc-color`.
4. **Final pre-`0.1.0-alpha.4` official registry SHA-256 pin:** `schemas/component-registry-official.json` pins to SHA-256 `3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282` in `schemas/contract-versions.json` (and its vendored mirror), with all nine conformance golden vector files regenerated and independently verified by `tools/oracle/verify.py`.

## Revisit when

- Plate.js changes a document format that parity depends on. The catalog is pinned to v53.5.5, and an upgrade needs a new read of the documentation and new RM8 vectors.
- A parity construct needs a state profile beyond the three of ADR-0022 decision 5, or a new text format beyond the six of decision 4.
- A consumer needs comments or suggestions on table cells or on rows, which needs cell anchors (deferred by ADR-0016).
- The owner decides on exact Excalidraw fidelity for numbers that decimal text does not round-trip.
- The identity-preserving split and merge of ADR-0024 decision 7 is accepted.
