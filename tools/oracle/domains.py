"""Domain-separated SHA-256 identities, recomputed from the contract registry.

Every digest is SHA-256(domain_ascii || separator || preimage), where the domain
string, separator, and preimage description come from the `hash_domains`
section of schemas/contract-versions.json. The oracle never reads an expected
hash and returns it; it always recomputes the digest from bytes.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
from typing import Any, Dict, List

REPO_ROOT = Path(__file__).resolve().parents[2]
CONTRACT_VERSIONS_PATH = REPO_ROOT / "schemas" / "contract-versions.json"


def load_contract(path: Path = CONTRACT_VERSIONS_PATH) -> Dict[str, Any]:
    with path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


# Every hash-domain name computed since the last drain. families.py moves the
# names of a verified item into its exercised set, so that every hash domain
# must be used by at least one verified item.
CALL_LOG: List[str] = []


class Domains:
    """Hash-domain table loaded from the contract registry."""

    def __init__(self, contract: Dict[str, Any]) -> None:
        self._table = contract["hash_domains"]

    def spec(self, name: str) -> Dict[str, str]:
        if name not in self._table:
            raise KeyError(f"unknown hash domain {name!r}")
        return self._table[name]

    def names(self):
        return sorted(self._table)

    def prefix(self, name: str) -> bytes:
        """Return domain_ascii || separator for `name`."""

        spec = self.spec(name)
        domain = spec["domain_ascii"].encode("ascii")
        separator = bytes.fromhex(spec["separator_hex"])
        if len(separator) != 1:
            raise ValueError(f"hash domain {name!r} separator must be one byte")
        return domain + separator

    def sha256(self, name: str, preimage: bytes) -> bytes:
        """Full 32-byte SHA-256 over domain || separator || preimage."""

        CALL_LOG.append(name)
        return hashlib.sha256(self.prefix(name) + bytes(preimage)).digest()

    def truncated_sha256(self, name: str, preimage: bytes, length: int) -> bytes:
        return self.sha256(name, preimage)[:length]


def transaction_id(domains: Domains, actor_id: bytes, sequence: int) -> bytes:
    """R0 transaction ID: first 16 bytes of the transaction-id domain digest.

    Preimage: ActorId[16] followed by the actor sequence as an unsigned 64-bit
    big-endian integer (the transaction-id-profile@1 layout).
    """

    if len(actor_id) != 16:
        raise ValueError("ActorId must be 16 bytes")
    if not 0 <= sequence < (1 << 64):
        raise ValueError("actor sequence must fit in u64")
    preimage = actor_id + sequence.to_bytes(8, "big")
    return domains.truncated_sha256("transaction-id", preimage, 16)
