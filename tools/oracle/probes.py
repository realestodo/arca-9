"""Self-probes for the strict CBOR profile, written from the rule text.

These inputs are hand-written or generated from the decode-profile tables of
SPEC-002 section 15 and the deterministic-encoding rules. They are not taken
from the runtime and not from the goldens, so a decoder that relaxes one rule
or one limit fails exactly the probe that names it. Probes are reported as
self-probes, separately from golden items.
"""

from __future__ import annotations

from typing import Any, Callable, List, Optional, Tuple

from . import cbor
from .cbor import CborMap

MIB = 1024 * 1024

# An expectation is "accept", or ("reject", error_kind, detail_fragment_or_None).
Expectation = Any


def expected_header(major: int, value: int) -> bytes:
    """Shortest-form header written from the rule, independent of the codec's helper."""

    base = major << 5
    if value < 24:
        return bytes([base | value])
    if value < 0x100:
        return bytes([base | 24, value])
    if value < 0x10000:
        return bytes([base | 25]) + value.to_bytes(2, "big")
    if value < 0x100000000:
        return bytes([base | 26]) + value.to_bytes(4, "big")
    return bytes([base | 27]) + value.to_bytes(8, "big")


def non_shortest_header(major: int, value: int) -> Optional[bytes]:
    """The same value in the next wider header, which the decoder must reject."""

    base = major << 5
    if value < 24:
        return bytes([base | 24, value])
    if value < 0x100:
        return bytes([base | 25, 0x00, value])
    if value < 0x10000:
        return bytes([base | 26]) + value.to_bytes(4, "big")
    if value < 0x100000000:
        return bytes([base | 27]) + value.to_bytes(8, "big")
    return None


BOUNDARY_VALUES = (23, 24, 255, 256, 65535, 65536, 4294967295, 4294967296)
NEGATIVE_BOUNDARY_VALUES = (-1, -24, -25, -256, -257, -65536, -65537, -4294967296, -4294967297)


def _probe(probe_id: str, raw: bytes, expectation: Expectation, limits: str = "snapshot") -> Tuple[str, bytes, Expectation, str]:
    return (probe_id, raw, expectation, limits)


def _limits_for(name: str) -> cbor.Limits:
    if name == "snapshot":
        return cbor.snapshot_limits()
    if name == "change":
        return cbor.change_limits(MIB)
    if name.startswith("frame-"):
        return cbor.frame_limits(int(name.split("-", 1)[1]))
    if name == "text-anchor":
        return cbor.text_anchor_limits()
    if name == "wrapper":
        return cbor.snapshot_wrapper_limits(64 * MIB)
    raise ValueError(name)


def _shortest_form_probes() -> List[Tuple[str, bytes, Expectation, str]]:
    probes = []
    for value in BOUNDARY_VALUES:
        probes.append(_probe(f"shortest-uint-{value}", expected_header(0, value), "accept"))
        wider = non_shortest_header(0, value)
        if wider is not None:
            probes.append(_probe(f"non-shortest-uint-{value}", wider, ("reject", "NonShortestInteger", None)))
    for value in NEGATIVE_BOUNDARY_VALUES:
        magnitude = -value - 1
        probes.append(_probe(f"shortest-negint-{value}", expected_header(1, magnitude), "accept"))
        wider = non_shortest_header(1, magnitude)
        if wider is not None:
            probes.append(_probe(f"non-shortest-negint-{value}", wider, ("reject", "NonShortestInteger", None)))
    for length in (23, 24, 255, 256, 65535, 65536):
        probes.append(_probe(f"shortest-bstr-{length}", expected_header(2, length) + b"\x00" * length, "accept"))
        probes.append(_probe(f"shortest-tstr-{length}", expected_header(3, length) + b"a" * length, "accept"))
        probes.append(_probe(f"shortest-array-{length}", expected_header(4, length) + b"\xf6" * length, "accept"))
        entries = b"".join(cbor.encode(index) + b"\xf6" for index in range(length))
        probes.append(_probe(f"shortest-map-{length}", expected_header(5, length) + entries, "accept"))
        if length < 65536:
            wider = non_shortest_header(2, length)
            if wider is not None:
                probes.append(_probe(f"non-shortest-bstr-len-{length}", wider + b"\x00" * length, ("reject", "NonShortestInteger", None)))
    # Declared lengths beyond every limit: the header is shortest, the decoder reports the limit.
    for value in (4294967295, 4294967296):
        probes.append(_probe(f"declared-array-{value}", expected_header(4, value), ("reject", "LimitExceeded", "cbor_array_entries")))
        probes.append(_probe(f"declared-map-{value}", expected_header(5, value), ("reject", "LimitExceeded", "cbor_map_entries")))
        probes.append(_probe(f"declared-bstr-{value}", expected_header(2, value), ("reject", "LimitExceeded", "cbor_byte_string_bytes")))
        probes.append(_probe(f"declared-tstr-{value}", expected_header(3, value), ("reject", "LimitExceeded", "cbor_text_string_bytes")))
    return probes


