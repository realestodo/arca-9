#!/usr/bin/env python3
"""Negative and positive tests of tools/validate_component_manifests.py (RM4.4 items E1 to E3).

Each negative case mutates a temporary copy of the official registry and of the files it
needs, so the repository is never modified. Cases follow the failure list of the RM4.4
entry in briefs/21-10-2026-pre-swiftui-library-remediation.md.
"""
from __future__ import annotations

import copy
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import validate_component_manifests as v  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
FILES = (
    "schemas/component-registry-official.json",
    "schemas/component-catalog.json",
    "schemas/component-manifest.schema.json",
    "schemas/component-catalog.schema.json",
    "schemas/contract-versions.json",
)


def dump(value: object) -> bytes:
    return (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode()


class FixtureTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="arcanine-component-validation-"))
        for relative in FILES:
            target = self.tmp / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / relative, target)
        self.registry = json.loads((ROOT / v.REGISTRY_PATH).read_text())

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def write_registry(self, registry: dict, repin: bool = True) -> None:
        raw = dump(registry)
        (self.tmp / v.REGISTRY_PATH).write_bytes(raw)
        if repin:
            contract = json.loads((self.tmp / v.CONTRACT_PATH).read_text())
            contract["supporting_profiles"]["component-registry-official"]["sha256"] = hashlib.sha256(raw).hexdigest()
            (self.tmp / v.CONTRACT_PATH).write_text(json.dumps(contract, indent=2, ensure_ascii=False) + "\n")

    def definition(self, type_id: str, version: int) -> dict:
        return next(d for d in self.registry["definitions"] if (d["type_id"], d["schema_version"]) == (type_id, version))

    def expect_error(self, fragment: str) -> None:
        with self.assertRaises(v.ValidationError) as context:
            v.validate_registry(self.tmp)
        self.assertIn(fragment, str(context.exception))


class PositiveTests(unittest.TestCase):
    def test_repository_official_registry_validates(self) -> None:
        self.assertEqual(v.validate_registry(ROOT), 24)

    def test_official_flow_capabilities_and_media_amendment(self) -> None:
        registry = json.loads((ROOT / v.REGISTRY_PATH).read_text())
        by_id = {d["type_id"]: d for d in registry["definitions"]}
        flow_slots = {
            ("core.blockquote", "content"),
            ("core.callout", "content"),
            ("core.column", "content"),
            ("core.details", "content"),
            ("core.footnote-definition", "content"),
            ("core.table-row", "cell"),
        }
        non_flow_defs = {"core.column", "core.dataset", "core.table-column", "core.table-row"}
        for tid, definition in by_id.items():
            if tid in non_flow_defs:
                self.assertNotIn("core.flow-block", definition["capabilities"], tid)
            else:
                self.assertIn("core.flow-block", definition["capabilities"], tid)
                self.assertEqual(definition["capabilities"], sorted(definition["capabilities"]), tid)
            for sname, slot in definition["slots"].items():
                if (tid, sname) in flow_slots:
                    self.assertEqual(slot.get("allowed_capabilities"), ["core.flow-block"], f"{tid}.{sname}")
                else:
                    self.assertNotIn("allowed_capabilities", slot, f"{tid}.{sname}")
        for tid in ("core.image", "core.video", "core.audio", "core.file", "core.media-embed"):
            fields = by_id[tid]["fields"]
            self.assertEqual(fields["alt"]["value_schema"], {"type": "text", "max_bytes": 2048}, tid)
            self.assertEqual(fields["asset_ref"]["value_schema"], {"type": "text", "max_bytes": 512}, tid)
        expected_width = {
            "type": "one_of",
            "options": [
                {"type": "text", "max_bytes": 32, "format": "positive_decimal"},
                {"type": "text", "max_bytes": 32, "format": "decimal_percent"},
            ],
        }
        for tid in ("core.image", "core.video", "core.file", "core.media-embed"):
            self.assertEqual(by_id[tid]["fields"]["width"]["value_schema"], expected_width, tid)
        self.assertNotIn("width", by_id["core.audio"]["fields"])
        excal_files = by_id["core.excalidraw"]["fields"]["files"]["value_schema"]["fields"]
        self.assertEqual(excal_files["asset_ref"], {"schema": {"type": "text", "max_bytes": 512}, "optional": True})

    def test_official_toc_color_amendment(self) -> None:
        registry = json.loads((ROOT / v.REGISTRY_PATH).read_text())
        by_id = {d["type_id"]: d for d in registry["definitions"]}
        toc = by_id["core.toc"]
        self.assertEqual(
            toc["fields"],
            {
                "color": {
                    "kind": "profile_state",
                    "state_class": "replicated",
                    "required": False,
                    "immutable": False,
                    "value_schema": {
                        "type": "text",
                        "max_bytes": 64,
                        "format": "ascii",
                    },
                }
            },
        )
        command_names = [cmd["name"] for cmd in toc["commands"]]
        self.assertIn("set_field", command_names)
        set_field_cmd = next(cmd for cmd in toc["commands"] if cmd["name"] == "set_field")
        self.assertEqual(set_field_cmd, {"name": "set_field", "runtime_command": "SetField", "atomic": True})

    def test_cli_runs_with_the_ci_arguments(self) -> None:
        # The CI arguments are the root alone: the retained-definition check (--baseline-ref) is
        # suspended by ADR-0021 decision 7, so the CLI reports that it does not check history.
        with tempfile.TemporaryDirectory(prefix="arcanine-cli-") as scratch:
            root = Path(scratch)
            for relative in FILES:
                target = root / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(ROOT / relative, target)
            result = subprocess.run(
                [sys.executable, "-I", str(ROOT / "tools/validate_component_manifests.py"), "--root", str(root)],
                capture_output=True, text=True, check=False,
            )
            refused = subprocess.run(
                [sys.executable, "-I", str(ROOT / "tools/validate_component_manifests.py"),
                 "--root", str(root), "--baseline-ref", "HEAD"],
                capture_output=True, text=True, check=False,
            )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("OK: 24 official definitions", result.stdout)
        self.assertIn("retained-definition check suspended (ADR-0021 decision 7)", result.stdout)
        self.assertNotEqual(refused.returncode, 0, "the removed --baseline-ref argument must be refused")


