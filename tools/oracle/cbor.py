"""Strict deterministic CBOR for the independent ArcaNine oracle.

Standard library only. The decoder and encoder re-derive the canonical profile
from its written rules: definite lengths only, shortest-form integer and length
arguments, no tags, the simple values false, true, and null only (floats are
therefore rejected), UTF-8 text strings, map keys strictly ascending by their
encoded bytes, and the bounded decode limits of the contract. The error names
are the typed classes of the contract's codec (CborError.kind). This module
never imports or calls runtime or connector code.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Iterable, List, Optional, Tuple

MIB = 1024 * 1024
U64_MAX = (1 << 64) - 1


class CborError(Exception):
    """A typed strict-decode or canonical-encode failure.

    `kind` is one of the contract codec error classes: UnexpectedEof,
    TrailingBytes, UnsupportedMajorType, UnsupportedSimpleValue,
    IndefiniteLength, NonShortestInteger, DuplicateOrUnorderedMapKey,
    IntegerOutOfRange, InvalidUtf8, InvalidShape, or LimitExceeded.
    """

    def __init__(self, kind: str, detail: str = "") -> None:
        message = kind if not detail else f"{kind}: {detail}"
        super().__init__(message)
        self.kind = kind
        self.detail = detail


# Error classes that name a violation of the deterministic encoding rules of a
# well-formed CBOR item. Everything else is structurally malformed input.
CANONICAL_VIOLATIONS = frozenset(
    {"NonShortestInteger", "IndefiniteLength", "DuplicateOrUnorderedMapKey"}
)


@dataclass(frozen=True)
class Limits:
    """Decode limits; field names mirror the contract codec's DecodeLimits."""

    max_input_bytes: int
    max_depth: int
    max_total_values: int
    max_array_entries: int
    max_map_entries: int
    max_byte_string_bytes: int
    max_text_string_bytes: int
    max_total_payload_bytes: int


def snapshot_limits(max_input_bytes: int = 64 * MIB) -> Limits:
    """SPEC-002 section 15 / ADR-0025 canonical state: byte strings up to the input limit, text strings 16 MiB."""

    bound = min(max_input_bytes, 64 * MIB)
    return Limits(
        max_input_bytes=bound,
        max_depth=64,
        max_total_values=1_048_576,
        max_array_entries=262_144,
        max_map_entries=65_536,
        max_byte_string_bytes=bound,
        max_text_string_bytes=16 * MIB,
        max_total_payload_bytes=bound,
    )


def snapshot_wrapper_limits(max_input_bytes: int = 64 * MIB) -> Limits:
    """SPEC-002 section 15 / ADR-0025 snapshot wrapper: shares snapshot_limits."""

    return snapshot_limits(max_input_bytes)


def text_anchor_limits() -> Limits:
    """SPEC-002 section 15 text anchor profile: 4 KiB, depth 8, 32 values, 8 entries."""

    return Limits(
        max_input_bytes=4 * 1024,
        max_depth=8,
        max_total_values=32,
        max_array_entries=8,
        max_map_entries=8,
        max_byte_string_bytes=4 * 1024,
        max_text_string_bytes=4 * 1024,
        max_total_payload_bytes=4 * 1024,
    )


def tighten_with(limits: Limits, ceiling: Limits) -> Limits:
    """Field-wise minimum, as DecodeLimits::tighten_with."""

    return Limits(**{name: min(getattr(limits, name), getattr(ceiling, name)) for name in limits.__dataclass_fields__})


def change_limits(max_input_bytes: int) -> Limits:
    bound = min(max_input_bytes, MIB)
    return Limits(
        max_input_bytes=bound,
        max_depth=64,
        max_total_values=131_072,
        max_array_entries=16_384,
        max_map_entries=16_384,
        max_byte_string_bytes=bound,
        max_text_string_bytes=bound,
        max_total_payload_bytes=bound,
    )


def frame_limits(max_input_bytes: int) -> Limits:
    return Limits(
        max_input_bytes=max_input_bytes,
        max_depth=64,
        max_total_values=131_072,
        max_array_entries=16_384,
        max_map_entries=16_384,
        max_byte_string_bytes=max_input_bytes,
        max_text_string_bytes=max_input_bytes,
        max_total_payload_bytes=max_input_bytes,
    )


class CborMap:
    """A decoded CBOR map that keeps wire order, so canonicality can be checked.

    Keys are compared by their canonical encoding, never by Python equality,
    so the integer 1 and the boolean true are distinct keys.
    """

    __slots__ = ("items",)

    def __init__(self, items: Iterable[Tuple[Any, Any]] = ()) -> None:
        self.items: List[Tuple[Any, Any]] = list(items)

    def __len__(self) -> int:
        return len(self.items)

    def keys(self) -> List[Any]:
        return [key for key, _ in self.items]

    def find(self, key: Any) -> Optional[int]:
        """Return the index of `key`, or None when absent."""
        wanted = encode(key)
        for index, (candidate, _) in enumerate(self.items):
            if encode(candidate) == wanted:
                return index
        return None

    def get(self, key: Any, default: Any = None) -> Any:
        index = self.find(key)
        return default if index is None else self.items[index][1]

    def set(self, key: Any, value: Any) -> None:
        index = self.find(key)
        if index is None:
            raise KeyError(key)
        self.items[index] = (self.items[index][0], value)

    def remove(self, key: Any) -> None:
        index = self.find(key)
        if index is None:
            raise KeyError(key)
        del self.items[index]