def _key_order_probes() -> List[Tuple[str, bytes, Expectation, str]]:
    # Bytewise order of encoded keys: 0x19 0x01 0x00 (256) sorts before 0x61 0x61 ("a"),
    # although the encoded key 256 is longer. A length-first order would reject it.
    return [
        _probe("key-order-bytewise-not-length-first", bytes.fromhex("a2" "190100" "00" "6161" "00"), "accept"),
        _probe("key-order-length-first-reversed", bytes.fromhex("a2" "6161" "00" "190100" "00"), ("reject", "DuplicateOrUnorderedMapKey", None)),
        _probe("key-order-b-before-aa", bytes.fromhex("a2" "6162" "01" "626161" "02"), "accept"),
        _probe("key-order-aa-before-b", bytes.fromhex("a2" "626161" "02" "6162" "01"), ("reject", "DuplicateOrUnorderedMapKey", None)),
    ]


def _depth_probes() -> List[Tuple[str, bytes, Expectation, str]]:
    def nested(count: int, innermost: str) -> bytes:
        return bytes.fromhex("81" * count + innermost)

    return [
        _probe("depth-63-nonempty-accepted", nested(63, "00"), "accept"),
        _probe("depth-64-nonempty-rejected", nested(64, "00"), ("reject", "LimitExceeded", "cbor_nesting_depth")),
        _probe("depth-empty-at-64-accepted", nested(63, "80"), "accept"),
        _probe("depth-empty-at-65-rejected", nested(64, "80"), ("reject", "LimitExceeded", "cbor_nesting_depth")),
    ]