class NegativeTests(FixtureTests):
    def test_one_byte_change_breaks_the_checksum_pin(self) -> None:
        # A whitespace byte changes the file but keeps it valid JSON, so only the pin can fail.
        raw = (self.tmp / v.REGISTRY_PATH).read_bytes()
        self.assertTrue(raw.startswith(b"{\n"))
        (self.tmp / v.REGISTRY_PATH).write_bytes(b"{ " + raw[2:])
        self.expect_error("checksum")

    def test_value_schema_outside_the_closed_grammar_is_refused(self) -> None:
        # JSON-schema vocabulary (integer with minimum and maximum) is the RM4.1 defect.
        self.definition("core.heading", 1)["fields"]["level"]["value_schema"] = {
            "type": "integer", "minimum": 1, "maximum": 6,
        }
        self.write_registry(self.registry)
        self.expect_error("closed grammar")

    def test_value_schema_extra_key_is_refused(self) -> None:
        self.definition("core.heading", 1)["fields"]["level"]["value_schema"] = {
            "type": "int", "min": 1, "max": 6, "format": "uri",
        }
        self.write_registry(self.registry)
        self.expect_error("closed shape")

    def test_unsorted_definitions_are_refused(self) -> None:
        self.registry["definitions"].reverse()
        self.write_registry(self.registry)
        self.expect_error("sorted")

    def test_duplicate_definition_key_is_refused(self) -> None:
        self.registry["definitions"].append(copy.deepcopy(self.definition("core.paragraph", 1)))
        self.write_registry(self.registry)
        self.expect_error("duplicate")

    def test_missing_official_definition_is_refused(self) -> None:
        self.registry["definitions"] = [d for d in self.registry["definitions"] if d["type_id"] != "core.paragraph"]
        self.write_registry(self.registry)
        self.expect_error("official key set")

    # RM4.5 R2b (planner decision D3): the official heading and paragraph have no slots any more (the
    # container example of the kernel tests carries the former children and aside slots), so the two
    # premises of the removed slot-limit tests become: a text block that declares a slot is refused.
    def test_heading_with_a_slot_is_refused(self) -> None:
        self.definition("core.heading", 1)["slots"]["aside"] = {
            "allowed_definitions": [{"type_id": "core.paragraph", "schema_version": 1}], "min": 0, "max": 1,
        }
        self.write_registry(self.registry)
        self.expect_error("no slots")

    def test_paragraph_with_a_children_slot_is_refused(self) -> None:
        self.definition("core.paragraph", 1)["slots"]["children"] = {
            "allowed_definitions": [{"type_id": "core.paragraph", "schema_version": 1}], "min": 0, "max": None,
        }
        self.write_registry(self.registry)
        self.expect_error("no slots")

    # RM4.6 P2 (ADR-0023 decision 2, rule F1): the slot family of the manifest grammar.
    def family_slot(self, **overrides: object) -> dict:
        slot = {
            "allowed_definitions": [{"type_id": "core.paragraph", "schema_version": 1}],
            "min": 0,
            "max": None,
            "slot_family": {
                "prefix": "cell",
                "key_slot": "columns",
                "key_definition": {"type_id": "core.dataset", "schema_version": 1},
            },
        }
        slot.update(overrides)
        return slot

    def test_slot_family_on_an_official_definition_is_accepted(self) -> None:
        self.definition("core.dataset", 1)["slots"]["cell"] = self.family_slot()
        self.write_registry(self.registry)
        self.assertEqual(v.validate_registry(self.tmp), 24)

    def test_slot_family_named_other_than_its_prefix_is_refused(self) -> None:
        self.definition("core.dataset", 1)["slots"]["cells"] = self.family_slot()
        self.write_registry(self.registry)
        self.expect_error("named by its prefix")

    def test_slot_family_prefix_other_than_cell_is_refused(self) -> None:
        # ADR-0023 decision 2 fixes the prefix: the entry is named by it, so "row" named "row" is
        # consistent in itself and still refused.
        slot = self.family_slot()
        slot["slot_family"]["prefix"] = "row"
        self.definition("core.dataset", 1)["slots"]["row"] = slot
        self.write_registry(self.registry)
        self.expect_error('prefix must be "cell"')

    def test_slot_family_with_a_minimum_or_a_maximum_is_refused(self) -> None:
        for override in ({"min": 1}, {"max": 4}):
            self.registry = json.loads((ROOT / v.REGISTRY_PATH).read_text())
            self.definition("core.dataset", 1)["slots"]["cell"] = self.family_slot(**override)
            self.write_registry(self.registry)
            self.expect_error("min must be 0 and max null")

    def test_slot_family_rule_is_closed(self) -> None:
        for mutate, fragment in (
            (lambda rule: rule.pop("key_slot"), "slot_family keys"),
            (lambda rule: rule.update(extra=1), "slot_family keys"),
            (lambda rule: rule.update(key_slot="Co:lumns"), "plain slot grammar"),
            (lambda rule: rule.update(prefix="cell:"), "plain slot grammar"),
            (lambda rule: rule.update(key_definition={"type_id": "core.missing", "schema_version": 1}), "outside the official set"),
        ):
            self.registry = json.loads((ROOT / v.REGISTRY_PATH).read_text())
            slot = self.family_slot()
            mutate(slot["slot_family"])
            self.definition("core.dataset", 1)["slots"]["cell"] = slot
            self.write_registry(self.registry)
            self.expect_error(fragment)

    def test_static_slot_with_the_family_separator_is_refused(self) -> None:
        self.definition("core.dataset", 1)["slots"]["cell:00000000000000000000000000000000"] = {
            "allowed_definitions": [{"type_id": "core.paragraph", "schema_version": 1}], "min": 0, "max": None,
        }
        self.write_registry(self.registry)
        self.expect_error("keys differ")

    def test_heading_level_outside_one_to_six_is_refused(self) -> None:
        self.definition("core.heading", 1)["fields"]["level"]["value_schema"] = {"type": "int", "min": 0, "max": 7}
        self.write_registry(self.registry)
        self.expect_error("level must be a required mutable integer register of 1 to 6")

    def test_heading_level_may_not_be_immutable(self) -> None:
        self.definition("core.heading", 1)["fields"]["level"]["immutable"] = True
        self.write_registry(self.registry)
        self.expect_error("mutable integer register")

    def test_unknown_state_profile_is_refused(self) -> None:
        self.definition("core.paragraph", 1)["state_profile"] = "core.other.v1"
        self.write_registry(self.registry)
        self.expect_error("closed set")

    def test_legacy_typed_profiles_are_refused(self) -> None:
        # RM4.5 R2c: the four typed profiles are no longer named by any definition.
        for profile in ("core.text-block.v1", "core.dataset.v2", "core.table-view.v1", "core.chart-view.v1"):
            with self.subTest(profile=profile):
                self.registry = json.loads((ROOT / v.REGISTRY_PATH).read_text())
                self.definition("core.paragraph", 1)["state_profile"] = profile
                self.write_registry(self.registry)
                self.expect_error("closed set")

    def test_the_official_set_uses_the_three_profiles(self) -> None:
        profiles = {definition["state_profile"] for definition in self.registry["definitions"]}
        self.assertEqual(profiles, {"core.generic.v1", "core.dataset.v3", "core.derived-view.v1"})
        self.assertEqual(self.definition("core.dataset", 1)["state_profile"], "core.dataset.v3")
        for type_id in ("core.table-view", "core.chart-view"):
            self.assertEqual(self.definition(type_id, 1)["state_profile"], "core.derived-view.v1")

    def test_official_dataset_with_a_third_register_is_refused(self) -> None:
        self.definition("core.dataset", 1)["fields"]["notes"] = {
            "kind": "profile_state", "state_class": "replicated", "required": False,
            "immutable": False, "value_schema": {"type": "text"},
        }
        self.write_registry(self.registry)
        self.expect_error("exactly columns and cells")

    def test_official_dataset_columns_must_be_immutable(self) -> None:
        self.definition("core.dataset", 1)["fields"]["columns"]["immutable"] = False
        self.write_registry(self.registry)
        self.expect_error("columns must be an immutable required profile_state")

    def test_official_dataset_cell_integers_are_signed_64_bit(self) -> None:
        options = self.definition("core.dataset", 1)["fields"]["cells"]["value_schema"]["options"]
        options[1] = {"type": "int"}
        self.write_registry(self.registry)
        self.expect_error("cells must be a profile_map")

    def test_official_dataset_cell_key_is_bounded_by_266_bytes(self) -> None:
        self.definition("core.dataset", 1)["fields"]["cells"]["key_schema"]["max_bytes"] = 512
        self.write_registry(self.registry)
        self.expect_error("cells must be a profile_map")

    def test_official_view_with_a_second_reference_is_refused(self) -> None:
        self.definition("core.table-view", 1)["fields"]["other"] = copy.deepcopy(
            self.definition("core.table-view", 1)["fields"]["source"]
        )
        self.write_registry(self.registry)
        self.expect_error("exactly one reference field")

    def test_official_view_source_must_be_immutable(self) -> None:
        self.definition("core.chart-view", 1)["fields"]["source"]["immutable"] = False
        self.write_registry(self.registry)
        self.expect_error("source must be immutable")

    def test_official_view_source_must_target_the_dataset(self) -> None:
        self.definition("core.table-view", 1)["fields"]["source"]["target_definitions"] = [
            {"type_id": "core.chart-view", "schema_version": 1}
        ]
        self.write_registry(self.registry)
        self.expect_error("source must be immutable, strong_local, same_scope, and target core.dataset@1")

    def test_official_chart_fields_are_required_and_immutable(self) -> None:
        # Rule V2 validates the column named by a chart field at projection, so the definition only
        # fixes the two registers: required, immutable text of at most 64 bytes.
        fields = self.definition("core.chart-view", 1)["fields"]
        for name in ("label_field", "value_field"):
            self.assertEqual(fields[name]["required"], True)
            self.assertEqual(fields[name]["immutable"], True)
            self.assertEqual(fields[name]["value_schema"], {"type": "text", "max_bytes": 64})

    def test_command_outside_the_profile_is_refused(self) -> None:
        self.definition("core.paragraph", 1)["commands"][0]["runtime_command"] = "DeleteEverything"
        self.write_registry(self.registry)
        self.expect_error("not supported by the profile")

    def test_schema_refuses_more_capabilities_than_the_limit(self) -> None:
        # The 64-capability limit of ADR-0022 decision 10 is a schema bound; no hand-written check counts it.
        self.definition("core.paragraph", 1)["capabilities"] = [f"example.cap-{index}" for index in range(65)]
        self.write_registry(self.registry)
        self.expect_error("violates schemas/component-manifest.schema.json")

    def test_schema_refuses_a_catalog_command_name_outside_the_pattern(self) -> None:
        catalog = json.loads((self.tmp / v.CATALOG_PATH).read_text())
        catalog["state_profiles"]["core.dataset.v3"]["commands"].append("create dataset")
        (self.tmp / v.CATALOG_PATH).write_text(json.dumps(catalog, indent=2, ensure_ascii=False) + "\n")
        self.expect_error("violates schemas/component-catalog.schema.json")

    def test_epoch_one_file_must_not_exist(self) -> None:
        (self.tmp / "schemas/component-registry-epoch-1.json").write_text("{}\n")
        self.expect_error("epoch-1 registry file must not exist")

    def test_catalog_must_not_carry_a_registry_epoch(self) -> None:
        catalog = json.loads((self.tmp / v.CATALOG_PATH).read_text())
        catalog["registry_epoch"] = 2
        (self.tmp / v.CATALOG_PATH).write_text(json.dumps(catalog, indent=2) + "\n")
        self.expect_error("keeps only")

    def test_float_in_the_registry_is_refused(self) -> None:
        raw = (self.tmp / v.REGISTRY_PATH).read_text().replace('"min": 1,', '"min": 1.5,', 1)
        (self.tmp / v.REGISTRY_PATH).write_text(raw)
        self.assertRaises(v.ValidationError, v.read_json, self.tmp / v.REGISTRY_PATH, v.REGISTRY_BYTES)

    def test_duplicate_json_keys_are_refused(self) -> None:
        path = self.tmp / "duplicate.json"
        path.write_text('{"registry_format": 1, "registry_format": 1, "definitions": []}')
        self.assertRaises(v.ValidationError, v.read_json, path, v.REGISTRY_BYTES)

    # The retained-definition check (an official definition may not change or disappear against a
    # Git baseline) is not tested: ADR-0021 decision 7 suspends it, and the validator no longer has it.

    def test_type_id_grammar_boundaries(self) -> None:
        profiles = json.loads((self.tmp / v.CATALOG_PATH).read_text())["state_profiles"]
        official = set(v.OFFICIAL_KEYS)
        for type_id in ["core.Heading", "core", "core..heading", "core.1heading"]:
            candidate = copy.deepcopy(self.definition("core.paragraph", 1))
            candidate["type_id"] = type_id
            with self.assertRaises(v.ValidationError, msg=type_id):
                v.validate_definition(candidate, profiles, official)
        at_limit = copy.deepcopy(self.definition("core.paragraph", 1))
        at_limit["type_id"] = "core." + "a" * 123
        self.assertEqual(v.validate_definition(at_limit, profiles, official)[0], at_limit["type_id"])
        over_limit = copy.deepcopy(at_limit)
        over_limit["type_id"] = "core." + "a" * 124
        with self.assertRaises(v.ValidationError):
            v.validate_definition(over_limit, profiles, official)

    def test_core_reservation_refuses_a_non_core_type_in_the_official_set(self) -> None:
        profiles = json.loads((self.tmp / v.CATALOG_PATH).read_text())["state_profiles"]
        candidate = copy.deepcopy(self.definition("core.paragraph", 1))
        candidate["type_id"] = "example.paragraph"
        with self.assertRaises(v.ValidationError) as context:
            v.validate_definition(candidate, profiles, set(v.OFFICIAL_KEYS))
        self.assertIn("core. type identifiers", str(context.exception))

    def test_slot_with_empty_allowed_definitions_and_allowed_capabilities_is_accepted(self) -> None:
        self.definition("core.blockquote", 1)["slots"]["content"]["allowed_definitions"] = []
        self.definition("core.blockquote", 1)["slots"]["content"]["allowed_capabilities"] = ["core.flow-block"]
        self.write_registry(self.registry)
        self.assertEqual(v.validate_registry(self.tmp), 24)

    def test_slot_with_both_allowed_definitions_and_capabilities_empty_is_refused(self) -> None:
        slot = self.definition("core.blockquote", 1)["slots"]["content"]
        slot["allowed_definitions"] = []
        slot.pop("allowed_capabilities", None)
        self.write_registry(self.registry)
        self.expect_error("at least one allowed definition or allowed capability")

    def test_slot_with_empty_allowed_capabilities_array_is_refused(self) -> None:
        self.definition("core.blockquote", 1)["slots"]["content"]["allowed_capabilities"] = []
        self.write_registry(self.registry)
        self.expect_error("allowed_capabilities")

    def test_slot_with_duplicate_or_malformed_allowed_capabilities_is_refused(self) -> None:
        for caps in (["core.flow-block", "core.flow-block"], ["BadCap"], ["core." + "a" * 124]):
            with self.subTest(caps=caps):
                self.registry = json.loads((ROOT / v.REGISTRY_PATH).read_text())
                self.definition("core.blockquote", 1)["slots"]["content"]["allowed_capabilities"] = caps
                self.write_registry(self.registry)
                self.expect_error("allowed_capabilities")


