#!/usr/bin/env python3
"""Validate the official component definition set offline (ADR-0022 rule R-a).

The single source is schemas/component-registry-official.json. Its SHA-256 is pinned in
schemas/contract-versions.json and the build fails on a mismatch. This validator reads only
local files. It uses the standard library and jsonschema, which is pinned in
tools/requirements-validation.txt and required for the schema check. It never loads
plugins or remote schemas.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

REGISTRY_PATH = "schemas/component-registry-official.json"
CATALOG_PATH = "schemas/component-catalog.json"
CONTRACT_PATH = "schemas/contract-versions.json"
DEFINITION_SCHEMA_PATH = "schemas/component-manifest.schema.json"
CATALOG_SCHEMA_PATH = "schemas/component-catalog.schema.json"
REGISTRY_BYTES = 1024 * 1024
MAX_DEPTH = 32
MAX_BOUND = 65536
MAX_UINT = 2**64 - 1
MAX_I64 = 2**63 - 1
MIN_I64 = -(2**63)
# The profiles that a definition may name (ADR-0022 decision 5, renamed by ADR-0023 decision 1). RM4.5
# R2c: every official definition is a definition of one of these three profiles; core.text-block.v1,
# core.dataset.v2, core.table-view.v1, and core.chart-view.v1 are no longer named by any definition.
PROFILES = ("core.dataset.v3", "core.derived-view.v1", "core.generic.v1")
OFFICIAL_KEYS = [
    ("core.audio", 1),
    ("core.blockquote", 1),
    ("core.callout", 1),
    ("core.chart-view", 1),
    ("core.code-block", 1),
    ("core.column", 1),
    ("core.column-group", 1),
    ("core.dataset", 1),
    ("core.details", 1),
    ("core.equation", 1),
    ("core.excalidraw", 1),
    ("core.file", 1),
    ("core.footnote-definition", 1),
    ("core.heading", 1),
    ("core.horizontal-rule", 1),
    ("core.image", 1),
    ("core.media-embed", 1),
    ("core.paragraph", 1),
    ("core.table", 1),
    ("core.table-column", 1),
    ("core.table-row", 1),
    ("core.table-view", 1),
    ("core.toc", 1),
    ("core.video", 1),
]
TYPE_ID = re.compile(r"^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$")
NAME = re.compile(r"^[a-z][a-z0-9_]*$")
# Closed set of official `core.*` capability identifiers declared in O (ADR-0028 + Decision D5).
# Any capability identifier starting with `core.` outside this set is reserved and refused.
OFFICIAL_CORE_CAPABILITIES = (
    "core.chart-projection",
    "core.comments",
    "core.container",
    "core.dataset-view",
    "core.flow-block",
    "core.shared-views",
    "core.structured-data",
    "core.table-projection",
    "core.text-input",
    "core.text-marks",
)
# ADR-0023 decision 2 fixes the only slot family prefix.
SLOT_FAMILY_PREFIX = "cell"
TOP_KEYS = {
    "manifest_format", "type_id", "schema_version", "state_profile", "fields", "slots",
    "commands", "anchors", "capabilities", "migration_policy",
}
TOP_OPTIONAL = {"root_placeable"}
FIELD_KEYS = {
    "owned_resource": {"kind", "state_class", "required", "primitive"},
    "profile_state": {"kind", "state_class", "required", "immutable", "value_schema"},
    "profile_map": {"kind", "state_class", "required", "key_schema", "value_schema"},
    "reference": {"kind", "state_class", "required", "target_definitions", "integrity", "scope_policy", "immutable"},
    "local": {"kind", "state_class", "required"},
}
LOCAL_CLASSES = ("derived", "user_scoped", "presence")
TEXT_FORMATS = ("decimal", "positive_decimal", "signed_decimal", "decimal_percent", "ascii", "ascii_token")
SCHEMA_KEYS = {
    "null": (set(), set()),
    "bool": (set(), set()),
    "any": (set(), set()),
    "int": (set(), {"min", "max"}),
    "text": (set(), {"max_bytes", "enum", "format"}),
    "bytes": (set(), {"exact_size", "max_bytes"}),
    "array": ({"items"}, {"max_items"}),
    "record": ({"fields"}, {"open"}),
    "one_of": ({"options"}, set()),
}


class ValidationError(ValueError):
    pass


def unique_object(pairs: list[tuple[str, object]]) -> dict:
    result: dict = {}
    for key, value in pairs:
        if key in result:
            raise ValidationError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def canonical_json(value: object, depth: int = 1) -> None:
    if depth > MAX_DEPTH:
        raise ValidationError("JSON nesting exceeds the depth budget")
    if isinstance(value, bool) or value is None or isinstance(value, str):
        return
    if isinstance(value, int):
        if not MIN_I64 <= value <= 2**64 - 1:
            raise ValidationError("integer outside the canonical range")
        return
    if isinstance(value, float):
        raise ValidationError("floating-point values are not canonical")
    if isinstance(value, list):
        for item in value:
            canonical_json(item, depth + 1)
        return
    if isinstance(value, dict):
        for key, item in value.items():
            canonical_json(item, depth + 1)
        return
    raise ValidationError("unsupported JSON value")


def read_json(path: Path, maximum: int) -> tuple[object, bytes]:
    raw = path.read_bytes()
    if len(raw) > maximum:
        raise ValidationError(f"{path.name} exceeds the source budget of {maximum} bytes")
    value = json.loads(raw, object_pairs_hook=unique_object)
    canonical_json(value)
    return value, raw


def is_int(value: object) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def value_schema_ok(schema: object, depth: int = 1) -> None:
    """The closed value-schema grammar of ADR-0022 decision 4. JSON-schema vocabulary is refused."""
    if depth > MAX_DEPTH:
        raise ValidationError("value_schema nesting exceeds the depth budget")
    if not isinstance(schema, dict) or "type" not in schema:
        raise ValidationError("value_schema must be an object with a type")
    kind = schema["type"]
    if kind not in SCHEMA_KEYS:
        raise ValidationError(f"value_schema type is outside the closed grammar: {kind!r}")
    required, optional = SCHEMA_KEYS[kind]
    allowed = {"type"} | required | optional
    if set(schema) - allowed or not required <= set(schema):
        raise ValidationError(f"value_schema '{kind}' has keys outside its closed shape")
    if kind == "int":
        for key in ("min", "max"):
            if key in schema and not (is_int(schema[key]) and MIN_I64 <= schema[key] <= MAX_I64):
                raise ValidationError("int bounds must be signed 64-bit integers")
        if "min" in schema and "max" in schema and schema["min"] > schema["max"]:
            raise ValidationError("int minimum exceeds maximum")
    elif kind == "text":
        if "max_bytes" in schema and not (is_int(schema["max_bytes"]) and 0 <= schema["max_bytes"] <= MAX_BOUND):
            raise ValidationError("text max_bytes is out of bounds")
        if "format" in schema and schema["format"] not in TEXT_FORMATS:
            raise ValidationError("text format is not one of the closed formats")
        if "enum" in schema:
            values = schema["enum"]
            if not isinstance(values, list) or not values or not all(isinstance(v, str) for v in values):
                raise ValidationError("text enum must be a non-empty list of strings")
    elif kind == "bytes":
        # ADR-0022 decision 4: exact_size is a uint with no cap; max_bytes is capped at 65,536.
        if "exact_size" in schema and not (is_int(schema["exact_size"]) and 0 <= schema["exact_size"] <= MAX_UINT):
            raise ValidationError("bytes exact_size must be an unsigned 64-bit integer")
        if "max_bytes" in schema and not (is_int(schema["max_bytes"]) and 0 <= schema["max_bytes"] <= MAX_BOUND):
            raise ValidationError("bytes max_bytes is out of bounds")
    elif kind == "array":
        value_schema_ok(schema["items"], depth + 1)
        if "max_items" in schema and not (is_int(schema["max_items"]) and 0 <= schema["max_items"] <= MAX_BOUND):
            raise ValidationError("array max_items is out of bounds")
    elif kind == "record":
        fields = schema["fields"]
        if not isinstance(fields, dict):
            raise ValidationError("record fields must be an object")
        for name, field in fields.items():
            if not isinstance(field, dict) or set(field) != {"schema", "optional"} or not isinstance(field["optional"], bool):
                raise ValidationError(f"record field {name!r} must be {{schema, optional}}")
            value_schema_ok(field["schema"], depth + 1)
        # Records are closed unless open is true (decision 4); open false is not in the grammar.
        if "open" in schema and schema["open"] is not True:
            raise ValidationError("record open must be true when present")
    elif kind == "one_of":
        options = schema["options"]
        if not isinstance(options, list) or len(options) < 2:
            raise ValidationError("one_of needs two or more options")
        for option in options:
            value_schema_ok(option, depth + 1)


def definition_key(value: object) -> tuple[str, int]:
    if not isinstance(value, dict) or set(value) != {"type_id", "schema_version"}:
        raise ValidationError("a definition reference must be {type_id, schema_version}")
    if not isinstance(value["type_id"], str) or not is_int(value["schema_version"]):
        raise ValidationError("a definition reference has the wrong types")
    return value["type_id"], value["schema_version"]


def validate_slot_family(name: str, slot: dict, official: set[tuple[str, int]] | None) -> None:
    """ADR-0023 decision 2 and rule F1: the entry that carries slot_family declares the family named by
    its prefix and no static slot, with min 0 and max null. The rule is closed: prefix, key_slot (plain
    slot grammar), and key_definition (a valid definition key, inside O for official definitions)."""
    rule = slot["slot_family"]
    if not isinstance(rule, dict) or set(rule) != {"prefix", "key_slot", "key_definition"}:
        raise ValidationError(f"slot {name!r} slot_family keys differ from {{prefix, key_slot, key_definition}}")
    for key in ("prefix", "key_slot"):
        if not isinstance(rule[key], str) or not NAME.match(rule[key]):
            raise ValidationError(f"slot {name!r} slot_family {key} is outside the plain slot grammar")
    if rule["prefix"] != SLOT_FAMILY_PREFIX:
        raise ValidationError(f'slot {name!r} slot_family prefix must be "{SLOT_FAMILY_PREFIX}" (ADR-0023 decision 2), got {rule["prefix"]!r}')
    if rule["prefix"] != name:
        raise ValidationError(f"slot {name!r} is a slot family and must be named by its prefix {rule['prefix']!r}")
    if slot["min"] != 0 or slot["max"] is not None:
        raise ValidationError(f"slot {name!r} is a slot family: min must be 0 and max null (rule F1)")
    key_tid, key_ver = definition_key(rule["key_definition"])
    if official is not None:
        if (key_tid, key_ver) not in official:
            raise ValidationError(f"slot {name!r} slot_family key_definition is outside the official set")
    elif len(key_tid.encode("ascii", "replace")) > 128 or not TYPE_ID.match(key_tid) or not 1 <= key_ver <= 4294967295:
        raise ValidationError(f"slot {name!r} slot_family key_definition is outside the grammar")


def validate_capability_id(cap: object, context: str) -> None:
    if not isinstance(cap, str) or len(cap.encode("ascii", "replace")) > 128 or not TYPE_ID.fullmatch(cap):
        raise ValidationError(f"{context} is outside the identifier grammar: {cap!r}")
    if cap.startswith("core.") and cap not in OFFICIAL_CORE_CAPABILITIES:
        raise ValidationError(f"{context} uses an undeclared core.* capability identifier: {cap!r}")


def validate_slots(slots: object, official: set[tuple[str, int]] | None) -> None:
    """Validate component slots under ADR-0022, ADR-0023 decision 2, and ADR-0028."""
    if not isinstance(slots, dict) or len(slots) > 32:
        raise ValidationError("slots must be an object with at most 32 entries")
    base_keys = {"allowed_definitions", "min", "max"}
    optional_keys = {"allowed_capabilities", "slot_family"}
    for name, slot in slots.items():
        if (
            not isinstance(name, str)
            or len(name) > 64
            or not NAME.match(name)
            or not isinstance(slot, dict)
            or not base_keys <= set(slot)
            or set(slot) - (base_keys | optional_keys)
        ):
            raise ValidationError(
                f"slot {name!r} keys differ from {{allowed_definitions, min, max}} and optional {{allowed_capabilities, slot_family}}"
            )
        if "slot_family" in slot:
            validate_slot_family(name, slot, official)
        allowed = slot["allowed_definitions"]
        if not isinstance(allowed, list) or len(allowed) > 64:
            raise ValidationError(f"slot {name!r} allows at most 64 allowed definitions")
        for target in allowed:
            tid, ver = definition_key(target)
            if official is not None:
                if (tid, ver) not in official:
                    raise ValidationError(f"slot {name!r} allows a definition outside the official set")
            elif len(tid.encode("ascii", "replace")) > 128 or not TYPE_ID.match(tid) or not 1 <= ver <= 4294967295:
                raise ValidationError(f"slot {name!r} allows a definition key outside the grammar")
        allowed_caps = slot.get("allowed_capabilities")
        if "allowed_capabilities" in slot:
            if not isinstance(allowed_caps, list) or not 1 <= len(allowed_caps) <= 64:
                raise ValidationError(f"slot {name!r} allowed_capabilities must contain one to 64 capability identifiers")
            if len(allowed_caps) != len(set(allowed_caps)):
                raise ValidationError(f"slot {name!r} allowed_capabilities must be unique")
            for cap in allowed_caps:
                validate_capability_id(cap, f"slot {name!r} allowed_capabilities entry")
        if len(allowed) == 0 and not allowed_caps:
            raise ValidationError(f"slot {name!r} needs at least one allowed definition or allowed capability")
        if not is_int(slot["min"]) or not 0 <= slot["min"] <= 65536:
            raise ValidationError(f"slot {name!r} minimum is out of bounds")
        if slot["max"] is not None and (not is_int(slot["max"]) or not slot["min"] <= slot["max"] <= 65536):
            raise ValidationError(f"slot {name!r} maximum is out of bounds")


def validate_definition(definition: object, catalog_profiles: dict, official: set[tuple[str, int]]) -> tuple[str, int]:
    """A definition of the official set O (ADR-0022 rule R-a): the grammar of decision 4 and decision 6,
    the per-profile shape of rule R-f step 8, and the references that must stay inside O."""
    if not isinstance(definition, dict):
        raise ValidationError("a definition must be an object")
    missing = TOP_KEYS - set(definition)
    extra = set(definition) - TOP_KEYS - TOP_OPTIONAL
    if missing or extra:
        raise ValidationError(f"definition keys differ: missing {sorted(missing)}, extra {sorted(extra)}")
    if definition["manifest_format"] != 1 or definition["migration_policy"] != "explicit_only":
        raise ValidationError("definition must be manifest format 1 with explicit_only migration")
    type_id = definition["type_id"]
    if not isinstance(type_id, str) or len(type_id.encode("ascii", "replace")) > 128 or not TYPE_ID.match(type_id):
        raise ValidationError(f"type_id is outside the grammar: {type_id!r}")
    if not type_id.startswith("core."):
        raise ValidationError("the official set holds only core. type identifiers")
    version = definition["schema_version"]
    if not is_int(version) or not 1 <= version <= 4294967295:
        raise ValidationError("schema_version must be a positive 32-bit integer")
    if definition["state_profile"] not in PROFILES:
        raise ValidationError(f"state profile is outside the closed set: {definition['state_profile']!r}")
    if definition["state_profile"] not in catalog_profiles:
        raise ValidationError("state profile is absent from the catalog")
    if "root_placeable" in definition and not isinstance(definition["root_placeable"], bool):
        raise ValidationError("root_placeable must be a boolean")
    fields = definition["fields"]
    if not isinstance(fields, dict) or len(fields) > 256:
        raise ValidationError("fields must be an object with at most 256 entries")
    owned = 0
    for name, field in fields.items():
        owned += validate_appended_field(name, field) == "owned_resource"
        if isinstance(field, dict) and field.get("kind") == "reference":
            if field["integrity"] == "strong_local" and field["scope_policy"] != "same_scope":
                raise ValidationError(f"strong_local reference {name!r} must use same_scope")
            for target in field["target_definitions"]:
                if definition_key(target) not in official:
                    raise ValidationError(f"reference {name!r} targets a definition outside the official set")
    if owned > 64:
        raise ValidationError("owned resource fields exceed 64")
    validate_appended_shape(definition["state_profile"], fields)
    validate_slots(definition["slots"], official)
    commands = definition["commands"]
    if not isinstance(commands, list) or len(commands) > 64:
        raise ValidationError("commands must be a list of at most 64 entries")
    names, runtime = [], []
    # A definition names only the generic commands of ADR-0022 decision 5 that its profile lists; the
    # Rust/IDL binding surface follows the generic commands in RM4.5 R4.
    supported = set(catalog_profiles[definition["state_profile"]]["commands"]) & set(GENERIC_COMMANDS)
    for command in commands:
        if not isinstance(command, dict) or set(command) != {"name", "runtime_command", "atomic"} or command["atomic"] is not True:
            raise ValidationError("a command must be {name, runtime_command, atomic: true}")
        if not NAME.match(command["name"]):
            raise ValidationError("command name is outside the grammar")
        if command["runtime_command"] not in supported:
            raise ValidationError(f"command {command['runtime_command']!r} is not supported by the profile and the generic command table")
        names.append(command["name"])
        runtime.append(command["runtime_command"])
    if len(names) != len(set(names)) or len(runtime) != len(set(runtime)):
        raise ValidationError("command names and runtime bindings must be unique")
    anchors = definition["anchors"]
    if not isinstance(anchors, list) or len(anchors) != len(set(anchors)) or not set(anchors) <= {"text_point", "text_range"}:
        raise ValidationError("anchors must be unique text_point or text_range families")
    capabilities = definition["capabilities"]
    if not isinstance(capabilities, list) or len(capabilities) != len(set(capabilities)):
        raise ValidationError("capabilities must be unique identifiers")
    for item in capabilities:
        validate_capability_id(item, "capabilities entry")
    return type_id, version


# RM4.5 R1 (ADR-0022 decision 5, rule R-f steps 2, 7, and 8): the three profiles that operation 131
# admits, which are the profiles of the official set O since RM4.5 R2c.
APPENDED_PROFILES = PROFILES
GENERIC_COMMANDS = (
    "CreateComponent", "SetField", "AppendRegistryDefinitions", "InsertText", "DeleteText",
    "SetMark", "ClearMark", "InsertInline", "CreateComment", "AppendComment", "SetCommentStatus",
    "AttachComponent", "MoveComponent", "DetachComponent", "TombstoneComponent", "RestoreComponent",
)
TEXT_POLICIES = ("rich", "plain")
# ADR-0024 decision 3 and ADR-0027: the 14 active formatting mark keys and 4 inline kinds.
ACTIVE_MARK_KEYS = (
    "core.bold",
    "core.italic",
    "core.underline",
    "core.strikethrough",
    "core.code",
    "core.subscript",
    "core.superscript",
    "core.highlight",
    "core.kbd",
    "core.color",
    "core.background-color",
    "core.font-size",
    "core.font-family",
    "core.link",
)
INLINE_KINDS = (
    "core.mention",
    "core.date",
    "core.inline-equation",
    "core.footnote-reference",
)
# ADR-0023 decision 4 (block styles) and decision 3 (list fields): the optional fields of a text block.
BLOCK_STYLE_FIELDS = {"text_align", "line_height", "indent", "text_indent"}
LIST_FIELDS = {"list_type", "list_style", "list_id", "list_start", "list_restart", "checked", "list_levels"}
EXPECTED_COLUMNS = {
    "type": "array",
    "max_items": 256,
    "items": {"type": "record", "fields": {
        "field_id": {"schema": {"type": "text", "max_bytes": 64}, "optional": False},
        "type": {"schema": {"type": "text", "enum": ["text", "int"]}, "optional": False},
    }},
}
EXPECTED_CELL_KEY = {"type": "text", "max_bytes": 266}
# RM4.5 R2c: a cell integer is a signed 64-bit integer, the range of the typed dataset commands and of
# the cell value of the host bindings, so the value schema of `cells` bounds it.
EXPECTED_CELL_VALUE = {"type": "one_of", "options": [
    {"type": "text", "max_bytes": 65536},
    {"type": "int", "min": MIN_I64, "max": MAX_I64},
]}


def validate_appended_field(name: str, field: object) -> str:
    """One field of an appended or official definition: the closed kinds, with ADR-0027 text subsets
    and sibling uniqueness constraints."""
    if not NAME.match(name) or len(name) > 64:
        raise ValidationError(f"field name is outside the grammar: {name!r}")
    if not isinstance(field, dict) or field.get("kind") not in FIELD_KEYS:
        raise ValidationError(f"field {name!r} has an unknown kind")
    kind = field["kind"]
    required_keys = set(FIELD_KEYS[kind])
    optional_keys: set[str] = set()
    if kind == "owned_resource":
        required_keys |= {"text_policy"}
        optional_keys = {"allowed_marks", "allowed_inlines"}
    elif kind == "profile_state":
        optional_keys = {"unique_among_siblings"}
    if not required_keys <= set(field) or set(field) - (required_keys | optional_keys):
        raise ValidationError(f"owned field {name!r} keys differ from the {kind} shape" if kind == "owned_resource" else f"field {name!r} keys differ from the {kind} shape")
    if not isinstance(field.get("required"), bool):
        raise ValidationError(f"field {name!r} required must be a boolean")
    if kind == "owned_resource":
        if field["state_class"] != "replicated" or field["primitive"] != "RText":
            raise ValidationError(f"owned field {name!r} must be replicated RText")
        if field["text_policy"] not in TEXT_POLICIES:
            raise ValidationError(f"owned field {name!r} text_policy must be rich or plain")
        if "allowed_marks" in field:
            if field["text_policy"] == "plain":
                raise ValidationError(f"owned field {name!r} with text_policy 'plain' must not declare allowed_marks")
            marks = field["allowed_marks"]
            if (
                not isinstance(marks, list)
                or len(marks) > len(ACTIVE_MARK_KEYS)
                or len(marks) != len(set(marks))
                or not all(isinstance(m, str) and m in ACTIVE_MARK_KEYS for m in marks)
            ):
                raise ValidationError(f"owned field {name!r} allowed_marks must be unique keys from the 14 active formatting marks")
        if "allowed_inlines" in field:
            if field["text_policy"] == "plain":
                raise ValidationError(f"owned field {name!r} with text_policy 'plain' must not declare allowed_inlines")
            inlines = field["allowed_inlines"]
            if (
                not isinstance(inlines, list)
                or len(inlines) > len(INLINE_KINDS)
                or len(inlines) != len(set(inlines))
                or not all(isinstance(i, str) and i in INLINE_KINDS for i in inlines)
            ):
                raise ValidationError(f"owned field {name!r} allowed_inlines must be unique keys from the 4 inline kinds")
    elif kind == "profile_map":
        if field["state_class"] != "replicated" or field["required"] is not False:
            raise ValidationError(f"profile map {name!r} must be replicated and never required")
        key = field["key_schema"]
        if not isinstance(key, dict) or set(key) != {"type", "max_bytes"} or key["type"] != "text" or not is_int(key["max_bytes"]) or not 0 <= key["max_bytes"] <= 512:
            raise ValidationError(f"profile map {name!r} key schema is outside the grammar (key schema)")
        value_schema_ok(field["value_schema"])
    elif kind == "profile_state":
        if field["state_class"] != "replicated" or not isinstance(field["immutable"], bool):
            raise ValidationError(f"profile field {name!r} must be replicated with an immutable flag")
        if "unique_among_siblings" in field:
            unique = field["unique_among_siblings"]
            if not isinstance(unique, bool):
                raise ValidationError(f"profile field {name!r} unique_among_siblings must be a boolean")
            if unique is True and not (field["required"] is True and field["immutable"] is True):
                raise ValidationError(f"profile field {name!r} unique_among_siblings requires required=true and immutable=true")
        value_schema_ok(field["value_schema"])
    elif kind == "reference":
        if field["state_class"] != "replicated" or not isinstance(field["immutable"], bool):
            raise ValidationError(f"reference {name!r} must be replicated with an immutable flag")
        if field["integrity"] not in ("strong_local", "soft_loadable") or field["scope_policy"] not in ("same_scope", "same_document"):
            raise ValidationError(f"reference {name!r} has an unknown integrity or scope policy")
        targets = field["target_definitions"]
        if not isinstance(targets, list) or not 1 <= len(targets) <= 64:
            raise ValidationError(f"reference {name!r} needs one to 64 targets")
    elif kind == "local":
        if field["state_class"] not in LOCAL_CLASSES:
            raise ValidationError(f"local field {name!r} has an unknown state class")
    return kind


def validate_appended_shape(profile: str, fields: dict) -> None:
    """Rule R-f step 8: the per-profile shapes of the appended definitions."""
    if profile == "core.dataset.v3":
        if set(fields) != {"columns", "cells"}:
            raise ValidationError("core.dataset.v3 has exactly columns and cells as its fields")
        columns, cells = fields["columns"], fields["cells"]
        if not (columns["kind"] == "profile_state" and columns["immutable"] is True and columns["required"] is True and columns["value_schema"] == EXPECTED_COLUMNS):
            raise ValidationError("columns must be an immutable required profile_state with the D1 schema")
        if not (cells["kind"] == "profile_map" and cells["key_schema"] == EXPECTED_CELL_KEY and cells["value_schema"] == EXPECTED_CELL_VALUE):
            raise ValidationError("cells must be a profile_map with the D2 key and D3 value schemas")
    if profile == "core.derived-view.v1":
        references = [name for name, field in fields.items() if field["kind"] == "reference"]
        if references != ["source"]:
            raise ValidationError("core.derived-view.v1 has exactly one reference field, named source")
        source = fields["source"]
        if not (source["immutable"] is True and source["integrity"] == "strong_local" and source["scope_policy"] == "same_scope" and source["target_definitions"] == [{"type_id": "core.dataset", "schema_version": 1}]):
            raise ValidationError("source must be immutable, strong_local, same_scope, and target core.dataset@1")


def validate_appended_definition(definition: object) -> tuple[str, int]:
    """A definition that operation 131 appends (ADR-0022 rules R-f and R-g), in the grammar of
    RM4.5 R1. The official set O is validated by validate_registry."""
    if not isinstance(definition, dict):
        raise ValidationError("a definition must be an object")
    missing = TOP_KEYS - set(definition)
    extra = set(definition) - TOP_KEYS - TOP_OPTIONAL
    if missing or extra:
        raise ValidationError(f"definition keys differ: missing {sorted(missing)}, extra {sorted(extra)}")
    if definition["manifest_format"] != 1 or definition["migration_policy"] != "explicit_only":
        raise ValidationError("definition must be manifest format 1 with explicit_only migration")
    type_id = definition["type_id"]
    if not isinstance(type_id, str) or len(type_id.encode("ascii", "replace")) > 128 or not TYPE_ID.match(type_id):
        raise ValidationError(f"type_id is outside the grammar: {type_id!r}")
    if type_id.startswith("core."):
        raise ValidationError("an appended definition must not use a core. type identifier (rule R-g)")
    version = definition["schema_version"]
    if not is_int(version) or not 1 <= version <= 4294967295:
        raise ValidationError("schema_version must be a positive 32-bit integer")
    if definition["state_profile"] not in APPENDED_PROFILES:
        raise ValidationError(f"state profile is outside the closed set: {definition['state_profile']!r}")
    if "root_placeable" in definition and not isinstance(definition["root_placeable"], bool):
        raise ValidationError("root_placeable must be a boolean")
    fields = definition["fields"]
    if not isinstance(fields, dict) or len(fields) > 256:
        raise ValidationError("fields must be an object with at most 256 entries")
    owned = 0
    for name, field in fields.items():
        owned += validate_appended_field(name, field) == "owned_resource"
    if owned > 64:
        raise ValidationError("owned resource fields exceed 64")
    validate_appended_shape(definition["state_profile"], fields)
    validate_slots(definition["slots"], None)
    commands = definition["commands"]
    if not isinstance(commands, list) or len(commands) > 64:
        raise ValidationError("commands must be a list of at most 64 entries")
    for command in commands:
        if not isinstance(command, dict) or set(command) != {"name", "runtime_command", "atomic"} or command["atomic"] is not True:
            raise ValidationError("a command must be {name, runtime_command, atomic: true}")
        if not NAME.match(command["name"]):
            raise ValidationError("command name is outside the grammar")
        if command["runtime_command"] not in GENERIC_COMMANDS:
            raise ValidationError(f"command {command['runtime_command']!r} is not a generic command of decision 5")
    capabilities = definition["capabilities"]
    if not isinstance(capabilities, list) or len(capabilities) > 64 or len(capabilities) != len(set(capabilities)):
        raise ValidationError("capabilities must be at most 64 unique identifiers")
    for item in capabilities:
        validate_capability_id(item, "capabilities entry")
    return type_id, version


def validate_registry(root: Path) -> int:
    root = root.resolve()
    registry, raw = read_json(root / REGISTRY_PATH, REGISTRY_BYTES)
    contract, _ = read_json(root / CONTRACT_PATH, REGISTRY_BYTES)
    pin = contract["supporting_profiles"]["component-registry-official"]
    if pin["file"] != REGISTRY_PATH or pin["registry_format"] != 1:
        raise ValidationError("the contract pin names another registry file or format")
    if hashlib.sha256(raw).hexdigest() != pin["sha256"]:
        raise ValidationError("official registry checksum differs from the pin in contract-versions.json")
    if set(registry) != {"registry_format", "definitions"} or registry["registry_format"] != 1:
        raise ValidationError("the official registry has the wrong top-level shape")
    definitions = registry["definitions"]
    if not isinstance(definitions, list):
        raise ValidationError("definitions must be a list")
    keys = []
    for definition in definitions:
        if not isinstance(definition, dict) or "type_id" not in definition or "schema_version" not in definition:
            raise ValidationError("a definition lacks its identity")
        keys.append((definition["type_id"], definition["schema_version"]))
    if len(keys) != len(set(keys)):
        raise ValidationError("duplicate definition key in the official registry")
    if keys != sorted(keys):
        raise ValidationError("definitions must be sorted by type_id and schema_version")
    if keys != OFFICIAL_KEYS:
        raise ValidationError(f"the official key set must be exactly {OFFICIAL_KEYS}")
    catalog, _ = read_json(root / CATALOG_PATH, REGISTRY_BYTES)
    if set(catalog) != {"catalog_format", "availability", "state_profiles"}:
        raise ValidationError("the catalog keeps only catalog_format, availability, and state_profiles")
    catalog_profiles = catalog["state_profiles"]
    official = set(OFFICIAL_KEYS)
    for definition in definitions:
        validate_definition(definition, catalog_profiles, official)
    observed_core_caps = sorted(
        {
            cap
            for definition in definitions
            for cap in definition["capabilities"]
            if isinstance(cap, str) and cap.startswith("core.")
        }
    )
    if tuple(observed_core_caps) != OFFICIAL_CORE_CAPABILITIES:
        raise ValidationError(
            f"official core.* capabilities {observed_core_caps} differ from closed set {list(OFFICIAL_CORE_CAPABILITIES)}"
        )
    by_key = {(d["type_id"], d["schema_version"]): d for d in definitions}
    # RM4.5 R2b (ADR-0023 decision 1, planner decision D3): the official paragraph and heading are
    # core.generic.v1 definitions with no slots, one rich owned text, the block styles and list fields, and for the heading one
    # required mutable integer level of 1 to 6.
    for key in [("core.heading", 1), ("core.paragraph", 1)]:
        text_block = by_key[key]
        if text_block["state_profile"] != "core.generic.v1" or text_block["slots"]:
            raise ValidationError(f"{key} must be a core.generic.v1 definition with no slots")
        expected_fields = {"text"} | BLOCK_STYLE_FIELDS | LIST_FIELDS | ({"level"} if key[0] == "core.heading" else set())
        if set(text_block["fields"]) != expected_fields:
            raise ValidationError(f"{key} fields differ from the contract: expected {sorted(expected_fields)}")
        text = text_block["fields"]["text"]
        if text["kind"] != "owned_resource" or text["text_policy"] != "rich" or text["required"] is not True:
            raise ValidationError(f"{key} text must be a required rich owned RText")
        if key[0] == "core.heading":
            level = text_block["fields"]["level"]
            if not (
                level["kind"] == "profile_state" and level["required"] is True and level["immutable"] is False
                and level["value_schema"] == {"type": "int", "min": 1, "max": 6}
            ):
                raise ValidationError(f"{key} level must be a required mutable integer register of 1 to 6")
    for key in [("core.chart-view", 1), ("core.table-view", 1)]:
        target = by_key[key]["fields"]["source"]["target_definitions"]
        if target != [{"type_id": "core.dataset", "schema_version": 1}]:
            raise ValidationError(f"{key} source must reference exactly core.dataset@1")
    check_epoch_remnants(root, catalog)
    validate_schema(root, DEFINITION_SCHEMA_PATH, registry, "the official registry")
    validate_schema(root, CATALOG_SCHEMA_PATH, catalog, "the catalog")
    return len(definitions)


def validate_schema(root: Path, schema_path: str, document: object, label: str) -> None:
    """Apply a JSON Schema (draft 2020-12) to a validated document.

    jsonschema is pinned in tools/requirements-validation.txt and installed by CI.
    The schema is checked first, so a schema that is itself malformed fails here.
    """
    try:
        from jsonschema import Draft202012Validator
    except ImportError as error:
        raise ValidationError("jsonschema is required; install tools/requirements-validation.txt") from error
    schema, _ = read_json(root / schema_path, REGISTRY_BYTES)
    Draft202012Validator.check_schema(schema)
    errors = sorted(
        Draft202012Validator(schema).iter_errors(document),
        key=lambda error: [str(part) for part in error.absolute_path],
    )
    if errors:
        first = errors[0]
        location = "/".join(str(part) for part in first.absolute_path) or "<root>"
        raise ValidationError(f"{label} violates {schema_path} at {location}: {first.message}")


def check_epoch_remnants(root: Path, catalog: dict) -> None:
    if (root / "schemas/component-registry-epoch-1.json").exists():
        raise ValidationError("the epoch-1 registry file must not exist (ADR-0022 decision 6)")
    examples = root / "schemas/examples"
    if examples.exists() and any(examples.glob("*.component.json")):
        raise ValidationError("component examples must be folded into the official registry")
    if "registry_epoch" in json.dumps(catalog):
        raise ValidationError("the catalog must not carry a registry epoch")


# The retained-definition check of ADR-0022 rule R-a (every definition of a previous official set stays
# present and unchanged against a Git baseline) is suspended: ADR-0021 decision 7 suspends the
# retention, transition, and lifecycle obligations of ADR-0012 until an ADR accepted before the first
# release reinstates them, and the single current contract changes the official set in place.


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    try:
        count = validate_registry(args.root)
    except (OSError, ValueError, KeyError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    print(f"OK: {count} official definitions, checksum pin, closed grammar, and key set valid")
    print("History: retained-definition check suspended (ADR-0021 decision 7)")
    print("Scope: offline contract validation only; no runtime envelope or migration support claimed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
