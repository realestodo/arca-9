"""The official definition set O (ADR-0022 rule R-a), read from its file and pinned.

The file path and its SHA-256 come from schemas/contract-versions.json
(`supporting_profiles.component-registry-official`). The loader fails closed:
a file whose digest differs from the pin, whose key set differs from the pinned
key set, or whose definitions are not sorted by (type_id, schema_version) is
refused. Definitions are converted to the oracle's value model; their hashes
are computed in grammar.py, where the hash domain lives.
"""

from __future__ import annotations

import hashlib
import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Dict, List, Tuple

from .cbor import CborMap

REPO_ROOT = Path(__file__).resolve().parents[2]

# The 24 definitions of O (ADR-0023 decision 1), pinned by key. A change to O is a reviewed edit here,
# together with the file and its pin in schemas/contract-versions.json.
OFFICIAL_KEYS: Tuple[Tuple[str, int], ...] = (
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
)


class OfficialRegistryError(Exception):
    """The official file is missing, does not match its pin, or is malformed."""


@dataclass(frozen=True)
class OfficialRegistry:
    path: str
    sha256: str
    definitions: List[CborMap]
    keys: Tuple[Tuple[str, int], ...]
    profiles: Tuple[str, ...]


def pin_matches(raw: bytes, pin: str) -> bool:
    """True when the SHA-256 of `raw` is the pinned lowercase hexadecimal digest."""

    return hashlib.sha256(raw).hexdigest() == pin


def _to_value(node: Any, where: str) -> Any:
    if isinstance(node, dict):
        return CborMap([(key, _to_value(item, f"{where}.{key}")) for key, item in node.items()])
    if isinstance(node, list):
        return [_to_value(item, where) for item in node]
    if node is None or isinstance(node, (bool, int, str)):
        return node
    raise OfficialRegistryError(f"{where} holds a value outside the canonical model: {type(node).__name__}")


def read(contract: Dict[str, Any]) -> bytes:
    """The bytes of the official file, at the path named by the contract."""

    return (REPO_ROOT / contract["supporting_profiles"]["component-registry-official"]["file"]).read_bytes()


def load(contract: Dict[str, Any]) -> OfficialRegistry:
    return parse(read(contract), contract)


def parse(raw: bytes, contract: Dict[str, Any]) -> OfficialRegistry:
    """Parse and check the official file bytes against the pin named by the contract."""

    entry = contract["supporting_profiles"]["component-registry-official"]
    relative = entry["file"]
    pin = entry["sha256"]
    if not pin_matches(raw, pin):
        digest = hashlib.sha256(raw).hexdigest()
        raise OfficialRegistryError(f"{relative} digest {digest} does not match the pin {pin}")
    document = json.loads(raw.decode("utf-8"))
    if not isinstance(document, dict) or document.get("registry_format") != 1:
        raise OfficialRegistryError("registry_format must be 1")
    raw_definitions = document.get("definitions")
    if not isinstance(raw_definitions, list):
        raise OfficialRegistryError("definitions must be an array")
    definitions: List[CborMap] = []
    keys: List[Tuple[str, int]] = []
    for index, node in enumerate(raw_definitions):
        if not isinstance(node, dict):
            raise OfficialRegistryError(f"definitions[{index}] must be an object")
        value = _to_value(node, f"definitions[{index}]")
        definitions.append(value)
        keys.append((node.get("type_id"), node.get("schema_version")))
    if tuple(keys) != tuple(sorted(keys)):
        raise OfficialRegistryError("definitions are not sorted by (type_id, schema_version)")
    if tuple(keys) != OFFICIAL_KEYS:
        raise OfficialRegistryError(f"definition keys {keys} differ from the pinned keys {list(OFFICIAL_KEYS)}")
    profiles = tuple(sorted({node.get("state_profile") for node in raw_definitions}))
    return OfficialRegistry(relative, pin, definitions, tuple(keys), profiles)