# The value-schema boundary cases of ADR-0022 decision 4 and schemas/wire-protocol.cddl (RM4.4 run 8,
# R6). The validator and the JSON schema must agree on every case, and the Rust grammar is tested by
# registry_append_tests::value_schema_grammar_boundaries_follow_decision_4 with the same cases.
VALUE_SCHEMA_ACCEPTED = (
    {"type": "record", "fields": {}, "open": True},
    {"type": "record", "fields": {}},
    {"type": "record", "fields": {"Upper-Case 1": {"schema": {"type": "null"}, "optional": False}}},
    {"type": "bytes", "exact_size": 65537},
    {"type": "bytes", "max_bytes": 65536},
    {"type": "one_of", "options": [{"type": "null"}] * 65},
    {"type": "text", "max_bytes": 65536},
    {"type": "int", "min": -(2**63), "max": 2**63 - 1},
)
VALUE_SCHEMA_REFUSED = (
    {"type": "record", "fields": {}, "open": False},
    {"type": "record", "fields": {}, "open": "yes"},
    {"type": "bytes", "max_bytes": 65537},
    {"type": "bytes", "exact_size": -1},
    {"type": "one_of", "options": [{"type": "null"}]},
    {"type": "text", "max_bytes": 65537},
    {"type": "text", "format": "any"},
    {"type": "int", "min": 1.5},
)