class _Decoder:
    def __init__(self, data: bytes, limits: Limits) -> None:
        self.data = data
        self.offset = 0
        self.limits = limits
        self.values = 1
        self.payload_bytes = 0
        # Mirrors collab-codec decode_with_limits: value and payload accounting is
        # elided when the limit is at least the input length, so the rejection
        # class is the one the Rust decoder reports for the same input.
        self.track_values = limits.max_total_values == 0 or limits.max_total_values < len(data)
        self.track_payload = limits.max_total_payload_bytes < len(data)

    def take_u8(self) -> int:
        if self.offset >= len(self.data):
            raise CborError("UnexpectedEof")
        value = self.data[self.offset]
        self.offset += 1
        return value

    def take(self, length: int) -> bytes:
        end = self.offset + length
        if end > len(self.data):
            raise CborError("UnexpectedEof")
        chunk = self.data[self.offset : end]
        self.offset = end
        return chunk

    def check_limit(self, limit: str, actual: int, maximum: int) -> None:
        if actual > maximum:
            raise CborError("LimitExceeded", f"{limit}: actual {actual}, maximum {maximum}")

    def read_argument(self, additional: int) -> int:
        if additional <= 23:
            return additional
        if additional == 24:
            value = self.take_u8()
            if value < 24:
                raise CborError("NonShortestInteger")
            return value
        if additional == 25:
            value = int.from_bytes(self.take(2), "big")
            if value <= 0xFF:
                raise CborError("NonShortestInteger")
            return value
        if additional == 26:
            value = int.from_bytes(self.take(4), "big")
            if value <= 0xFFFF:
                raise CborError("NonShortestInteger")
            return value
        if additional == 27:
            value = int.from_bytes(self.take(8), "big")
            if value <= 0xFFFFFFFF:
                raise CborError("NonShortestInteger")
            return value
        if additional == 31:
            raise CborError("IndefiniteLength")
        raise CborError("UnsupportedSimpleValue", str(additional))

    def read_limited_length(self, additional: int, limit: str, maximum: int) -> int:
        value = self.read_argument(additional)
        if value > maximum:
            raise CborError("LimitExceeded", f"{limit}: actual {value}, maximum {maximum}")
        return value

    def reserve_values(self, additional: int) -> None:
        if not self.track_values:
            return
        actual = self.values + additional
        self.check_limit("cbor_total_values", actual, self.limits.max_total_values)
        self.values = actual

    def account_payload(self, length: int) -> None:
        if not self.track_payload:
            return
        actual = self.payload_bytes + length
        self.check_limit("cbor_total_payload_bytes", actual, self.limits.max_total_payload_bytes)
        self.payload_bytes = actual

    def value(self, depth: int) -> Any:
        limits = self.limits
        initial = self.take_u8()
        major = initial >> 5
        additional = initial & 0x1F
        if major == 0:
            return self.read_argument(additional)
        if major == 1:
            return -1 - self.read_argument(additional)
        if major == 2:
            length = self.read_limited_length(
                additional, "cbor_byte_string_bytes", limits.max_byte_string_bytes
            )
            self.account_payload(length)
            return bytes(self.take(length))
        if major == 3:
            length = self.read_limited_length(
                additional, "cbor_text_string_bytes", limits.max_text_string_bytes
            )
            self.account_payload(length)
            raw = self.take(length)
            try:
                return raw.decode("utf-8", "strict")
            except UnicodeDecodeError as error:
                raise CborError("InvalidUtf8", str(error)) from None
        if major == 4:
            count = self.read_limited_length(
                additional, "cbor_array_entries", limits.max_array_entries
            )
            self.reserve_values(count)
            if count > len(self.data) - self.offset:
                raise CborError("UnexpectedEof")
            if count != 0:
                self.check_limit("cbor_nesting_depth", depth + 1, limits.max_depth)
            return [self.value(depth + 1) for _ in range(count)]
        if major == 5:
            count = self.read_limited_length(
                additional, "cbor_map_entries", limits.max_map_entries
            )
            minimum_values = count * 2
            self.reserve_values(minimum_values)
            if minimum_values > len(self.data) - self.offset:
                raise CborError("UnexpectedEof")
            if count != 0:
                self.check_limit("cbor_nesting_depth", depth + 1, limits.max_depth)
            items: List[Tuple[Any, Any]] = []
            previous: Optional[Tuple[int, int]] = None
            for _ in range(count):
                key_start = self.offset
                key = self.value(depth + 1)
                key_end = self.offset
                if previous is not None:
                    earlier = self.data[previous[0] : previous[1]]
                    later = self.data[key_start:key_end]
                    if not earlier < later:
                        raise CborError("DuplicateOrUnorderedMapKey")
                previous = (key_start, key_end)
                items.append((key, self.value(depth + 1)))
            return CborMap(items)
        if major == 6:
            raise CborError("UnsupportedMajorType", "6 (tag)")
        if additional == 20:
            return False
        if additional == 21:
            return True
        if additional == 22:
            return None
        raise CborError("UnsupportedSimpleValue", str(additional))


