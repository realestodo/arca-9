"""The official catalog of ADR-0023 (with Amendments 1 and 2) and ADR-0028, restated from the ADR text.

`expected_definition` gives, for every `core.generic.v1` definition of ADR-0023 decision 1 (amended
by ADR-0023 Amendments 1 and 2 and ADR-0028), the exact fields, the exact slots, and the root placement
flag that the ADRs state. The oracle compares each definition of
`schemas/component-registry-official.json` with this table, so a registry file that drifts from the
ADRs fails here even when its SHA-256 pin was updated with it.

The three definitions of the dataset family (`core.dataset@1`, `core.table-view@1`,
`core.chart-view@1`) are not in this table: rules D1 to D4, V1, and V2 have their own checks.

Nothing here reads the registry file. Each constant cites the decision it restates.
"""

from typing import Any, Dict, List, Optional, Tuple

SAFE_INTEGER = (1 << 53) - 1


def _state(schema: Dict[str, Any], required: bool = False, immutable: bool = False) -> Dict[str, Any]:
    return {"kind": "profile_state", "state_class": "replicated", "required": required,
            "immutable": immutable, "value_schema": schema}


def _map(key_bytes: int, schema: Dict[str, Any]) -> Dict[str, Any]:
    return {"kind": "profile_map", "state_class": "replicated", "required": False,
            "key_schema": {"type": "text", "max_bytes": key_bytes}, "value_schema": schema}


def _owned(policy: str) -> Dict[str, Any]:
    return {"kind": "owned_resource", "state_class": "replicated", "required": True,
            "primitive": "RText", "text_policy": policy}


def _record(fields: Dict[str, Tuple[Dict[str, Any], bool]], open_record: bool = False) -> Dict[str, Any]:
    schema: Dict[str, Any] = {
        "type": "record",
        "fields": {name: {"schema": item, "optional": optional} for name, (item, optional) in fields.items()},
    }
    if open_record:
        schema["open"] = True
    return schema


# Decision 4, block styles table.
BLOCK_STYLES: Dict[str, Dict[str, Any]] = {
    "text_align": _state({"type": "text", "enum": ["start", "left", "center", "right", "end", "justify"]}),
    "line_height": _state({"type": "text", "max_bytes": 16, "format": "positive_decimal"}),
    "indent": _state({"type": "int", "min": 0, "max": 16}),
    "text_indent": _state({"type": "int", "min": -16, "max": 16}),
}

# Decision 3, list fields table.
LIST_FIELDS: Dict[str, Dict[str, Any]] = {
    "list_type": _state({"type": "text", "enum": ["bulleted", "numbered", "task"]}),
    "list_style": _state({"type": "text", "max_bytes": 64}),
    "list_id": _state({"type": "text", "max_bytes": 64}),
    "list_start": _state({"type": "int", "min": -SAFE_INTEGER, "max": SAFE_INTEGER}),
    "list_restart": _state({"type": "int", "min": -SAFE_INTEGER, "max": SAFE_INTEGER}),
    "checked": _state({"type": "bool"}),
    "list_levels": _state({"type": "array", "max_items": 9, "items": _record({
        "start": ({"type": "int", "min": -SAFE_INTEGER, "max": SAFE_INTEGER}, True),
        "restart_after": ({"type": "int", "min": -SAFE_INTEGER, "max": SAFE_INTEGER}, True),
    })}),
}

# Decision 5, blob-reference-schema.
BLOB_REFERENCE: Dict[str, Any] = _record({
    "sha256": ({"type": "bytes", "exact_size": 32}, False),
    "byte_length": ({"type": "int", "min": 0}, False),
    "media_type": ({"type": "text", "max_bytes": 255}, False),
    "external_url": ({"type": "text", "max_bytes": 2048}, True),
})

# Decision 5 + ADR-0023 Amendment 1: Excalidraw file record carries optional opaque asset_ref.
EXCALIDRAW_FILE: Dict[str, Any] = _record({
    "sha256": ({"type": "bytes", "exact_size": 32}, False),
    "byte_length": ({"type": "int", "min": 0}, False),
    "media_type": ({"type": "text", "max_bytes": 255}, False),
    "external_url": ({"type": "text", "max_bytes": 2048}, True),
    "asset_ref": ({"type": "text", "max_bytes": 512}, True),
})