class ValueSchemaGrammarTests(unittest.TestCase):
    def test_validator_follows_decision_4(self) -> None:
        for schema in VALUE_SCHEMA_ACCEPTED:
            with self.subTest(schema=schema):
                v.value_schema_ok(schema)
        for schema in VALUE_SCHEMA_REFUSED:
            with self.subTest(schema=schema):
                with self.assertRaises(v.ValidationError):
                    v.value_schema_ok(schema)

    def test_json_schema_follows_decision_4(self) -> None:
        from jsonschema import Draft202012Validator

        schema, _ = v.read_json(ROOT / v.DEFINITION_SCHEMA_PATH, v.REGISTRY_BYTES)
        validator = Draft202012Validator({"$ref": "#/$defs/value_schema", "$defs": schema["$defs"]})
        for document in VALUE_SCHEMA_ACCEPTED:
            with self.subTest(schema=document):
                self.assertEqual(list(validator.iter_errors(document)), [])
        for document in VALUE_SCHEMA_REFUSED:
            with self.subTest(schema=document):
                self.assertTrue(list(validator.iter_errors(document)), "the JSON schema must refuse it")

    def test_text_format_is_one_of_the_closed_formats(self) -> None:
        # ADR-0023 decision 4: a text schema may carry one closed format; any other name is refused.
        v.value_schema_ok({"type": "text", "format": "decimal"})
        with self.assertRaises(v.ValidationError):
            v.value_schema_ok({"type": "text", "format": "hex_color"})