def _limit_boundary_probes() -> List[Tuple[str, bytes, Expectation, str]]:
    probes: List[Tuple[str, bytes, Expectation, str]] = []

    # change profile: 16384 array and map entries, 1 MiB input.
    arr = lambda n: expected_header(4, n) + b"\x00" * n
    probes.append(_probe("change-array-16384-accepted", arr(16384), "accept", "change"))
    probes.append(_probe("change-array-16385-rejected", arr(16385), ("reject", "LimitExceeded", "cbor_array_entries"), "change"))
    mp = lambda n: expected_header(5, n) + b"".join(cbor.encode(i) + b"\xf6" for i in range(n))
    probes.append(_probe("change-map-16384-accepted", mp(16384), "accept", "change"))
    probes.append(_probe("change-map-16385-rejected", mp(16385), ("reject", "LimitExceeded", "cbor_map_entries"), "change"))

    # change profile: total values exactly 131072 is accepted, one more is rejected.
    # Root with 8 children; children hold 131063 items in total (total = 1 + 8 + 131063).
    def total_values_case(children: List[int]) -> bytes:
        root = expected_header(4, len(children))
        body = b"".join(expected_header(4, count) + b"\x00" * count for count in children)
        return root + body

    accept_children = [16383] * 7 + [16382]
    probes.append(_probe("change-total-values-131072-accepted", total_values_case(accept_children), "accept", "change"))
    reject_children = [16383] * 7 + [16383]
    probes.append(_probe("change-total-values-131073-rejected", total_values_case(reject_children), ("reject", "LimitExceeded", "cbor_total_values"), "change"))
    # Elision (collab-codec track_values): nine headers that each declare 16384 values
    # exceed 131072 only once tracked. In a 27-byte input the limit is not tracked, so the
    # decoder reports the end of input; in a longer input it reports the total-value limit.
    nine_headers = bytes([0x99, 0x40, 0x00]) * 9
    probes.append(_probe("change-total-values-elided-short-input", nine_headers, ("reject", "UnexpectedEof", None), "change"))
    probes.append(_probe("change-total-values-tracked-long-input", nine_headers + b"\x00" * 131072, ("reject", "LimitExceeded", "cbor_total_values"), "change"))

    # change profile: input size 1 MiB accepted, one byte more rejected before parsing.
    bstr = expected_header(2, MIB - 5) + b"\x00" * (MIB - 5)
    probes.append(_probe("change-input-1mib-accepted", bstr, "accept", "change"))
    probes.append(_probe("change-input-1mib-plus-1-rejected", bstr + b"\x00", ("reject", "LimitExceeded", "cbor_input_bytes"), "change"))

    # frame profile follows its negotiated input maximum.
    frame_payload = 65536 - len(expected_header(2, 65536 - 3))
    frame_bstr = expected_header(2, frame_payload) + b"\x00" * frame_payload
    probes.append(_probe("frame-input-64kib-accepted", frame_bstr, "accept", "frame-65536"))
    probes.append(_probe("frame-input-64kib-plus-1-rejected", frame_bstr + b"\x00", ("reject", "LimitExceeded", "cbor_input_bytes"), "frame-65536"))

    # snapshot profile: 262144 array entries, 65536 map entries, byte strings up to input limit (64 MiB), 16 MiB text strings.
    probes.append(_probe("snapshot-array-262144-accepted", arr(262144), "accept", "snapshot"))
    probes.append(_probe("snapshot-array-262145-rejected", arr(262145), ("reject", "LimitExceeded", "cbor_array_entries"), "snapshot"))
    probes.append(_probe("snapshot-map-65536-accepted", mp(65536), "accept", "snapshot"))
    probes.append(_probe("snapshot-map-65537-rejected", mp(65537), ("reject", "LimitExceeded", "cbor_map_entries"), "snapshot"))
    probes.append(_probe("snapshot-bstr-64mib-accepted", expected_header(2, 64 * MIB - 5) + b"\x00" * (64 * MIB - 5), "accept", "snapshot"))
    probes.append(_probe("snapshot-bstr-64mib-plus-1-rejected", expected_header(2, 64 * MIB + 1), ("reject", "LimitExceeded", "cbor_byte_string_bytes"), "snapshot"))
    probes.append(_probe("snapshot-tstr-16mib-accepted", expected_header(3, 16 * MIB) + b"a" * (16 * MIB), "accept", "snapshot"))
    probes.append(_probe("snapshot-tstr-16mib-plus-1-rejected", expected_header(3, 16 * MIB + 1), ("reject", "LimitExceeded", "cbor_text_string_bytes"), "snapshot"))
    # snapshot profile: total values exactly 1048576 accepted, one more rejected.
    snap_accept = [262144, 262144, 262144, 262139]
    snap_reject = [262144, 262144, 262144, 262140]
    probes.append(_probe("snapshot-total-values-1048576-accepted", total_values_case(snap_accept), "accept", "snapshot"))
    probes.append(_probe("snapshot-total-values-1048577-rejected", total_values_case(snap_reject), ("reject", "LimitExceeded", "cbor_total_values"), "snapshot"))
    # ADR-0025: both canonical-state (snapshot) and snapshot_wrapper admit byte strings above 16 MiB up to the 64 MiB input limit.
    wrapper_payload = expected_header(2, 20 * MIB) + b"\x00" * (20 * MIB)
    probes.append(_probe("snapshot-bstr-20mib-accepted-by-state-profile", wrapper_payload, "accept", "snapshot"))
    probes.append(_probe("snapshot-bstr-20mib-accepted-by-wrapper-profile", wrapper_payload, "accept", "wrapper"))
    probes.append(_probe("snapshot-input-64mib-plus-1-rejected", b"\x00" * (64 * MIB + 1), ("reject", "LimitExceeded", "cbor_input_bytes"), "snapshot"))

    # text anchor profile: 4 KiB input, depth 8, 32 values, 8 entries, 4 KiB payload.
    probes.append(_probe("anchor-depth-7-accepted", bytes.fromhex("81" * 7 + "00"), "accept", "text-anchor"))
    probes.append(_probe("anchor-depth-8-rejected", bytes.fromhex("81" * 8 + "00"), ("reject", "LimitExceeded", "cbor_nesting_depth"), "text-anchor"))
    probes.append(_probe("anchor-array-8-accepted", arr(8), "accept", "text-anchor"))
    probes.append(_probe("anchor-array-9-rejected", arr(9), ("reject", "LimitExceeded", "cbor_array_entries"), "text-anchor"))
    # Eight children: 1 + 8 + sum(children) values. Thirty-two values is the limit; the
    # 32-byte input is not tracked, the 33-byte input is.
    eight_children = lambda counts: expected_header(4, 8) + b"".join(expected_header(4, c) + b"\x00" * c for c in counts)
    probes.append(_probe("anchor-values-32-accepted", eight_children([3] * 7 + [2]), "accept", "text-anchor"))
    probes.append(_probe("anchor-values-33-rejected", eight_children([3] * 8), ("reject", "LimitExceeded", "cbor_total_values"), "text-anchor"))
    probes.append(_probe("anchor-input-4kib-accepted", expected_header(2, 4096 - 3) + b"\x00" * (4096 - 3), "accept", "text-anchor"))
    probes.append(_probe("anchor-input-4kib-plus-1-rejected", expected_header(2, 4096 - 2) + b"\x00" * (4096 - 2), ("reject", "LimitExceeded", "cbor_input_bytes"), "text-anchor"))
    return probes