def decode(data: bytes, limits: Limits) -> Any:
    """Strictly decode exactly one CBOR item under `limits`.

    Raises CborError with the contract codec class for every failure. No other
    exception type escapes for any input.
    """

    if len(data) > limits.max_input_bytes:
        raise CborError(
            "LimitExceeded",
            f"cbor_input_bytes: actual {len(data)}, maximum {limits.max_input_bytes}",
        )
    if limits.max_total_values == 0:
        raise CborError("LimitExceeded", "cbor_total_values: actual 1, maximum 0")
    decoder = _Decoder(bytes(data), limits)
    decoder.check_limit("cbor_nesting_depth", 1, limits.max_depth)
    value = decoder.value(1)
    if decoder.offset != len(data):
        raise CborError("TrailingBytes")
    return value


def _unsigned_header(major: int, value: int, out: bytearray) -> None:
    base = major << 5
    if value <= 23:
        out.append(base | value)
    elif value <= 0xFF:
        out.append(base | 24)
        out.append(value)
    elif value <= 0xFFFF:
        out.append(base | 25)
        out += value.to_bytes(2, "big")
    elif value <= 0xFFFFFFFF:
        out.append(base | 26)
        out += value.to_bytes(4, "big")
    else:
        out.append(base | 27)
        out += value.to_bytes(8, "big")


def _encode_into(value: Any, out: bytearray) -> None:
    if value is None:
        out.append(0xF6)
    elif value is True:
        out.append(0xF5)
    elif value is False:
        out.append(0xF4)
    elif isinstance(value, int):
        if value >= 0:
            if value > U64_MAX:
                raise CborError("IntegerOutOfRange")
            _unsigned_header(0, value, out)
        else:
            magnitude = -value - 1
            if magnitude > U64_MAX:
                raise CborError("IntegerOutOfRange")
            _unsigned_header(1, magnitude, out)
    elif isinstance(value, (bytes, bytearray)):
        _unsigned_header(2, len(value), out)
        out += value
    elif isinstance(value, str):
        try:
            encoded = value.encode("utf-8", "strict")
        except UnicodeEncodeError:
            raise CborError("InvalidUtf8", "text is not encodable as UTF-8") from None
        _unsigned_header(3, len(encoded), out)
        out += encoded
    elif isinstance(value, list):
        _unsigned_header(4, len(value), out)
        for item in value:
            _encode_into(item, out)
    elif isinstance(value, CborMap):
        keyed = []
        for key, item in value.items:
            keyed.append((encode(key), key, item))
        keyed.sort(key=lambda entry: entry[0])
        for earlier, later in zip(keyed, keyed[1:]):
            if earlier[0] == later[0]:
                raise CborError("DuplicateOrUnorderedMapKey")
        _unsigned_header(5, len(keyed), out)
        for _, key, item in keyed:
            _encode_into(key, out)
            _encode_into(item, out)
    else:
        raise CborError("InvalidShape", f"unsupported python type {type(value).__name__}")


def encode(value: Any) -> bytes:
    """Encode `value` in the canonical profile. Maps are sorted by encoded key."""

    out = bytearray()
    _encode_into(value, out)
    return bytes(out)


def encode_uvarint(value: int) -> bytes:
    """Encode a non-negative 64-bit integer as a canonical shortest-form uvarint (ADR-0025)."""

    if isinstance(value, bool) or not isinstance(value, int):
        raise CborError("InvalidShape", f"unsupported python type {type(value).__name__}")
    if value < 0 or value > U64_MAX:
        raise CborError("IntegerOutOfRange")
    out = bytearray()
    remaining = value
    while remaining >= 0x80:
        out.append((remaining & 0x7F) | 0x80)
        remaining >>= 7
    out.append(remaining)
    return bytes(out)


def decode_uvarint(data: bytes, offset: int = 0, max_value: int = U64_MAX) -> Tuple[int, int]:
    """Decode one canonical shortest-form uvarint starting at `offset` (ADR-0025).

    Returns `(value, next_offset)`. Raises CborError with UnexpectedEof,
    NonShortestInteger, or IntegerOutOfRange on any invalid input.
    """

    cursor = offset
    acc = 0
    for index in range(10):
        if cursor >= len(data):
            raise CborError("UnexpectedEof")
        byte = data[cursor]
        cursor += 1
        if (byte & 0x80) == 0:
            if byte == 0 and index > 0:
                raise CborError("NonShortestInteger")
            if index == 9 and byte > 0x01:
                raise CborError("IntegerOutOfRange")
            value = acc | (byte << (index * 7))
            if value > max_value:
                raise CborError("IntegerOutOfRange")
            return value, cursor
        if index == 9:
            raise CborError("IntegerOutOfRange")
        acc |= (byte & 0x7F) << (index * 7)
    raise AssertionError("unreachable")