def appended_generic() -> dict:
    """A core.generic.v1 definition appended by operation 131 (RM4.5 R1, ADR-0022 decision 5)."""
    return {
        "manifest_format": 1,
        "type_id": "com.example.card",
        "schema_version": 1,
        "state_profile": "core.generic.v1",
        "fields": {
            "title": {"kind": "profile_state", "state_class": "replicated", "required": True,
                      "immutable": False, "value_schema": {"type": "text", "max_bytes": 64}},
            "tags": {"kind": "profile_map", "state_class": "replicated", "required": False,
                     "key_schema": {"type": "text", "max_bytes": 16},
                     "value_schema": {"type": "int", "min": 0, "max": 9}},
            "body": {"kind": "owned_resource", "state_class": "replicated", "required": True,
                     "primitive": "RText", "text_policy": "rich"},
            "cache": {"kind": "local", "state_class": "derived", "required": False},
        },
        "slots": {},
        "commands": [{"name": "set_title", "runtime_command": "SetField", "atomic": True}],
        "anchors": ["text_point", "text_range"],
        "capabilities": [],
        "migration_policy": "explicit_only",
    }


def appended_dataset_v3() -> dict:
    expected_columns = {
        "type": "array",
        "max_items": 256,
        "items": {"type": "record", "fields": {
            "field_id": {"schema": {"type": "text", "max_bytes": 64}, "optional": False},
            "type": {"schema": {"type": "text", "enum": ["text", "int"]}, "optional": False},
        }},
    }
    return {
        "manifest_format": 1,
        "type_id": "com.example.table",
        "schema_version": 1,
        "state_profile": "core.dataset.v3",
        "fields": {
            "columns": {"kind": "profile_state", "state_class": "replicated", "required": True,
                        "immutable": True, "value_schema": expected_columns},
            "cells": {"kind": "profile_map", "state_class": "replicated", "required": False,
                      "key_schema": {"type": "text", "max_bytes": 266},
                      "value_schema": {"type": "one_of", "options": [
                          {"type": "text", "max_bytes": 65536},
                          {"type": "int", "min": -(2**63), "max": 2**63 - 1}]}},
        },
        "slots": {},
        "commands": [{"name": "create", "runtime_command": "CreateComponent", "atomic": True}],
        "anchors": [],
        "capabilities": [],
        "migration_policy": "explicit_only",
    }