# Decision 1 + ADR-0023 Amendment 1: media fields (all optional), plus the block styles.
ALIGN = _state({"type": "text", "enum": ["left", "center", "right"]})
ALT = _state({"type": "text", "max_bytes": 2048})
ASSET_REF = _state({"type": "text", "max_bytes": 512})
WIDTH = _state({
    "type": "one_of",
    "options": [
        {"type": "text", "max_bytes": 32, "format": "positive_decimal"},
        {"type": "text", "max_bytes": 32, "format": "decimal_percent"},
    ],
})


def _media(with_width: bool) -> Dict[str, Dict[str, Any]]:
    fields: Dict[str, Dict[str, Any]] = {
        "alt": dict(ALT),
        "asset_ref": dict(ASSET_REF),
        "blob": _state(BLOB_REFERENCE),
        "url": _state({"type": "text", "max_bytes": 2048}),
        "provider": _state({"type": "text", "max_bytes": 64}),
        "source_url": _state({"type": "text", "max_bytes": 2048}),
        "align": dict(ALIGN),
    }
    if with_width:
        fields["width"] = dict(WIDTH)
    fields.update(BLOCK_STYLES)
    return fields


# Decision 1, shared notation: FLOW, and ADR-0028 capability tag for FLOW containers.
FLOW: Tuple[str, ...] = (
    "core.paragraph", "core.heading", "core.blockquote", "core.horizontal-rule", "core.callout",
    "core.code-block", "core.column-group", "core.details", "core.equation", "core.excalidraw",
    "core.footnote-definition", "core.image", "core.video", "core.audio", "core.file",
    "core.media-embed", "core.table", "core.toc", "core.table-view", "core.chart-view",
)
FLOW_CAPABILITIES: Tuple[str, ...] = ("core.flow-block",)


def _slot(allowed: Tuple[str, ...], low: int, high: Optional[int],
          family: Optional[Dict[str, Any]] = None,
          allowed_capabilities: Optional[Tuple[str, ...]] = None) -> Dict[str, Any]:
    slot: Dict[str, Any] = {
        "allowed_definitions": [{"type_id": type_id, "schema_version": 1} for type_id in sorted(allowed)],
        "min": low,
        "max": high,
    }
    if allowed_capabilities is not None:
        slot["allowed_capabilities"] = list(allowed_capabilities)
    if family is not None:
        slot["slot_family"] = family
    return slot


# Decision 2, cell-attributes.
CELL_ATTRIBUTES: Dict[str, Any] = _record({
    "header": ({"type": "bool"}, True),
    "background": ({"type": "text", "format": "ascii", "max_bytes": 64}, True),
    "borders": (_record({side: ({"type": "any"}, True) for side in ("top", "right", "bottom", "left")}), True),
    "col_span": ({"type": "int", "min": 1, "max": 1024}, True),
    "row_span": ({"type": "int", "min": 1, "max": 1024}, True),
})

# Decision 2, slot-family-rule of a table row: the keys are the columns of the table.
CELL_FAMILY: Dict[str, Any] = {
    "prefix": "cell",
    "key_slot": "columns",
    "key_definition": {"type_id": "core.table-column", "schema_version": 1},
}

# Decision 4, Excalidraw fields: an element is an open record with three required text keys.
EXCALIDRAW_ELEMENT: Dict[str, Any] = _record(
    {"id": ({"type": "text"}, False), "type": ({"type": "text"}, False), "index": ({"type": "text"}, False)},
    open_record=True,
)