def _encoder_probes() -> List[Tuple[str, Callable[[], str], Expectation]]:
    """Encoder thresholds: the same boundary values, checked on encode."""

    def encoded(value: Any) -> Callable[[], str]:
        return lambda: cbor.encode(value).hex()

    def rejected(value: Any) -> Callable[[], str]:
        def run() -> str:
            try:
                cbor.encode(value)
            except cbor.CborError as error:
                return error.kind
            return "encoded"
        return run

    probes: List[Tuple[str, Callable[[], str], Expectation]] = [
        ("encode-uint-2^64-1", encoded((1 << 64) - 1), "1bffffffffffffffff"),
        ("encode-uint-2^64", rejected(1 << 64), "IntegerOutOfRange"),
        ("encode-negint--2^64", encoded(-(1 << 64)), "3bffffffffffffffff"),
        ("encode-negint--2^64-1", rejected(-(1 << 64) - 1), "IntegerOutOfRange"),
        ("encode-uint-4294967296", encoded(4294967296), "1b0000000100000000"),
        ("encode-uint-65535", encoded(65535), "19ffff"),
        ("encode-uint-65536", encoded(65536), "1a00010000"),
        ("encode-uint-255", encoded(255), "18ff"),
        ("encode-uint-256", encoded(256), "190100"),
        ("encode-uint-24", encoded(24), "1818"),
        ("encode-uint-23", encoded(23), "17"),
        ("encode-map-sorts-keys", encoded(CborMap([("b", 1), ("a", 2)])), "a2616102616201"),
        ("encode-map-duplicate-keys", rejected(CborMap([(1, 0), (1, 1)])), "DuplicateOrUnorderedMapKey"),
        ("encode-lone-surrogate-text", rejected("\ud800"), "InvalidUtf8"),
    ]

    def uvarint_roundtrip(value: int) -> Callable[[], str]:
        def run() -> str:
            raw = cbor.encode_uvarint(value)
            decoded, next_offset = cbor.decode_uvarint(raw, 0)
            if decoded != value or next_offset != len(raw):
                return f"mismatch:{decoded}@{next_offset}"
            return raw.hex()
        return run

    def uvarint_encode_rejected(value: Any) -> Callable[[], str]:
        def run() -> str:
            try:
                cbor.encode_uvarint(value)
            except cbor.CborError as error:
                return error.kind
            return "encoded"
        return run

    def uvarint_decode_rejected(hex_bytes: str, max_value: int = cbor.U64_MAX) -> Callable[[], str]:
        def run() -> str:
            try:
                cbor.decode_uvarint(bytes.fromhex(hex_bytes), 0, max_value)
            except cbor.CborError as error:
                return error.kind
            return "decoded"
        return run

    def uvarint_stream_check() -> str:
        stream = cbor.encode_uvarint(300) + cbor.encode_uvarint(0) + b"\xaa"
        first, offset = cbor.decode_uvarint(stream, 0)
        second, offset = cbor.decode_uvarint(stream, offset)
        return f"{first},{second},{offset},{stream[offset:].hex()}"

    probes.extend(
        [
            ("uvarint-roundtrip-0", uvarint_roundtrip(0), "00"),
            ("uvarint-roundtrip-1", uvarint_roundtrip(1), "01"),
            ("uvarint-roundtrip-127", uvarint_roundtrip(127), "7f"),
            ("uvarint-roundtrip-128", uvarint_roundtrip(128), "8001"),
            ("uvarint-roundtrip-16383", uvarint_roundtrip(16383), "ff7f"),
            ("uvarint-roundtrip-16384", uvarint_roundtrip(16384), "808001"),
            ("uvarint-roundtrip-u32-max", uvarint_roundtrip((1 << 32) - 1), "ffffffff0f"),
            ("uvarint-roundtrip-u32-max-plus-1", uvarint_roundtrip(1 << 32), "8080808010"),
            ("uvarint-roundtrip-u64-max", uvarint_roundtrip((1 << 64) - 1), "ffffffffffffffffff01"),
            ("uvarint-stream-offset", uvarint_stream_check, "300,0,3,aa"),
            ("uvarint-reject-non-shortest-zero-2b", uvarint_decode_rejected("8000"), "NonShortestInteger"),
            ("uvarint-reject-non-shortest-one-2b", uvarint_decode_rejected("8100"), "NonShortestInteger"),
            ("uvarint-reject-non-shortest-3b", uvarint_decode_rejected("808000"), "NonShortestInteger"),
            ("uvarint-reject-non-shortest-10b", uvarint_decode_rejected("80808080808080808000"), "NonShortestInteger"),
            ("uvarint-encode-reject-negative", uvarint_encode_rejected(-1), "IntegerOutOfRange"),
            ("uvarint-encode-reject-2^64", uvarint_encode_rejected(1 << 64), "IntegerOutOfRange"),
            ("uvarint-decode-reject-10th-byte-02", uvarint_decode_rejected("80808080808080808002"), "IntegerOutOfRange"),
            ("uvarint-decode-reject-10th-byte-81", uvarint_decode_rejected("80808080808080808081"), "IntegerOutOfRange"),
            ("uvarint-decode-u32-reject-overflow", uvarint_decode_rejected("8080808010", (1 << 32) - 1), "IntegerOutOfRange"),
            ("uvarint-decode-reject-empty", uvarint_decode_rejected(""), "UnexpectedEof"),
            ("uvarint-decode-reject-truncated-1b", uvarint_decode_rejected("80"), "UnexpectedEof"),
            ("uvarint-decode-reject-truncated-9b", uvarint_decode_rejected("ffffffffffffffffff"), "UnexpectedEof"),
        ]
    )
    return probes