def appended_derived_view() -> dict:
    return {
        "manifest_format": 1,
        "type_id": "com.example.view",
        "schema_version": 1,
        "state_profile": "core.derived-view.v1",
        "fields": {
            "source": {"kind": "reference", "state_class": "replicated", "required": True,
                       "target_definitions": [{"type_id": "core.dataset", "schema_version": 1}],
                       "integrity": "strong_local", "scope_policy": "same_scope", "immutable": True},
            "projection": {"kind": "local", "state_class": "derived", "required": False},
        },
        "slots": {},
        "commands": [{"name": "create", "runtime_command": "CreateComponent", "atomic": True}],
        "anchors": [],
        "capabilities": [],
        "migration_policy": "explicit_only",
    }


class AppendedDefinitionTests(unittest.TestCase):
    """The grammar of definitions that operation 131 appends (ADR-0022 rule R-f, RM4.5 R1)."""

    def expect_refused(self, definition: dict, fragment: str) -> None:
        with self.assertRaises(v.ValidationError) as context:
            v.validate_appended_definition(definition)
        self.assertIn(fragment, str(context.exception))

    def test_the_three_profiles_are_admitted(self) -> None:
        self.assertEqual(v.validate_appended_definition(appended_generic()), ("com.example.card", 1))
        self.assertEqual(v.validate_appended_definition(appended_dataset_v3()), ("com.example.table", 1))
        self.assertEqual(v.validate_appended_definition(appended_derived_view()), ("com.example.view", 1))

    def test_owned_field_requires_a_text_policy(self) -> None:
        definition = appended_generic()
        del definition["fields"]["body"]["text_policy"]
        self.expect_refused(definition, "owned field 'body' keys")

    def test_text_policy_is_rich_or_plain(self) -> None:
        definition = appended_generic()
        definition["fields"]["body"]["text_policy"] = "bold"
        self.expect_refused(definition, "text_policy")

    def test_appended_definitions_leave_the_core_namespace(self) -> None:
        definition = appended_generic()
        definition["type_id"] = "core.card"
        self.expect_refused(definition, "core.")

    def test_profile_outside_the_three_is_refused(self) -> None:
        definition = appended_generic()
        definition["state_profile"] = "core.generic.v2"
        self.expect_refused(definition, "closed set")

    def test_generic_command_names_only(self) -> None:
        definition = appended_generic()
        definition["commands"][0]["runtime_command"] = "CreateTextBlock"
        self.expect_refused(definition, "generic command")

    def test_dataset_v3_needs_exactly_columns_and_cells(self) -> None:
        definition = appended_dataset_v3()
        definition["fields"]["notes"] = {"kind": "profile_state", "state_class": "replicated",
                                         "required": False, "immutable": False,
                                         "value_schema": {"type": "text"}}
        self.expect_refused(definition, "exactly columns and cells")

    def test_dataset_v3_cell_integers_are_signed_64_bit(self) -> None:
        definition = appended_dataset_v3()
        definition["fields"]["cells"]["value_schema"]["options"][1] = {"type": "int"}
        self.expect_refused(definition, "cells must be a profile_map")

    def test_derived_view_source_is_strong_local_same_scope_core_dataset_1(self) -> None:
        definition = appended_derived_view()
        definition["fields"]["source"]["integrity"] = "soft_loadable"
        self.expect_refused(definition, "source")

    def test_profile_map_key_is_bounded_by_512_bytes(self) -> None:
        definition = appended_generic()
        definition["fields"]["tags"]["key_schema"]["max_bytes"] = 513
        self.expect_refused(definition, "key schema")

    def test_appended_slot_allowed_capabilities_rules(self) -> None:
        # Empty allowed_definitions with non-empty allowed_capabilities is admitted (ADR-0028).
        definition = appended_generic()
        definition["slots"]["content"] = {
            "allowed_definitions": [],
            "allowed_capabilities": ["core.flow-block"],
            "min": 0,
            "max": None,
        }
        self.assertEqual(v.validate_appended_definition(definition), ("com.example.card", 1))

        # Both empty is refused.
        both_empty = appended_generic()
        both_empty["slots"]["content"] = {"allowed_definitions": [], "min": 0, "max": None}
        self.expect_refused(both_empty, "at least one allowed definition or allowed capability")

        # Empty allowed_capabilities list is refused.
        empty_caps = appended_generic()
        empty_caps["slots"]["content"] = {
            "allowed_definitions": [{"type_id": "core.paragraph", "schema_version": 1}],
            "allowed_capabilities": [],
            "min": 0,
            "max": None,
        }
        self.expect_refused(empty_caps, "allowed_capabilities")

        # Duplicate or malformed capability ID is refused.
        dup_caps = appended_generic()
        dup_caps["slots"]["content"] = {
            "allowed_definitions": [],
            "allowed_capabilities": ["core.flow-block", "core.flow-block"],
            "min": 0,
            "max": None,
        }
        self.expect_refused(dup_caps, "allowed_capabilities")

    def test_appended_reserves_undeclared_core_capabilities_and_allows_official_and_vendor(self) -> None:
        # Undeclared core.* capability on definition is refused.
        bad_def = appended_generic()
        bad_def["capabilities"] = ["core.evil-cap"]
        self.expect_refused(bad_def, "undeclared core.* capability")

        # Undeclared core.* capability on slot allowed_capabilities is refused.
        bad_slot = appended_generic()
        bad_slot["slots"]["content"] = {
            "allowed_definitions": [],
            "allowed_capabilities": ["core.evil-cap"],
            "min": 0,
            "max": None,
        }
        self.expect_refused(bad_slot, "undeclared core.* capability")

        # Official core.* capabilities + vendor capabilities are accepted.
        valid = appended_generic()
        valid["capabilities"] = [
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
            "com.vendor.cap",
        ]
        valid["slots"]["content"] = {
            "allowed_definitions": [],
            "allowed_capabilities": ["core.flow-block", "core.container", "com.vendor.cap"],
            "min": 0,
            "max": None,
        }
        self.assertEqual(v.validate_appended_definition(valid), ("com.example.card", 1))

    def test_unique_among_siblings_requires_required_and_immutable(self) -> None:
        # Valid: required=true, immutable=true, unique_among_siblings=true.
        valid = appended_generic()
        valid["fields"]["section_key"] = {
            "kind": "profile_state", "state_class": "replicated",
            "required": True, "immutable": True, "unique_among_siblings": True,
            "value_schema": {"type": "text", "max_bytes": 64},
        }
        self.assertEqual(v.validate_appended_definition(valid), ("com.example.card", 1))

        # Valid: unique_among_siblings=false does not require required/immutable.
        explicit_false = appended_generic()
        explicit_false["fields"]["title"]["unique_among_siblings"] = False
        self.assertEqual(v.validate_appended_definition(explicit_false), ("com.example.card", 1))

        # Refused: mutable.
        mutable = copy.deepcopy(valid)
        mutable["fields"]["section_key"]["immutable"] = False
        self.expect_refused(mutable, "unique_among_siblings")

        # Refused: optional.
        optional = copy.deepcopy(valid)
        optional["fields"]["section_key"]["required"] = False
        self.expect_refused(optional, "unique_among_siblings")

        # Refused: non-boolean.
        non_bool = copy.deepcopy(valid)
        non_bool["fields"]["section_key"]["unique_among_siblings"] = "yes"
        self.expect_refused(non_bool, "unique_among_siblings")

    def test_owned_text_allowed_marks_and_inlines_rules(self) -> None:
        # Valid rich subsets (including explicit empty subsets).
        subset = appended_generic()
        subset["fields"]["body"]["allowed_marks"] = ["core.bold", "core.italic", "core.link"]
        subset["fields"]["body"]["allowed_inlines"] = ["core.mention"]
        self.assertEqual(v.validate_appended_definition(subset), ("com.example.card", 1))

        empty_subsets = appended_generic()
        empty_subsets["fields"]["body"]["allowed_marks"] = []
        empty_subsets["fields"]["body"]["allowed_inlines"] = []
        self.assertEqual(v.validate_appended_definition(empty_subsets), ("com.example.card", 1))

        # Forbidden on plain (even empty lists).
        for key in ("allowed_marks", "allowed_inlines"):
            with self.subTest(plain_key=key):
                plain = appended_generic()
                plain["fields"]["body"]["text_policy"] = "plain"
                plain["fields"]["body"][key] = []
                self.expect_refused(plain, "plain")

        # Unknown, suggestion, or duplicate mark keys refused.
        for bad_marks in (
            ["core.unknown"],
            ["core.suggestion:" + "0" * 32],
            ["core.bold", "core.bold"],
        ):
            with self.subTest(bad_marks=bad_marks):
                bad = appended_generic()
                bad["fields"]["body"]["allowed_marks"] = bad_marks
                self.expect_refused(bad, "allowed_marks")

        # Unknown or duplicate inline kinds refused.
        for bad_inlines in (
            ["core.embed"],
            ["core.mention", "core.mention"],
        ):
            with self.subTest(bad_inlines=bad_inlines):
                bad = appended_generic()
                bad["fields"]["body"]["allowed_inlines"] = bad_inlines
                self.expect_refused(bad, "allowed_inlines")