# Decision 1, the table. Each row: (fields, slots, root_placeable).
_ROWS: Dict[str, Tuple[Dict[str, Any], Dict[str, Any], bool]] = {
    "core.paragraph": ({"text": _owned("rich"), **BLOCK_STYLES, **LIST_FIELDS}, {}, True),
    "core.heading": (
        {"text": _owned("rich"), "level": _state({"type": "int", "min": 1, "max": 6}, required=True),
         **BLOCK_STYLES, **LIST_FIELDS},
        {}, True,
    ),
    "core.blockquote": ({**BLOCK_STYLES, **LIST_FIELDS}, {"content": _slot(FLOW, 0, None, allowed_capabilities=FLOW_CAPABILITIES)}, True),
    "core.horizontal-rule": ({}, {}, True),
    "core.callout": (
        {"variant": _state({"type": "text", "max_bytes": 64}),
         "icon": _state({"type": "text", "max_bytes": 64}),
         "background_color": _state({"type": "text", "max_bytes": 64, "format": "ascii"})},
        {"content": _slot(FLOW, 0, None, allowed_capabilities=FLOW_CAPABILITIES)}, True,
    ),
    "core.code-block": (
        {"code": _owned("plain"), "language": _state({"type": "text", "max_bytes": 64}), **BLOCK_STYLES},
        {}, True,
    ),
    "core.column-group": ({}, {"columns": _slot(("core.column",), 0, 5)}, True),
    "core.column": (
        {"width": _state({"type": "text", "format": "decimal_percent"})},
        {"content": _slot(FLOW, 0, None, allowed_capabilities=FLOW_CAPABILITIES)}, False,
    ),
    "core.details": (
        # The open state is local and user scoped (decision 1, rules that apply to the table).
        {"open": {"kind": "local", "state_class": "user_scoped", "required": False}, **BLOCK_STYLES},
        {"summary": _slot(("core.paragraph", "core.heading"), 0, 1),
         "content": _slot(FLOW, 0, None, allowed_capabilities=FLOW_CAPABILITIES)},
        True,
    ),
    "core.equation": ({"tex": _owned("plain")}, {}, True),
    "core.excalidraw": (
        {"app_state": _state(_record({}, open_record=True)),
         "elements": _map(512, EXCALIDRAW_ELEMENT),
         "files": _map(512, EXCALIDRAW_FILE)},
        {}, True,
    ),
    "core.footnote-definition": (
        {"identifier": _state({"type": "text", "max_bytes": 64, "format": "ascii_token"},
                              required=True, immutable=True)},
        {"content": _slot(FLOW, 0, None, allowed_capabilities=FLOW_CAPABILITIES)}, True,
    ),
    "core.image": ({"caption": _owned("rich"), **_media(True)}, {}, True),
    "core.video": ({"caption": _owned("rich"), **_media(True)}, {}, True),
    "core.audio": ({"caption": _owned("rich"), **_media(False)}, {}, True),
    "core.file": (
        {"caption": _owned("rich"), "name": _state({"type": "text", "max_bytes": 255}), **_media(True)},
        {}, True,
    ),
    "core.media-embed": (
        {"caption": _owned("rich"),
         "alt": dict(ALT),
         "asset_ref": dict(ASSET_REF),
         "url": _state({"type": "text", "max_bytes": 2048}, required=True),
         "provider": _state({"type": "text", "max_bytes": 64}),
         "source_url": _state({"type": "text", "max_bytes": 2048}),
         "source_kind": _state({"type": "text", "enum": ["allowlisted_snippet", "iframe", "url"]}),
         "width": dict(WIDTH),
         "align": dict(ALIGN),
         **BLOCK_STYLES},
        {}, True,
    ),
    "core.table": (
        {"margin_left": _state({"type": "text", "format": "decimal"})},
        {"columns": _slot(("core.table-column",), 0, 256), "rows": _slot(("core.table-row",), 0, None)},
        True,
    ),
    "core.table-column": ({"width": _state({"type": "text", "format": "decimal"})}, {}, False),
    "core.table-row": (
        {"height": _state({"type": "text", "format": "positive_decimal"}),
         "cell_attributes": _map(32, CELL_ATTRIBUTES)},
        {"cell": _slot(FLOW, 0, None, CELL_FAMILY, allowed_capabilities=FLOW_CAPABILITIES)}, False,
    ),
    # ADR-0023 Amendment 2: optional ASCII color register (<= 64 bytes) with SetField support.
    "core.toc": ({"color": _state({"type": "text", "max_bytes": 64, "format": "ascii"})}, {}, True),
}

# The 24 keys of decision 1, sorted: the 21 generic definitions and the dataset family.
OFFICIAL_TYPE_IDS: Tuple[str, ...] = tuple(sorted(list(_ROWS) + ["core.dataset", "core.table-view", "core.chart-view"]))


def generic_type_ids() -> List[str]:
    """The `core.generic.v1` definitions of decision 1, sorted."""

    return sorted(_ROWS)


def expected_definition(type_id: str) -> Dict[str, Any]:
    """The fields, the slots, and the root placement flag that ADR-0023 states for `type_id`."""

    fields, slots, root_placeable = _ROWS[type_id]
    return {"state_profile": "core.generic.v1", "fields": fields, "slots": slots, "root_placeable": root_placeable}