def run_probe(raw: bytes, limits_name: str, expectation: Expectation) -> Tuple[bool, str]:
    """Return (passed, observed) for one decode probe."""

    limits = _limits_for(limits_name)
    try:
        cbor.decode(raw, limits)
        observed = "accept"
    except cbor.CborError as error:
        observed = f"{error.kind}:{error.detail}"
        if expectation == "accept":
            return False, observed
        _, kind, fragment = expectation
        if error.kind != kind:
            return False, observed
        if fragment is not None and fragment not in error.detail:
            return False, observed
        return True, observed
    if expectation == "accept":
        return True, observed
    return False, observed


def decode_probes() -> List[Tuple[str, bytes, Expectation, str]]:
    """Every generated and written decode probe, with its profile name."""

    probes: List[Tuple[str, bytes, Expectation, str]] = []
    probes.extend(_shortest_form_probes())
    probes.extend(_key_order_probes())
    probes.extend(_depth_probes())
    probes.extend(_limit_boundary_probes())
    return probes


def encoder_probes() -> List[Tuple[str, Callable[[], str], Expectation]]:
    return _encoder_probes()


RULE_PROBES: List[Tuple[str, str, str]] = [
    # Each deterministic-encoding rule, separately, from the rule text.
    ("accept-canonical-map", "a2" + "6161" + "01" + "6162" + "02", "accept"),
    ("accept-bytewise-key-order", "a2" + "6162" + "01" + "626161" + "02", "accept"),
    ("reject-unordered-map-keys", "a2" + "626161" + "02" + "6162" + "01", "DuplicateOrUnorderedMapKey"),
    ("reject-duplicate-map-key", "a2" + "01" + "00" + "01" + "00", "DuplicateOrUnorderedMapKey"),
    ("reject-non-shortest-uint8", "1801", "NonShortestInteger"),
    ("reject-non-shortest-uint16", "190001", "NonShortestInteger"),
    ("reject-non-shortest-uint32", "1a00000001", "NonShortestInteger"),
    ("reject-non-shortest-uint64", "1b0000000000000001", "NonShortestInteger"),
    ("reject-non-shortest-text-length", "780161", "NonShortestInteger"),
    ("reject-non-shortest-array-length", "980100", "NonShortestInteger"),
    ("reject-indefinite-array", "9f01ff", "IndefiniteLength"),
    ("reject-indefinite-map", "bf01ff", "IndefiniteLength"),
    ("reject-indefinite-bytes", "5f4101ff", "IndefiniteLength"),
    ("reject-indefinite-text", "7f6161ff", "IndefiniteLength"),
    ("reject-tag", "c001", "UnsupportedMajorType"),
    ("reject-float16", "f90000", "UnsupportedSimpleValue"),
    ("reject-float32", "fa00000000", "UnsupportedSimpleValue"),
    ("reject-float64", "fb0000000000000000", "UnsupportedSimpleValue"),
    ("reject-undefined", "f7", "UnsupportedSimpleValue"),
    ("reject-simple-value-16", "f0", "UnsupportedSimpleValue"),
    ("reject-simple-value-one-byte", "f820", "UnsupportedSimpleValue"),
    ("reject-break-marker", "ff", "UnsupportedSimpleValue"),
    ("reject-invalid-utf8-text", "61ff", "InvalidUtf8"),
    ("reject-trailing-bytes", "0000", "TrailingBytes"),
    ("reject-truncated-array", "8201", "UnexpectedEof"),
    ("reject-oversized-byte-string-length", "5bffffffffffffffff", "LimitExceeded"),
    ("accept-nesting-at-limit", "81" * 63 + "00", "accept"),
    ("reject-nesting-over-limit", "81" * 64 + "00", "LimitExceeded"),
]