class AppendedSchemaTests(unittest.TestCase):
    """The JSON schema of appended definitions agrees with the validator (RM4.5 R1)."""

    def validator(self):
        from jsonschema import Draft202012Validator

        schema, _ = v.read_json(ROOT / v.DEFINITION_SCHEMA_PATH, v.REGISTRY_BYTES)
        return Draft202012Validator({"$ref": "#/$defs/appended_definition", "$defs": schema["$defs"]})

    def test_schema_accepts_the_three_profiles(self) -> None:
        validator = self.validator()
        for document in (appended_generic(), appended_dataset_v3(), appended_derived_view()):
            with self.subTest(profile=document["state_profile"]):
                self.assertEqual(list(validator.iter_errors(document)), [])

    def test_schema_refuses_owned_fields_without_text_policy(self) -> None:
        document = appended_generic()
        del document["fields"]["body"]["text_policy"]
        self.assertTrue(list(self.validator().iter_errors(document)))

    def test_schema_refuses_core_identifiers_and_legacy_profiles(self) -> None:
        document = appended_generic()
        document["type_id"] = "core.card"
        self.assertTrue(list(self.validator().iter_errors(document)))
        legacy = appended_generic()
        legacy["state_profile"] = "core.text-block.v1"
        self.assertTrue(list(self.validator().iter_errors(legacy)))

    def test_schema_agrees_on_slots_unique_siblings_and_text_subsets(self) -> None:
        validator = self.validator()

        # Accepted: capability-only slot, unique required immutable field, rich text subsets.
        valid = appended_generic()
        valid["slots"]["content"] = {
            "allowed_definitions": [],
            "allowed_capabilities": ["core.flow-block"],
            "min": 0,
            "max": None,
        }
        valid["fields"]["section_key"] = {
            "kind": "profile_state", "state_class": "replicated",
            "required": True, "immutable": True, "unique_among_siblings": True,
            "value_schema": {"type": "text", "max_bytes": 64},
        }
        valid["fields"]["body"]["allowed_marks"] = ["core.bold", "core.link"]
        valid["fields"]["body"]["allowed_inlines"] = []
        self.assertEqual(list(validator.iter_errors(valid)), [])

        # Refused: slot with both empty.
        both_empty = copy.deepcopy(valid)
        both_empty["slots"]["content"] = {"allowed_definitions": [], "min": 0, "max": None}
        self.assertTrue(list(validator.iter_errors(both_empty)))

        # Refused: slot with empty allowed_capabilities.
        empty_caps = copy.deepcopy(valid)
        empty_caps["slots"]["content"]["allowed_capabilities"] = []
        self.assertTrue(list(validator.iter_errors(empty_caps)))

        # Refused: unique_among_siblings=true with mutable or optional field.
        bad_unique_mut = copy.deepcopy(valid)
        bad_unique_mut["fields"]["section_key"]["immutable"] = False
        self.assertTrue(list(validator.iter_errors(bad_unique_mut)))
        bad_unique_opt = copy.deepcopy(valid)
        bad_unique_opt["fields"]["section_key"]["required"] = False
        self.assertTrue(list(validator.iter_errors(bad_unique_opt)))

        # Refused: allowed_marks / allowed_inlines on plain, or unknown/duplicate values.
        plain_marks = appended_generic()
        plain_marks["fields"]["body"]["text_policy"] = "plain"
        plain_marks["fields"]["body"]["allowed_marks"] = []
        self.assertTrue(list(validator.iter_errors(plain_marks)))

        plain_inlines = appended_generic()
        plain_inlines["fields"]["body"]["text_policy"] = "plain"
        plain_inlines["fields"]["body"]["allowed_inlines"] = []
        self.assertTrue(list(validator.iter_errors(plain_inlines)))

        dup_marks = appended_generic()
        dup_marks["fields"]["body"]["allowed_marks"] = ["core.bold", "core.bold"]
        self.assertTrue(list(validator.iter_errors(dup_marks)))

        unknown_inline = appended_generic()
        unknown_inline["fields"]["body"]["allowed_inlines"] = ["core.embed"]
        self.assertTrue(list(validator.iter_errors(unknown_inline)))

        # Refused: undeclared core.* capability in capabilities or slot allowed_capabilities.
        evil_cap = appended_generic()
        evil_cap["capabilities"] = ["core.evil-cap"]
        self.assertTrue(list(validator.iter_errors(evil_cap)))

        evil_slot_cap = appended_generic()
        evil_slot_cap["slots"]["content"] = {
            "allowed_definitions": [],
            "allowed_capabilities": ["core.evil-cap"],
            "min": 0,
            "max": None,
        }
        self.assertTrue(list(validator.iter_errors(evil_slot_cap)))

        # Accepted: official core.* capabilities and vendor capabilities.
        good_caps = appended_generic()
        good_caps["capabilities"] = ["core.flow-block", "core.container", "com.vendor.cap"]
        good_caps["slots"]["content"] = {
            "allowed_definitions": [],
            "allowed_capabilities": ["core.flow-block", "core.container", "com.vendor.cap"],
            "min": 0,
            "max": None,
        }
        self.assertEqual(list(validator.iter_errors(good_caps)), [])


if __name__ == "__main__":
    unittest.main()
