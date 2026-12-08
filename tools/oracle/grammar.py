"""Closed-world structural validation for the single current contract.

Each validator follows one rule of schemas/wire-protocol.cddl (ADR-0021: change
body 2, canonical state 4, snapshot blob 4, sync protocol frame 4, text anchor
1). Validators run on values produced by cbor.decode and raise Reject with one
of the rejection layers used by the contract vectors:

  canonical  the bytes violate a deterministic-encoding rule (raised by cbor)
  malformed  the bytes are not one complete CBOR item (raised by cbor)
  version    a well-formed artifact declares an unsupported version
  schema     the structure does not match the grammar (types, tags, keys)
  semantic   the grammar matches but a value rule fails (UTF-8, numeric
             bounds, dependency order, cross-references inside one snapshot)

Numeric bounds and version lists are read from schemas/contract-versions.json.
Rules that need the runtime's causal graph, RText order, or the placement
reducer are not decided here; the family verifiers report them as deferred.
"""

from __future__ import annotations

import re
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from .cbor import (
    CborError,
    CborMap,
    decode,
    decode_uvarint,
    encode,
    encode_uvarint,
    snapshot_limits,
    snapshot_wrapper_limits,
    text_anchor_limits,
)
from . import official as _official
from . import reducer as _reducer
from .domains import Domains, load_contract

# Numeric bounds are read from the contract registry rather than restated here.
# uint16 is the CDDL rule `uint16 = 0..65535`, which the registry does not list.
_CONTRACT = load_contract()
_DOMAINS = Domains(_CONTRACT)
_NUMERIC = _CONTRACT["artifacts"]["change-body"]["versions"]["2"]["numeric_constraints"]
I64_MIN = int(_NUMERIC["signed-i64"]["minimum"])
I64_MAX = int(_NUMERIC["signed-i64"]["maximum"])
U32_MAX = int(_NUMERIC["unsigned-u32"]["maximum"])
U64_MAX = int(_NUMERIC["positive-u64"]["maximum"])
U16_MAX = 65_535

# Operations 96 and 112 to 115 are removed without a reader (ADR-0022 decision 1): their tags are
# unknown tags, so a change that carries one is a schema error. Operation 132 (scope-policy-set)
# is added by ADR-0027.
OPERATION_TAGS = (0, 32, 33, 34, 35, 36, 80, 81, 82, 128, 129, 130, 131, 132)
FRAME_TAGS = {
    1: "client-hello",
    2: "server-hello",
    3: "version-summary",
    4: "catch-up-batch",
    5: "change-batch",
    6: "snapshot-start",
    7: "snapshot-chunk",
    8: "ack",
    9: "nack",
    10: "presence-update",
    11: "ping",
    12: "pong",
    13: "close",
    14: "client-open",
    15: "server-open",
    16: "command-request",
    17: "command-response",
    18: "read-request",
    19: "read-response",
    20: "patch-push",
    21: "seal-request",
    22: "lineage-request",
    23: "scope-lineage",
    24: "plan-reapply-request",
    25: "plan-reapply-response",
    26: "conditional-change-batch",
    27: "feed-subscribe",
    28: "feed-batch",
    29: "feed-cursor-expired",
    30: "feed-unsubscribe",
    31: "read-stream-start",
    32: "read-stream-chunk",
    33: "bulk-command-start",
    34: "bulk-command-chunk",
    35: "bulk-command-commit",
    36: "change-group-start",
    37: "change-group-chunk",
    38: "change-group-commit",
    39: "checkpoint-request",
    40: "checkpoint-response",
    41: "seal-from-checkpoint-request",
    42: "undo-mark-response",
    43: "successor-id-map-request",
    44: "successor-id-map-response",
    45: "multi-feed-subscribe",
    46: "multi-feed-batch",
    47: "multi-feed-cursor-expired",
    48: "multi-feed-unsubscribe",
}
FRAME_ENVELOPE_KEYS = (
    "checksum",
    "document_id",
    "frame_type",
    "payload",
    "protocol_version",
    "request_id",
    "scope_id",
    "session_id",
)
CHANGE_METADATA_KEYS = (0, 1, 2, 3, 4, 5, 255)


class Reject(Exception):
    """A rejection with the layer and error names the contract vectors use."""

    def __init__(
        self,
        layer: str,
        error: Optional[str] = None,
        detail: str = "",
        invariant: Optional[str] = None,
    ) -> None:
        text = f"{layer}"
        if error:
            text += f"/{error}"
        if detail:
            text += f": {detail}"
        super().__init__(text)
        self.layer = layer
        self.error = error
        self.detail = detail
        self.invariant = invariant


def schema(detail: str) -> Reject:
    return Reject("schema", None, detail)


def semantic(error: str, detail: str = "") -> Reject:
    return Reject("semantic", error, detail)


def is_uint(value: Any) -> bool:
    return type(value) is int and value >= 0


def is_int(value: Any) -> bool:
    return type(value) is int


def is_bool(value: Any) -> bool:
    return type(value) is bool


def _bytes_of(value: Any, length: int, what: str) -> None:
    if not isinstance(value, bytes) or len(value) != length:
        raise schema(f"{what} must be a {length}-byte string")


def id16(value: Any, what: str = "id16") -> None:
    _bytes_of(value, 16, what)


def id32(value: Any, what: str = "id32") -> None:
    _bytes_of(value, 32, what)


def expect_array(value: Any, length: Optional[int], what: str) -> List[Any]:
    if not isinstance(value, list):
        raise schema(f"{what} must be an array")
    if length is not None and len(value) != length:
        raise schema(f"{what} must have {length} elements, found {len(value)}")
    return value


def expect_min_array(value: Any, minimum: int, what: str) -> List[Any]:
    if not isinstance(value, list) or len(value) < minimum:
        raise schema(f"{what} must be an array of at least {minimum} elements")
    return value


def expect_map(value: Any, keys: Sequence[str], what: str) -> CborMap:
    """Exact-key closed map: every key present, none extra."""

    if not isinstance(value, CborMap):
        raise schema(f"{what} must be a map")
    present = sorted(key for key in value.keys() if isinstance(key, str))
    if len(present) != len(value.keys()) or present != sorted(keys):
        raise schema(f"{what} must have exactly the keys {sorted(keys)}, found {present}")
    return value


def expect_text(value: Any, what: str) -> str:
    if not isinstance(value, str):
        raise schema(f"{what} must be a text string")
    return value


def expect_bytes(value: Any, what: str) -> bytes:
    if not isinstance(value, bytes):
        raise schema(f"{what} must be a byte string")
    return value


def expect_uint(value: Any, what: str) -> int:
    if not is_uint(value):
        raise schema(f"{what} must be an unsigned integer")
    return value


def expect_bool(value: Any, what: str) -> bool:
    if not is_bool(value):
        raise schema(f"{what} must be a boolean")
    return value


def expect_literal(value: Any, literal: Any, what: str) -> None:
    if type(value) is not type(literal) or value != literal:
        raise schema(f"{what} must be {literal!r}")


def check_range(value: int, minimum: int, maximum: int, what: str, error: str = "Codec") -> None:
    """Numeric bounds are a semantic rule (cddl-cat cannot enforce them)."""

    if not minimum <= value <= maximum:
        raise semantic(error, f"{what} {value} outside {minimum}..{maximum}")


def check_u32(value: Any, what: str) -> int:
    value = expect_uint(value, what)
    check_range(value, 0, U32_MAX, what)
    return value


def check_i64(value: Any, what: str) -> int:
    if not is_int(value):
        raise schema(f"{what} must be an integer")
    check_range(value, I64_MIN, I64_MAX, what)
    return value


def check_uint16(value: Any, what: str) -> int:
    value = expect_uint(value, what)
    check_range(value, 0, U16_MAX, what)
    return value


# ---------------------------------------------------------------------------
# Shared rules (CDDL: text-anchor, atom refs, operation ids, placements)


def check_canonical_value(value: Any, what: str) -> None:
    """canonical-value: null, bool, int, bstr, tstr, array, or map (no floats)."""

    if value is None or type(value) in (bool, int, bytes, str):
        return
    if isinstance(value, list):
        for index, item in enumerate(value):
            check_canonical_value(item, f"{what}[{index}]")
        return
    if isinstance(value, CborMap):
        for key, item in value.items:
            check_canonical_value(key, f"{what} key")
            check_canonical_value(item, f"{what}.value")
        return
    raise schema(f"{what} is not a canonical value")


def check_atom_ref(value: Any, what: str) -> None:
    # atom-ref = [0] / [1] / [2, atom-id]
    expect_min_array(value, 1, what)
    tag = value[0]
    # type(tag) is int rejects booleans, which Python would otherwise equal to 0 and 1.
    if type(tag) is int and tag in (0, 1):
        expect_array(value, 1, what)
        return
    if type(tag) is int and tag == 2:
        expect_array(value, 2, what)
        check_atom_id(value[1], f"{what}.atom-id")
        return
    raise schema(f"{what} has unknown atom-ref tag {tag!r}")


def check_operation_id(value: Any, what: str) -> None:
    # operation-id = [actor-id, actor-sequence, operation-index]
    items = expect_array(value, 3, what)
    id16(items[0], f"{what}.actor-id")
    check_actor_sequence(items[1], f"{what}.actor-sequence")
    check_u32(items[2], f"{what}.operation-index")


def check_actor_sequence(value: Any, what: str) -> None:
    value = expect_uint(value, what)
    check_range(value, int(_NUMERIC["positive-u64"]["minimum"]), U64_MAX, what)


def check_atom_id(value: Any, what: str) -> None:
    # atom-id = [operation-id, scalar-offset: u32]
    items = expect_array(value, 2, what)
    check_operation_id(items[0], f"{what}.operation-id")
    check_u32(items[1], f"{what}.scalar-offset")


def check_anchor_association(value: Any, what: str) -> None:
    if type(value) is not int or value not in (0, 1):
        raise schema(f"{what} must be 0 or 1")


def check_nullable_association(value: Any, what: str) -> None:
    if value is None:
        return
    check_anchor_association(value, what)


def check_text_anchor(value: Any, what: str) -> None:
    # text-anchor = [text-id, left: atom-ref, right: atom-ref, association]
    items = expect_array(value, 4, what)
    id16(items[0], f"{what}.text-id")
    check_atom_ref(items[1], f"{what}.left")
    check_atom_ref(items[2], f"{what}.right")
    check_anchor_association(items[3], f"{what}.association")


def check_text_range(value: Any, what: str) -> None:
    items = expect_array(value, 2, what)
    check_text_anchor(items[0], f"{what}.start")
    check_text_anchor(items[1], f"{what}.end")


def check_metadata_value(value: Any, what: str) -> None:
    # metadata-value = tstr / bstr
    if not isinstance(value, (str, bytes)):
        raise schema(f"{what} must be a text or byte string")


def check_mark_value(value: Any, what: str) -> None:
    # mark-value = [0] / [1, canonical-value]
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is int and tag == 0:
        expect_array(value, 1, what)
        return
    if type(tag) is int and tag == 1:
        expect_array(value, 2, what)
        check_canonical_value(items[1], f"{what}.value")
        return
    raise schema(f"{what} has unknown mark-value tag")


def check_block_ref(value: Any, what: str) -> None:
    # block-ref = [0] / [1] / [2, component-id]
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is int and tag in (0, 1):
        expect_array(value, 1, what)
        return
    if type(tag) is int and tag == 2:
        expect_array(value, 2, what)
        id16(items[1], f"{what}.component-id")
        return
    raise schema(f"{what} has unknown block-ref tag")


def check_placement_target(value: Any, what: str) -> None:
    # placement-target = [0] / [1, parent: component-id, slot: tstr]
    items = expect_min_array(value, 1, what)
    if type(items[0]) is int and items[0] == 0:
        expect_array(value, 1, what)
        return
    if type(items[0]) is int and items[0] == 1:
        expect_array(value, 3, what)
        id16(items[1], f"{what}.parent")
        expect_text(items[2], f"{what}.slot")
        return
    raise schema(f"{what} has unknown placement-target tag")


def check_placement_action(value: Any, what: str) -> None:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is not int:
        raise schema(f"{what} tag must be an integer")
    if tag in (0, 1, 4):
        expect_array(value, 4, what)
        check_placement_target(items[1], f"{what}.target")
        check_block_ref(items[2], f"{what}.before")
        check_block_ref(items[3], f"{what}.after")
        return
    if tag in (2, 3):
        expect_array(value, 1, what)
        return
    raise schema(f"{what} has unknown placement-action tag {tag}")


def check_comment_thread(value: Any, what: str) -> None:
    # snapshot-comment = [comment-id, anchor: text-range, status: [+ [operation-id, 0/1]],
    #   messages: [+ [operation-id, comment-message]], quoted-context: tstr/null,
    #   created-by: metadata-value] (ADR-0024 decision 5).
    items = expect_array(value, 6, what)
    id16(items[0], f"{what}.comment-id")
    check_text_range(items[1], f"{what}.anchor")
    status = expect_min_array(items[2], 1, f"{what}.status")
    for index, candidate in enumerate(status):
        pair = expect_array(candidate, 2, f"{what}.status[{index}]")
        check_operation_id(pair[0], f"{what}.status[{index}].operation-id")
        if type(pair[1]) is not int or pair[1] not in (0, 1):
            raise schema(f"{what}.status[{index}] must be 0 or 1")
    messages = expect_min_array(items[3], 1, f"{what}.messages")
    for index, entry in enumerate(messages):
        pair = expect_array(entry, 2, f"{what}.messages[{index}]")
        check_operation_id(pair[0], f"{what}.messages[{index}].operation-id")
        message = expect_array(pair[1], 2, f"{what}.messages[{index}].message")
        check_metadata_value(message[0], f"{what}.messages[{index}].author")
        expect_text(message[1], f"{what}.messages[{index}].body")
    if items[4] is not None:
        expect_text(items[4], f"{what}.quoted-context")
    check_metadata_value(items[5], f"{what}.created-by")


def check_comment_body(value: Any, what: str) -> None:
    # comment-body = [anchor: text-range, status: 0/1, message: comment-message,
    #   quoted-context: tstr/null, created-by: metadata-value]. Operation 80 carries no identity
    #   (ADR-0022 rule I1) and exactly one message (ADR-0024 rule K1): the CommentId is derived from
    #   the OperationId of the operation.
    items = expect_array(value, 5, what)
    check_text_range(items[0], f"{what}.anchor")
    if type(items[1]) is not int or items[1] not in (0, 1):
        raise schema(f"{what}.status must be 0 or 1")
    message = expect_array(items[2], 2, f"{what}.message")
    check_metadata_value(message[0], f"{what}.message.author")
    expect_text(message[1], f"{what}.message.body")
    if items[3] is not None:
        expect_text(items[3], f"{what}.quoted-context")
    check_metadata_value(items[4], f"{what}.created-by")


def check_atom_interval(value: Any, what: str, allow_zero: bool = False) -> None:
    # atom-interval = [run-id: operation-id, start-scalar: u32, scalar-count: 1..u32]
    # A zero count in a change body is decided by admission (InvalidRange), as in
    # collab-history validate_delete_intervals; snapshot deletions keep the bound.
    items = expect_array(value, 3, what)
    check_operation_id(items[0], f"{what}.run-id")
    check_u32(items[1], f"{what}.start-scalar")
    count = expect_uint(items[2], f"{what}.scalar-count")
    check_range(count, 0 if allow_zero else 1, U32_MAX, f"{what}.scalar-count")


def check_text_insert_run_payload(payload: Any, what: str) -> None:
    # [text-id, left-origin: atom-ref, right-origin: atom-ref, utf8: bstr]
    items = expect_array(payload, 4, what)
    id16(items[0], f"{what}.text-id")
    check_atom_ref(items[1], f"{what}.left-origin")
    check_atom_ref(items[2], f"{what}.right-origin")
    expect_bytes(items[3], f"{what}.utf8")


def check_utf8_bytes(value: bytes, what: str) -> None:
    try:
        value.decode("utf-8", "strict")
    except UnicodeDecodeError:
        raise semantic("InvalidUtf8", f"{what} is not valid UTF-8") from None


# ---------------------------------------------------------------------------
# change-body 2


def check_operation(value: Any, index: int) -> None:
    what = f"operations[{index}]"
    items = expect_array(value, 2, what)
    tag = items[0]
    if type(tag) is not int or tag not in OPERATION_TAGS:
        raise schema(f"{what} has unknown operation tag {tag!r}")
    payload = items[1]
    if tag == 0:
        expect_literal(payload, None, f"{what}.merge-barrier payload")
        return
    if tag == 32:
        check_text_insert_run_payload(payload, what)
        return
    if tag == 36:
        # root-text-create = [36, []] (ADR-0022 decision 2.3): an empty payload and no identity.
        expect_array(payload, 0, f"{what}.root-text-create payload")
        return
    if tag == 35:
        # text-insert-inline = [35, [text-id, left-origin, right-origin, inline-kind, value]]
        # (ADR-0024 decision 1).
        body = expect_array(payload, 5, what)
        id16(body[0], f"{what}.text-id")
        check_atom_ref(body[1], f"{what}.left-origin")
        check_atom_ref(body[2], f"{what}.right-origin")
        check_inline_kind(body[3], f"{what}.inline-kind")
        check_canonical_value(body[4], f"{what}.value")
        return
    if tag == 33:
        body = expect_array(payload, 2, what)
        id16(body[0], f"{what}.text-id")
        intervals = expect_min_array(body[1], 1, f"{what}.intervals")
        for position, interval in enumerate(intervals):
            check_atom_interval(interval, f"{what}.intervals[{position}]", allow_zero=True)
        return
    if tag == 34:
        body = expect_array(payload, 8, what)
        id16(body[0], f"{what}.text-id")
        check_text_anchor(body[1], f"{what}.start")
        check_text_anchor(body[2], f"{what}.end")
        expect_text(body[3], f"{what}.key")
        check_mark_value(body[4], f"{what}.value-or-clear")
        mode = body[5]
        if type(mode) is not int or mode not in (0, 1, 2):
            raise schema(f"{what}.boundary-mode must be 0, 1, or 2")
        check_nullable_association(body[6], f"{what}.explicit-start-association")
        check_nullable_association(body[7], f"{what}.explicit-end-association")
        return
    if tag == 80:
        check_comment_body(payload, f"{what}.comment")
        return
    if tag == 81:
        # comment-append-message = [81, [comment-id, comment-message]] (ADR-0024 decision 5).
        body = expect_array(payload, 2, what)
        id16(body[0], f"{what}.comment-id")
        message = expect_array(body[1], 2, f"{what}.message")
        check_metadata_value(message[0], f"{what}.message.author")
        expect_text(message[1], f"{what}.message.body")
        return
    if tag == 82:
        # comment-set-status = [82, [comment-id, comment-status]] (ADR-0024 decision 5).
        body = expect_array(payload, 2, what)
        id16(body[0], f"{what}.comment-id")
        if type(body[1]) is not int or body[1] not in (0, 1):
            raise schema(f"{what}.status must be 0 or 1")
        return
    if tag == 128:
        body = expect_array(payload, 2, what)
        id16(body[0], f"{what}.component-id")
        check_placement_action(body[1], f"{what}.placement-action")
        return
    if tag == 129:
        # component-create = [129, [pinned-definition-key, initial-fields, references]] (ADR-0022
        # decision 2). The payload carries no identity and no owned-resources element.
        body = expect_array(payload, 3, what)
        key = expect_array(body[0], 3, f"{what}.definition-key")
        expect_text(key[0], f"{what}.type-id")
        if not 1 <= len(key[0].encode("utf-8")) <= 128:
            raise schema(f"{what}.type-id must be 1 to 128 bytes")
        check_range(key[1], 1, 4294967295, f"{what}.component-schema-version")
        if not isinstance(key[2], (bytes, bytearray)) or len(key[2]) != 32:
            raise schema(f"{what}.definition-hash must be 32 bytes")
        _check_operation_name_map(body[1], f"{what}.initial-fields", check_canonical_value)
        _check_operation_name_map(body[2], f"{what}.references", _check_component_reference)
        return
    if tag == 130:
        # component-set-field = [130, [component-id, field, key: (tstr / null), value-or-clear]]
        body = expect_array(payload, 4, what)
        id16(body[0], f"{what}.component-id")
        _check_operation_field_name(body[1], f"{what}.field")
        if body[2] is not None:
            expect_text(body[2], f"{what}.key")
        check_mark_value(body[3], f"{what}.value-or-clear")
        return
    if tag == 131:
        # registry-append = [131, [definitions: [+ component-definition-v1]]]
        body = expect_array(payload, 1, what)
        definitions = body[0]
        if not isinstance(definitions, list):
            raise schema(f"{what}.definitions must be an array")
        if len(definitions) == 0:
            raise _structural("registry-append requires at least one definition")
        for position, definition in enumerate(definitions):
            if not isinstance(definition, CborMap):
                raise _structural("registry-append definitions must be maps")
            _check_component_definition_shape(definition, f"{what}.definitions[{position}]")
        return
    if tag == 132:
        # scope-policy-set = [132, scope-policy-v1] (ADR-0027).
        check_scope_policy(payload, f"{what}.scope-policy")
        return
    raise schema(f"{what} has unhandled tag {tag}")


def check_change_metadata(value: Any) -> None:
    metadata = value
    if not isinstance(metadata, CborMap):
        raise schema("change-metadata must be a map")
    for key, item in metadata.items:
        if type(key) is not int or key not in CHANGE_METADATA_KEYS:
            raise schema(f"change-metadata has unknown key {key!r}")
        if key in (0, 2, 3):
            check_metadata_value(item, f"change-metadata[{key}]")
        elif key in (1, 4):
            expect_text(item, f"change-metadata[{key}]")
        elif key == 5:
            check_i64(item, "change-metadata[5]")
        else:
            check_canonical_value(item, "change-metadata[255]")


def _check_change_dependencies(dependencies: List[Any]) -> None:
    for position, dependency in enumerate(dependencies):
        id32(dependency, f"dependencies[{position}]")
    for earlier, later in zip(dependencies, dependencies[1:]):
        if earlier == later:
            raise semantic("Structural", "duplicate dependency")
        if earlier > later:
            raise semantic("Structural", "dependencies are not strictly ascending")


# ---------------------------------------------------------------------------
# Mark catalog (ADR-0024 decision 3, rules M1 and M2; SPEC-005 sections 13 and 18)
#
# Admission of a mark is a property of the change alone. Every failure is InvalidRange, the class of
# the empty-key check that this replaces, and of the snapshot text decoder for an invalid mark field.

MAX_MARK_KEY_BYTES = 128
MAX_MARK_VALUE_BYTES = 16 * 1024
MARK_FLAG_KEYS = (
    "core.bold",
    "core.italic",
    "core.underline",
    "core.strikethrough",
    "core.code",
    "core.subscript",
    "core.superscript",
    "core.highlight",
    "core.kbd",
)
MARK_ASCII_KEY_BOUNDS = {
    "core.color": 64,
    "core.background-color": 64,
    "core.font-size": 32,
    "core.font-family": 256,
}
MARK_LINK_KEY = "core.link"
ACTIVE_MARK_KEYS = MARK_FLAG_KEYS + tuple(MARK_ASCII_KEY_BOUNDS) + (MARK_LINK_KEY,)
MARK_LINK_URL_MAX_BYTES = 2048
MARK_LINK_TARGET_MAX_BYTES = 64
# The two suggestion families are recognized and refused: ADR-0024 decision 6 is deferred beyond the first release.
SUGGESTION_KEY_PATTERN = re.compile(r"core\.suggestion:[0-9a-f]{32}")
SUGGESTION_FORMAT_KEY_PATTERN = re.compile(r"core\.suggestion-format:[0-9a-f]{32}")
# SPEC-005 section 18, normative: the limits of a text insertion and of a deletion.
MAX_INSERT_RUN_BYTES = 256 * 1024
MAX_DELETE_INTERVALS = 4096

# ADR-0024 decision 1 (rules I1 and I5): the closed set of inline kinds, the payload of the run of an
# inline atom, and the closed value schema of each kind: the key, the bounds in UTF-8 bytes, and
# whether the key is required. The identifier of a footnote is `ascii_token` (ADR-0023 decision 4).
INLINE_KINDS = ("core.mention", "core.date", "core.inline-equation", "core.footnote-reference")
INLINE_UTF8 = b"\xef\xbf\xbc"
INLINE_FIELDS = {
    "core.mention": (("ref", 1, 512, True), ("label", 0, 512, False)),
    "core.date": (("value", 1, 64, True),),
    "core.inline-equation": (("tex", 0, 16384, True),),
    "core.footnote-reference": (("identifier", 1, 64, True),),
}


def check_inline_kind(kind: Any, what: str) -> None:
    """The kind is text, and a member of the closed set of the CDDL rule inline-kind-id. The reference
    refuses an identifier outside it with the class of the text catalogs, InvalidRange."""

    expect_text(kind, what)
    if kind not in INLINE_KINDS:
        raise Reject("schema", "InvalidRange", f"{what} is not an inline kind of ADR-0024 decision 1")


def check_inline_admission(kind: str, value: Any, what: str) -> None:
    """Rule I5 for a kind of the closed set and a decoded canonical value: a map with exactly the keys
    of the schema of the kind, each text within its bounds, none repeated, every required key present."""

    def refuse(reason: str) -> Reject:
        return semantic("InvalidRange", f"{what}: {reason}")

    if not isinstance(value, CborMap):
        raise refuse("an inline value must be a map")
    fields = INLINE_FIELDS[kind]
    seen: List[str] = []
    for entry_key, entry_value in value.items:
        if not isinstance(entry_key, str) or not isinstance(entry_value, str):
            raise refuse("an inline value takes text keys and text values")
        spec = next((field for field in fields if field[0] == entry_key), None)
        if spec is None or entry_key in seen:
            raise refuse(f"key {entry_key!r} is outside the schema of {kind} or repeated")
        raw = entry_value.encode("utf-8")
        if not spec[1] <= len(raw) <= spec[2]:
            raise refuse(f"{entry_key} must be {spec[1]} to {spec[2]} bytes")
        if kind == "core.footnote-reference" and any(byte < 0x21 or byte > 0x7E for byte in raw):
            raise refuse("a footnote identifier is ascii_token: printable ASCII without whitespace")
        seen.append(entry_key)
    for name, _minimum, _maximum, required in fields:
        if required and name not in seen:
            raise refuse(f"{kind} requires {name}")


def mark_key_class(key: str) -> Optional[str]:
    """The class of a mark key: flag, ascii, link, suggestion, suggestion-format, or None when the key
    is outside the catalog."""

    if len(key.encode("utf-8")) > MAX_MARK_KEY_BYTES:
        return None
    if key in MARK_FLAG_KEYS:
        return "flag"
    if key in MARK_ASCII_KEY_BOUNDS:
        return "ascii"
    if key == MARK_LINK_KEY:
        return "link"
    if SUGGESTION_KEY_PATTERN.fullmatch(key):
        return "suggestion"
    if SUGGESTION_FORMAT_KEY_PATTERN.fullmatch(key):
        return "suggestion-format"
    return None


def check_mark_admission(key: str, mark_value: Any, what: str) -> None:
    """Rules M1 and M2 for a key and a decoded wire mark-value, [0] (Clear) or [1, value] (Set). A
    Clear is valid for every key of the catalog."""

    def refuse(reason: str) -> Reject:
        return semantic("InvalidRange", f"{what}: {reason}")

    kind = mark_key_class(key)
    if kind is None:
        raise refuse("the mark key is outside the catalog or longer than 128 bytes")
    if kind in ("suggestion", "suggestion-format"):
        raise refuse("suggestion marks are refused: ADR-0024 decision 6 is deferred")
    if mark_value[0] == 0:
        return
    value = mark_value[1]
    if len(encode(value)) > MAX_MARK_VALUE_BYTES:
        raise refuse("the canonical mark value is longer than 16 KiB")
    if kind == "flag":
        if value is not True:
            raise refuse("a flag mark takes the value true")
        return
    if kind == "ascii":
        bound = MARK_ASCII_KEY_BOUNDS[key]
        if not isinstance(value, str):
            raise refuse("the mark value must be text")
        raw = value.encode("utf-8")
        if not 1 <= len(raw) <= bound or any(byte < 0x20 or byte > 0x7E for byte in raw):
            raise refuse(f"the mark value must be 1 to {bound} printable ASCII bytes")
        return
    if not isinstance(value, CborMap):
        raise refuse("a link mark takes a map")
    seen: List[str] = []
    for entry_key, entry_value in value.items:
        if not isinstance(entry_key, str) or not isinstance(entry_value, str):
            raise refuse("a link mark takes text keys and text values")
        bound = {"url": MARK_LINK_URL_MAX_BYTES, "target": MARK_LINK_TARGET_MAX_BYTES}.get(entry_key)
        if bound is None or entry_key in seen:
            raise refuse(f"a link mark takes url and target only, once each: {entry_key}")
        if not 1 <= len(entry_value.encode("utf-8")) <= bound:
            raise refuse(f"link {entry_key} must be 1 to {bound} bytes")
        seen.append(entry_key)
    if "url" not in seen:
        raise refuse("a link mark requires a url")


def _check_record_limits(operations: Sequence[Any]) -> None:
    """collab-history validate_record_limits for the two text limits of SPEC-005 section 18, which
    the decoder judges after the operation admission rules."""

    for operation in operations:
        if operation[0] == 32 and len(operation[1][3]) > MAX_INSERT_RUN_BYTES:
            raise semantic("LimitExceeded", f"insert run is {len(operation[1][3])} bytes, above {MAX_INSERT_RUN_BYTES}")
        if operation[0] == 33 and len(operation[1][1]) > MAX_DELETE_INTERVALS:
            raise semantic("LimitExceeded", f"delete has {len(operation[1][1])} intervals, above {MAX_DELETE_INTERVALS}")


def _admit_operation(operation: List[Any], index: int) -> None:
    """collab-history validate_operations, per operation in order (semantic layer)."""

    what = f"operations[{index}]"
    tag = operation[0]
    payload = operation[1]
    if tag == 32:
        check_utf8_bytes(payload[3], f"{what}.utf8")
        if len(payload[3]) == 0:
            raise semantic("EmptyInsertRun", "insert run has no text")
        return
    if tag == 33:
        intervals = payload[1]
        for interval in intervals:
            if interval[2] == 0:
                raise semantic("InvalidRange", "delete interval has a zero scalar count")
            if interval[1] + interval[2] > U32_MAX:
                raise semantic("InvalidRange", "delete interval overflows the scalar range")
        for earlier, later in zip(intervals, intervals[1:]):
            if op_key(earlier[0]) > op_key(later[0]):
                raise semantic("InvalidRange", "delete intervals are not ordered by run")
            if op_key(earlier[0]) == op_key(later[0]) and earlier[1] + earlier[2] > later[1]:
                raise semantic("InvalidRange", "delete intervals overlap")
        return
    if tag == 34:
        check_mark_admission(payload[3], payload[4], f"{what}.key")
        if payload[1][0] != payload[0] or payload[2][0] != payload[0]:
            raise semantic("InvalidRange", "mark anchor names another text")
        return
    if tag == 35:
        check_inline_admission(payload[3], payload[4], f"{what}.value")
        return
    if tag == 80:
        anchor = payload[0]
        if anchor[0][0] != anchor[1][0]:
            raise semantic("InvalidRange", "comment anchor spans two texts")
        if payload[2][1] == "":
            raise semantic("InvalidRange", "comment message is empty")
        return
    if tag == 81:
        if payload[1][1] == "":
            raise semantic("InvalidRange", "comment message is empty")
        return
    if tag == 82:
        return
    if tag == 131:
        # ADR-0022 rule R-f steps 1 to 4 and the limits, per definition; step 5 across the list.
        seen: set = set()
        for position, definition in enumerate(payload[0]):
            admitted = admit_definition(definition, f"{what}.definitions[{position}]")
            if admitted["hash"] in seen:
                raise _definition_error(f"{what} repeats a definition hash inside one operation 131")
            seen.add(admitted["hash"])
        return
    if tag == 132:
        admit_scope_policy(payload, f"{what}.scope-policy")
        return
    if tag == 128:
        action = payload[1]
        if action[0] in (0, 1, 4):
            target = action[1]
            if target[0] == 1 and target[2] == "":
                raise semantic("InvalidRange", "placement slot is empty")
            if encode(action[2]) == encode(action[3]):
                raise semantic("InvalidRange", "placement before equals after")
        return


def check_change_apply(value: Any) -> None:
    """The ADR-0022 rules that applying one change to a fresh document decides from its bytes
    (RM4.5 review fix F1, G3). Only a change with no dependencies is applied to a fresh document,
    and its causal past is empty, so the effective registry that its operation 129 sees is O plus
    the definitions of the operations 131 that precede it in the same change (rule R-h): a 129
    whose pinned key and hash name anything else is refused with UnsupportedComponentVersion. An
    operation 130 that names a component created by an earlier 129 of the same change, under an
    official definition, is checked against the fields of that definition (rules P2 to P6), each
    failure being InvalidComponentEnvelope. A 130 whose component is created outside the change
    cannot be decided from the bytes and is not judged here. The bytes are not otherwise judged:
    a change body is also a codec golden, which no document has to admit.
    """

    actor, sequence, dependencies, operations = value[3], value[4], value[5], value[8]
    if dependencies:
        return
    official = official_state()["by_hash"]
    visible: Dict[bytes, Dict[str, Any]] = dict(official)
    created: Dict[bytes, Any] = {}
    # ADR-0022 decision 2.3 (RT1): the causal text-creator rule. A fresh document holds no text, and
    # this change has an empty causal past, so a text operation 32 to 35 names a text that an earlier
    # operation 36 of the same change, or the 129 of a visible component of the same change, created.
    created_texts: set = set()
    created_text_specs: Dict[bytes, Any] = {}
    created_comments: set = set()
    saw_scope_policy = False
    saw_scope_root_placement = False
    for index, operation in enumerate(operations):
        tag, payload = operation[0], operation[1]
        if tag == 36:
            created_texts.add(derive_root_text_id([actor, sequence, index]))
        elif tag in (32, 33, 34, 35):
            tid = bytes(payload[0])
            if tid not in created_texts:
                raise _structural(
                    f"operations[{index}] names a text that no earlier operation of this change created (ADR-0022 decision 2.3)"
                )
            spec = created_text_specs.get(tid)
            if spec is not None and tag == 34:
                _check_owned_text_mark_policy(spec, payload[3], f"operations[{index}]")
            elif spec is not None and tag == 35:
                _check_owned_text_inline_policy(spec, payload[3], f"operations[{index}]")
        elif tag == 80:
            created_comments.add(derive_comment_id([actor, sequence, index]))
        elif tag in (81, 82):
            if bytes(payload[0]) not in created_comments:
                raise semantic(
                    "InvalidRange",
                    f"operations[{index}] names a comment that no earlier operation 80 of this change created",
                )
        elif tag == 128:
            action = payload[1]
            if action[0] in (0, 1, 4) and action[1][0] == 0:
                saw_scope_root_placement = True
        elif tag == 131:
            for definition in payload[0]:
                admitted = admit_definition(definition, f"operations[{index}].definition")
                visible[admitted["hash"]] = admitted
        elif tag == 132:
            if saw_scope_policy or saw_scope_root_placement:
                raise _structural(
                    f"operations[{index}] scope-policy-set violates genesis rule SP2 (ADR-0027)"
                )
            saw_scope_policy = True
        elif tag == 129:
            key = payload[0]
            pinned = bytes(key[2])
            entry = visible.get(pinned)
            if entry is None or (entry["type_id"], entry["version"]) != (key[0], key[1]):
                raise _kernel("UnsupportedComponentVersion", f"operations[{index}] pins a definition that is not in the causal past")
            created[derive_component_id([actor, sequence, index])] = entry
            for name, spec in _map_items(entry["fields"], "definition fields"):
                if _schema_get(spec, "kind") == "owned_resource":
                    tid = derive_owned_text_id([actor, sequence, index], name)
                    created_texts.add(tid)
                    created_text_specs[tid] = spec
        elif tag == 130:
            entry = created.get(bytes(payload[0]))
            if entry is not None:
                _check_field_write(entry, payload, f"operations[{index}]")


def _check_owned_text_mark_policy(spec: Any, mark_key: str, what: str) -> None:
    """ADR-0027 Tier 1: owned-resource text_policy (plain or rich allowed_marks) on op 34."""

    policy = _schema_get(spec, "text_policy")
    if policy == "plain":
        raise _structural(f"{what} applies a mark to a plain owned text")
    allowed = _schema_get(spec, "allowed_marks")
    if allowed is not None and mark_key not in allowed:
        raise _structural(f"{what} mark {mark_key!r} is outside allowed_marks")


def _check_owned_text_inline_policy(spec: Any, inline_kind: str, what: str) -> None:
    """ADR-0027 Tier 1: owned-resource text_policy (plain or rich allowed_inlines) on op 35."""

    policy = _schema_get(spec, "text_policy")
    if policy == "plain":
        raise _structural(f"{what} inserts an inline atom into a plain owned text")
    allowed = _schema_get(spec, "allowed_inlines")
    if allowed is not None and inline_kind not in allowed:
        raise _structural(f"{what} inline {inline_kind!r} is outside allowed_inlines")


def _check_field_write(entry: Dict[str, Any], payload: List[Any], what: str) -> None:
    """Rules P2 to P6 of ADR-0022 decision 3 for one operation 130 on a component of `entry`."""

    _component, name, key, mark = payload
    spec = dict(_map_items(entry["fields"], "definition fields")).get(name)
    kind = None if spec is None else _schema_get(spec, "kind")
    if kind not in ("profile_state", "profile_map"):
        raise _kernel("InvalidComponentEnvelope", f"{what} writes {name}, which is not a profile_state or profile_map field")
    if (kind == "profile_state") != (key is None):
        raise _kernel("InvalidComponentEnvelope", f"{what} has a key that does not match the kind of {name}")
    if kind == "profile_state" and _schema_get(spec, "immutable") is True:
        raise _kernel("InvalidComponentEnvelope", f"{what} writes the immutable field {name}")
    if kind == "profile_map" and not value_matches_schema(key, _schema_get(spec, "key_schema")):
        raise _kernel("InvalidComponentEnvelope", f"{what} has a key that does not match the key schema of {name}")
    if mark[0] == 1 and not value_matches_schema(mark[1], _schema_get(spec, "value_schema")):
        raise _kernel("InvalidComponentEnvelope", f"{what} has a value that does not match the schema of {name}")
    if mark[0] == 0 and kind == "profile_state" and _schema_get(spec, "required") is True:
        raise _kernel("InvalidComponentEnvelope", f"{what} clears the required field {name}")


# ---------------------------------------------------------------------------
# patch-list (ADR-0022 decision 9, patch-list version 1)

PATCH_KIND_NAMES = {
    0: "TextInserted",
    1: "TextDeleted",
    2: "MarksChanged",
    3: "CommentChanged",
    4: "InlineChanged",
    5: "ComponentInserted",
    6: "ComponentRemoved",
    7: "ComponentMoved",
    8: "ComponentChanged",
    9: "DerivedChanged",
    10: "SuggestionChanged",
    11: "RegistryChanged",
}


def _check_nullable_u32(value: Any, what: str) -> None:
    if value is not None:
        check_u32(value, what)


def check_patch(value: Any, what: str) -> str:
    """One patch: [kind, payload] for every kind, including 0 to 3 (rule P-V). A kind above 11 is
    tolerated whatever its payload (rule P-U). Returns the kind name, or "Unknown"."""

    items = expect_array(value, 2, what)
    kind = expect_uint(items[0], f"{what}.kind")
    payload = items[1]
    if kind > 11:
        return "Unknown"
    body = expect_array(payload, {0: 4, 1: 3, 2: 3, 3: 1, 4: 3, 5: 3, 6: 4, 7: 5, 8: 2, 9: 1, 10: 1, 11: 1}[kind], f"{what}.payload")
    if kind in (0, 1, 2, 4):
        id16(body[0], f"{what}.text-id")
        check_u32(body[1], f"{what}.start")
        check_u32(body[2], f"{what}.len")
        if kind == 0:
            expect_text(body[3], f"{what}.text")
    elif kind == 3:
        id16(body[0], f"{what}.comment-id")
    elif kind == 5:
        id16(body[0], f"{what}.component-id")
        check_placement_target(body[1], f"{what}.parent")
        check_u32(body[2], f"{what}.index")
    elif kind == 6:
        id16(body[0], f"{what}.component-id")
        if body[1] is not None:
            check_placement_target(body[1], f"{what}.old-target")
        _check_nullable_u32(body[2], f"{what}.old-index")
        # The old target and the old index are present together (the component was attached).
        if (body[1] is None) != (body[2] is None):
            raise schema(f"{what} names its old target and old index together")
        if type(body[3]) is not int or body[3] not in (1, 2):
            raise schema(f"{what}.new-state must be 1 or 2")
    elif kind == 7:
        id16(body[0], f"{what}.component-id")
        check_placement_target(body[1], f"{what}.old-target")
        check_u32(body[2], f"{what}.old-index")
        check_placement_target(body[3], f"{what}.new-target")
        check_u32(body[4], f"{what}.new-index")
    elif kind == 8:
        id16(body[0], f"{what}.component-id")
        paths = expect_min_array(body[1], 1, f"{what}.field-paths")
        for position, path in enumerate(paths):
            pair = expect_array(path, 2, f"{what}.field-paths[{position}]")
            _check_operation_field_name(pair[0], f"{what}.field-paths[{position}].field")
            if pair[1] is not None:
                expect_text(pair[1], f"{what}.field-paths[{position}].key")
    elif kind == 9:
        id16(body[0], f"{what}.component-id")
    elif kind == 10:
        id16(body[0], f"{what}.suggestion-id")
    else:
        hashes = expect_min_array(body[0], 1, f"{what}.definition-hashes")
        for position, digest in enumerate(hashes):
            id32(digest, f"{what}.definition-hashes[{position}]")
    return PATCH_KIND_NAMES[kind]


def check_patch_list(value: Any) -> List[str]:
    """A patch list: a definite array of patches."""

    return [check_patch(item, f"patches[{index}]") for index, item in enumerate(expect_array(value, None, "patch-list"))]


# ---------------------------------------------------------------------------
# host-command and created-identities (native-abi 1.0, RM4.5 R4)

# Tag 14 is the transaction tag, so the root text command (RT1) took tag 15, and the inline command
# (ADR-0024 decision 1) took tag 16. The comment reply and status commands (ADR-0024 decision 5)
# took tags 17 and 18. The scope policy command (ADR-0027) took tag 19.
HOST_STEP_TAGS = (1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19)
HOST_TRANSACTION_TAG = 14
HOST_CONDITIONAL_TRANSACTION_TAG = 20
MAX_HOST_PRECONDITIONS = 64
HOST_COMMAND_NAMES = {
    1: "insert-text",
    2: "delete-text",
    3: "set-mark",
    4: "clear-mark",
    5: "create-comment",
    6: "create-component",
    7: "set-field",
    8: "append-registry-definitions",
    9: "attach-component",
    10: "move-component",
    11: "detach-component",
    12: "tombstone-component",
    13: "restore-component",
    14: "transaction",
    15: "create-root-text",
    16: "insert-inline",
    17: "append-comment",
    18: "set-comment-status",
    19: "set-scope-policy",
    20: "conditional-transaction",
}
CREATED_KINDS = (0, 1, 2, 3)


def _check_host_placement(tag: int, body: List[Any], what: str) -> None:
    # host-attach-component, host-move-component, host-restore-component:
    # [component-id, placement-target, before: block-ref, after: block-ref]
    id16(body[0], f"{what}.component-id")
    check_placement_target(body[1], f"{what}.target")
    check_block_ref(body[2], f"{what}.before")
    check_block_ref(body[3], f"{what}.after")
    if encode(body[2]) == encode(body[3]):
        # The placement action of operation 128 refuses the same block on both sides.
        raise semantic("InvalidRange", f"{what} before equals after")


def check_host_step(value: Any, what: str = "host-command") -> int:
    """One step command: [tag, payload] with tag 1 to 13 or 15 to 19. Returns the tag.

    The payloads of create-component, set-field, append-registry-definitions, and set-scope-policy
    match operations 129, 130, 131, and 132, so they are checked by the operation rules.
    """

    items = expect_array(value, 2, what)
    tag = items[0]
    if type(tag) is int and tag in (HOST_TRANSACTION_TAG, HOST_CONDITIONAL_TRANSACTION_TAG):
        raise schema(f"{what}: a host transaction does not nest")
    if type(tag) is not int or tag not in HOST_STEP_TAGS:
        raise schema(f"{what} has unknown host command tag {tag!r}")
    payload = items[1]
    if tag == 1:
        body = expect_array(payload, 3, what)
        id16(body[0], f"{what}.text-id")
        expect_uint(body[1], f"{what}.scalar-index")
        expect_text(body[2], f"{what}.text")
    elif tag == 2:
        body = expect_array(payload, 3, what)
        id16(body[0], f"{what}.text-id")
        expect_uint(body[1], f"{what}.start-scalar")
        expect_uint(body[2], f"{what}.end-scalar")
    elif tag in (3, 4):
        body = expect_array(payload, 6 if tag == 3 else 5, what)
        id16(body[0], f"{what}.text-id")
        expect_uint(body[1], f"{what}.start-scalar")
        expect_uint(body[2], f"{what}.end-scalar")
        expect_text(body[3], f"{what}.key")
        if tag == 3:
            check_canonical_value(body[4], f"{what}.value")
        mode = body[-1]
        if type(mode) is not int or mode not in (0, 1, 2):
            raise schema(f"{what}.boundary-mode must be 0, 1, or 2")
    elif tag == 5:
        body = expect_array(payload, 6, what)
        id16(body[0], f"{what}.text-id")
        expect_uint(body[1], f"{what}.start-scalar")
        expect_uint(body[2], f"{what}.end-scalar")
        expect_text(body[3], f"{what}.body")
        check_metadata_value(body[4], f"{what}.created-by")
        if body[5] is not None:
            expect_text(body[5], f"{what}.quoted-context")
    elif tag == 6:
        expect_array(payload, 3, what)
        check_operation([129, payload], 0)
    elif tag == 7:
        expect_array(payload, 4, what)
        check_operation([130, payload], 0)
    elif tag == 8:
        expect_array(payload, 1, what)
        check_operation([131, payload], 0)
    elif tag in (9, 10, 13):
        _check_host_placement(tag, expect_array(payload, 4, what), what)
    elif tag == 15:
        # host-create-root-text = [15, []] (ADR-0022 decision 2.3): the host names no identity.
        expect_array(payload, 0, what)
    elif tag == 16:
        # host-insert-inline = [16, [text-id, scalar-index, inline-kind, value]] (ADR-0024
        # decision 1): the payload of InsertText with the text replaced by the kind and the value.
        body = expect_array(payload, 4, what)
        id16(body[0], f"{what}.text-id")
        expect_uint(body[1], f"{what}.scalar-index")
        check_inline_kind(body[2], f"{what}.inline-kind")
        check_canonical_value(body[3], f"{what}.value")
        check_inline_admission(body[2], body[3], f"{what}.value")
    elif tag == 17:
        # host-append-comment = [17, [comment-id, body, author]] (ADR-0024 decision 5, rule K2).
        body = expect_array(payload, 3, what)
        id16(body[0], f"{what}.comment-id")
        expect_text(body[1], f"{what}.body")
        check_metadata_value(body[2], f"{what}.author")
        if body[1] == "":
            raise semantic("InvalidRange", "comment message is empty")
    elif tag == 18:
        # host-set-comment-status = [18, [comment-id, comment-status]] (ADR-0024 decision 5, rule K3).
        body = expect_array(payload, 2, what)
        id16(body[0], f"{what}.comment-id")
        if type(body[1]) is not int or body[1] not in (0, 1):
            raise schema(f"{what}.status must be 0 or 1")
    elif tag == 19:
        # host-set-scope-policy = [19, [scope-policy-v1]] (ADR-0027, operation 132).
        body = expect_array(payload, 1, what)
        check_scope_policy(body[0], f"{what}.scope-policy")
        admit_scope_policy(body[0], f"{what}.scope-policy")
    else:
        body = expect_array(payload, 1, what)
        id16(body[0], f"{what}.component-id")
    return tag


def check_host_precondition(value: Any, what: str = "host-precondition") -> int:
    """Validate one host-precondition (tags 0..=7, ADR-0029 Item 4). Returns its tag."""

    items = expect_min_array(value, 2, what)
    tag = items[0]
    if type(tag) is not int:
        raise schema(f"{what}.tag must be an integer")
    if tag == 0:
        expect_array(value, 2, what)
        heads = expect_array(items[1], None, f"{what}.heads")
        for index, head in enumerate(heads):
            id32(head, f"{what}.heads[{index}]")
        if any(earlier >= later for earlier, later in zip(heads, heads[1:])):
            raise schema(f"{what}.heads must be strictly ascending and unique")
        return tag
    if tag == 1:
        expect_array(value, 2, what)
        id32(items[1], f"{what}.state-hash")
        return tag
    if tag == 2:
        expect_array(value, 3, what)
        id16(items[1], f"{what}.text-id")
        expect_text(items[2], f"{what}.expected")
        return tag
    if tag == 3:
        expect_array(value, 3, what)
        id16(items[1], f"{what}.text-id")
        id32(items[2], f"{what}.expected-sha256")
        return tag
    if tag == 4:
        expect_array(value, 3, what)
        id16(items[1], f"{what}.component-id")
        if type(items[2]) is not int or items[2] not in (0, 1, 2):
            raise schema(f"{what}.expected must be 0, 1, or 2")
        return tag
    if tag == 5:
        expect_array(value, 5, what)
        id16(items[1], f"{what}.component-id")
        _check_operation_field_name(items[2], f"{what}.field")
        if items[3] is not None:
            expect_text(items[3], f"{what}.key")
        check_mark_value(items[4], f"{what}.expected")
        return tag
    if tag == 6:
        expect_array(value, 3, what)
        check_placement_target(items[1], f"{what}.target")
        if items[1][0] == 1 and items[1][2] == "":
            raise semantic("InvalidRange", f"{what}.target slot must not be empty")
        children = expect_array(items[2], None, f"{what}.expected")
        for index, child in enumerate(children):
            id16(child, f"{what}.expected[{index}]")
        return tag
    if tag == 7:
        expect_array(value, 6, what)
        id16(items[1], f"{what}.component-id")
        expect_bool(items[2], f"{what}.include-texts")
        expect_bool(items[3], f"{what}.include-comments")
        if items[4] is not None:
            depth = expect_uint(items[4], f"{what}.max-depth")
            check_range(depth, 0, U64_MAX, f"{what}.max-depth")
        id32(items[5], f"{what}.expected-subtree-sha256")
        return tag
    raise schema(f"{what} has unknown precondition tag {tag!r}")


def check_host_command(value: Any) -> int:
    """host-command = host-step-command / host-transaction / host-conditional-transaction."""

    items = expect_array(value, 2, "host-command")
    tag = items[0]
    if type(tag) is int and tag == HOST_TRANSACTION_TAG:
        members = expect_min_array(items[1], 1, "host-transaction")
        for index, member in enumerate(members):
            check_host_step(member, f"host-transaction[{index}]")
        return tag
    if type(tag) is int and tag == HOST_CONDITIONAL_TRANSACTION_TAG:
        body = expect_array(items[1], 2, "host-conditional-transaction")
        preconditions = expect_min_array(body[0], 1, "host-conditional-transaction.preconditions")
        if len(preconditions) > MAX_HOST_PRECONDITIONS:
            raise schema(
                f"host-conditional-transaction holds at most {MAX_HOST_PRECONDITIONS} preconditions"
            )
        for index, precondition in enumerate(preconditions):
            check_host_precondition(precondition, f"host-conditional-transaction.preconditions[{index}]")
        members = expect_min_array(body[1], 1, "host-conditional-transaction.commands")
        for index, member in enumerate(members):
            check_host_step(member, f"host-conditional-transaction.commands[{index}]")
        return tag
    return check_host_step(value)


def check_created_identities(value: Any) -> List[int]:
    """created-identities = [* [created-kind, id16]]. Returns the kinds in order."""

    kinds: List[int] = []
    for index, entry in enumerate(expect_array(value, None, "created-identities")):
        items = expect_array(entry, 2, f"created-identities[{index}]")
        kind = items[0]
        if type(kind) is not int or kind not in CREATED_KINDS:
            raise schema(f"created-identities[{index}] has unknown created-kind {kind!r}")
        id16(items[1], f"created-identities[{index}].id")
        kinds.append(kind)
    return kinds


def check_registry_keys(value: Any) -> List[Tuple[bytes, str, int]]:
    """registry-keys = [* [definition-hash, type-id, schema-version: uint]] (native-abi 1.0, RM4.5 R5).

    The list is sorted by definition hash and lists each hash once; a key that two entries share
    appears once for each of its hashes. Returns the entries in list order.
    """

    entries: List[Tuple[bytes, str, int]] = []
    for index, entry in enumerate(expect_array(value, None, "registry-keys")):
        items = expect_array(entry, 3, f"registry-keys[{index}]")
        id32(items[0], f"registry-keys[{index}].definition-hash")
        type_id = expect_text(items[1], f"registry-keys[{index}].type-id")
        if not 1 <= len(type_id.encode("utf-8", "strict")) <= MAX_TYPE_ID_BYTES:
            raise schema(f"registry-keys[{index}].type-id must be 1 to {MAX_TYPE_ID_BYTES} bytes")
        expect_uint(items[2], f"registry-keys[{index}].schema-version")
        entries.append((bytes(items[0]), type_id, items[2]))
    hashes = [entry[0] for entry in entries]
    if hashes != sorted(set(hashes)):
        raise schema("registry-keys must be sorted by definition hash and list each hash once")
    return entries


def check_change_body(value: Any, supported_versions: Sequence[int] = (2,)) -> Dict[str, Any]:
    """Validate a decoded change body. Returns the parsed fields for callers.

    Order follows collab-history: the nine-element shape, the format version,
    the fields and operation shapes, the dependency order, then the operation
    admission rules.
    """

    items = expect_array(value, 9, "change-body")
    version = items[0]
    if type(version) is int and version not in supported_versions:
        raise Reject("version", "UnsupportedArtifactVersion", f"change-body {version}")
    expect_literal(items[0], 2, "change-body.format-version")
    id16(items[1], "document-id")
    id16(items[2], "scope-id")
    id16(items[3], "actor-id")
    check_actor_sequence(items[4], "actor-sequence")
    dependencies = expect_array(items[5], None, "dependencies")
    id16(items[6], "transaction-id")
    check_change_metadata(items[7])
    operations = expect_min_array(items[8], 1, "operations")
    for index, operation in enumerate(operations):
        check_operation(operation, index)
    # Dependency order is checked after the schema pass so that every shape
    # error is reported before a value-order error, as in the decoder.
    _check_change_dependencies(dependencies)
    for index, operation in enumerate(operations):
        _admit_operation(operation, index)
    _check_record_limits(operations)
    return {
        "actor_id": items[3],
        "actor_sequence": items[4],
        "dependencies": dependencies,
        "operations": operations,
    }


# ---------------------------------------------------------------------------
# sync-protocol-frame 4


FRAME_VERSION = 4


def frame_protocol_version(value: Any) -> Optional[Any]:
    if isinstance(value, CborMap):
        index = value.find("protocol_version")
        if index is not None:
            return value.items[index][1]
    return None


def _check_version_set(value: Any, what: str) -> None:
    """version-set = [+ uint16], strictly ascending and unique (collab-ws canonical_versions)."""

    items = expect_min_array(value, 1, what)
    for index, item in enumerate(items):
        check_uint16(item, f"{what}[{index}]")
    if any(earlier >= later for earlier, later in zip(items, items[1:])):
        raise schema(f"{what} must be strictly ascending and unique")


# The profiles a Hello frame advertises (ADR-0022 decision 7, rule H1) and the profiles a definition
# may name (rule R-f step 2): the three profiles of ADR-0022 decision 5, as renamed by ADR-0023
# decision 1. `core.text-block.v1`, `core.dataset.v2`, `core.table-view.v1`, and `core.chart-view.v1`
# are no longer executed (RM4.5 R2c); a definition that names one is `UnsupportedStateProfile`.
STATE_PROFILE_IDS = (
    "core.dataset.v3",
    "core.derived-view.v1",
    "core.generic.v1",
)
DEFINITION_PROFILE_IDS = STATE_PROFILE_IDS
UNSUPPORTED_ARTIFACT = "UnsupportedArtifactVersion"
UNSUPPORTED_STATE_PROFILE = "UnsupportedStateProfile"
REGISTRY_MISMATCH = "ComponentRegistryMismatch"


def state_profile_identifier(value: Any) -> bool:
    """The state-profile-id grammar (ADR-0022 decision 6, RM4.4 run 7 planner ruling): the type identifier grammar.

    The set of profiles a build executes is not part of the grammar. Admission checks it (rule R-f step 2).
    """

    if not isinstance(value, str):
        return False
    try:
        encoded = value.encode("ascii", "strict")
    except UnicodeEncodeError:
        return False
    return 1 <= len(encoded) <= MAX_TYPE_ID_BYTES and TYPE_ID_PATTERN.fullmatch(value) is not None


def _check_profile_set(value: Any, what: str, minimum: int) -> List[str]:
    """state-profile-id-set: sorted, unique identifiers of the state-profile-id grammar; required-state-profiles may be empty."""

    items = expect_min_array(value, minimum, what)
    names: List[str] = []
    for index, item in enumerate(items):
        if not state_profile_identifier(item):
            raise schema(f"{what}[{index}] is not a state profile identifier")
        names.append(item)
    if any(earlier >= later for earlier, later in zip(names, names[1:])):
        raise schema(f"{what} must be sorted and unique")
    return names


def _check_frame_payload(tag: int, payload: Any) -> None:
    if tag == 1:
        items = expect_array(payload, None, "client-hello.payload")
        if len(items) not in (7, 8):
            raise schema(f"client-hello.payload must have 7 or 8 elements, found {len(items)}")
        expect_uint(items[0], "client-hello.max-frame-bytes")
        expect_bool(items[1], "client-hello.presence")
        _check_version_set(items[2], "client-hello.change-body-versions")
        _check_version_set(items[3], "client-hello.canonical-state-epochs")
        _check_version_set(items[4], "client-hello.snapshot-blob-versions")
        id32(items[5], "client-hello.official-registry-sha256")
        _check_profile_set(items[6], "client-hello.state-profiles", 1)
        if len(items) == 8:
            options = items[7]
            if not isinstance(options, CborMap):
                raise schema("client-hello.options must be a map")
            for key, item in options.items:
                if type(key) is not int or key != 0:
                    raise schema(f"client-hello.options has unknown key {key!r}")
                device_id = expect_text(item, "client-hello.options.device-id")
                if not (1 <= len(device_id.encode("utf-8")) <= 128):
                    raise schema("client-hello.options.device-id must be 1..128 bytes")
        return
    if tag == 2:
        items = expect_array(payload, None, "server-hello.payload")
        if len(items) not in (8, 9):
            raise schema(f"server-hello.payload must have 8 or 9 elements, found {len(items)}")
        expect_uint(items[0], "server-hello.max-frame-bytes")
        expect_bool(items[1], "server-hello.presence")
        check_uint16(items[2], "server-hello.change-body-version")
        check_uint16(items[3], "server-hello.canonical-state-epoch")
        check_uint16(items[4], "server-hello.snapshot-blob-version")
        id32(items[5], "server-hello.kernel-state-hash")
        id32(items[6], "server-hello.official-registry-sha256")
        _check_profile_set(items[7], "server-hello.state-profiles", 1)
        if len(items) == 9:
            id16(items[8], "server-hello.assigned-actor-id")
        return
    if tag == 3:
        items = expect_array(payload, 3, "version-summary.payload")
        mode = items[0]
        if type(mode) is not int or mode not in (0, 1):
            raise schema("version-summary.mode must be 0 or 1")
        actor_entries = expect_array(items[1], None, "version-summary.actor-max")
        actors: List[bytes] = []
        for index, entry in enumerate(actor_entries):
            pair = expect_array(entry, 2, f"version-summary.actor-max[{index}]")
            id16(pair[0], f"version-summary.actor-max[{index}].actor-id")
            seq = expect_uint(pair[1], f"version-summary.actor-max[{index}].actor-sequence")
            if seq < 1 or seq > U64_MAX:
                raise schema(f"version-summary.actor-max[{index}].actor-sequence must be positive")
            actors.append(pair[0])
        if any(earlier >= later for earlier, later in zip(actors, actors[1:])):
            raise schema("version-summary.actor-max must be strictly ascending and unique")
        heads = expect_array(items[2], None, "version-summary.heads")
        for index, head in enumerate(heads):
            id32(head, f"version-summary.heads[{index}]")
        if any(earlier >= later for earlier, later in zip(heads, heads[1:])):
            raise schema("version-summary.heads must be strictly ascending and unique")
        return
    if tag == 4:
        items = expect_array(payload, 3, "catch-up-batch.payload")
        changes = expect_array(items[0], None, "catch-up-batch.changes")
        for index, change in enumerate(changes):
            expect_bytes(change, f"catch-up-batch.changes[{index}]")
        expect_bool(items[1], "catch-up-batch.done")
        id32(items[2], "catch-up-batch.kernel-state-hash")
        return
    if tag == 5:
        if isinstance(payload, CborMap):
            changes = None
            for key, item in payload.items:
                if type(key) is not int or key not in (0, 1):
                    raise schema(f"change-batch.payload map has unknown key {key!r}")
                if key == 0:
                    changes = expect_array(item, None, "change-batch.changes")
                    for index, change in enumerate(changes):
                        expect_bytes(change, f"change-batch.changes[{index}]")
                else:
                    op_id = expect_text(item, "change-batch.client-operation-id")
                    if not (1 <= len(op_id.encode("utf-8")) <= 128):
                        raise schema("change-batch.client-operation-id must be 1..128 bytes")
            if changes is None:
                raise schema("change-batch.payload map missing key 0 (changes)")
        else:
            items = expect_array(payload, None, "change-batch.payload")
            for index, item in enumerate(items):
                expect_bytes(item, f"change-batch.payload[{index}]")
        return
    if tag == 6:
        items = expect_array(payload, 4, "snapshot-start.payload")
        expect_uint(items[0], "snapshot-start.generation")
        id32(items[1], "snapshot-start.snapshot-blob-hash")
        total_bytes = expect_uint(items[2], "snapshot-start.total-bytes")
        if total_bytes < 1 or total_bytes > U64_MAX:
            raise schema("snapshot-start.total-bytes must be at least 1")
        id32(items[3], "snapshot-start.kernel-state-hash")
        return
    if tag == 7:
        items = expect_array(payload, 3, "snapshot-chunk.payload")
        expect_uint(items[0], "snapshot-chunk.offset")
        data = expect_bytes(items[1], "snapshot-chunk.data")
        if not (1 <= len(data) <= 16_777_216):
            raise schema("snapshot-chunk.data must be 1..16777216 bytes")
        expect_bool(items[2], "snapshot-chunk.done")
        return
    if tag == 8:
        items = expect_array(payload, 2, "ack.payload")
        for group_index, group in enumerate((items[0], items[1])):
            ids = expect_array(group, None, f"ack.payload[{group_index}]")
            for position, change_id in enumerate(ids):
                id32(change_id, f"ack.payload[{group_index}][{position}]")
        return
    if tag == 9:
        items = expect_array(payload, 7, "nack.payload")
        code = expect_text(items[0], "nack.code")
        expect_text(items[1], "nack.diagnostic")
        artifact = items[2]
        if artifact is not None and (type(artifact) is not int or artifact not in (1, 2, 3, 4)):
            raise schema("nack.artifact must be 1, 2, 3, 4, or null")
        unsupported = code == UNSUPPORTED_ARTIFACT
        # collab-ws validate_nack: artifact and non-empty version lists exactly for
        # UnsupportedArtifactVersion; every other code uses null and empty lists.
        if unsupported != (artifact is not None):
            raise schema("nack artifact field does not match its code")
        for group_index, group in enumerate((items[3], items[4])):
            values = expect_array(group, None, "nack.versions")
            if unsupported != (len(values) > 0):
                raise schema("nack version lists do not match its code")
            for position, number in enumerate(values):
                check_uint16(number, f"nack.versions[{group_index}][{position}]")
            if any(earlier >= later for earlier, later in zip(values, values[1:])):
                raise schema("nack version lists must be strictly ascending and unique")
        required_profiles = _check_profile_set(items[5], "nack.required-state-profiles", 0)
        required_registry = items[6]
        if required_registry is not None:
            id32(required_registry, "nack.required-official-registry")
        # CDDL nack-frame coupling: UnsupportedStateProfile carries profiles and no registry;
        # ComponentRegistryMismatch carries the room registry and no profiles; others carry neither.
        if code == UNSUPPORTED_STATE_PROFILE:
            if not required_profiles or required_registry is not None:
                raise schema("UnsupportedStateProfile requires profiles and a null required-official-registry")
        elif code == REGISTRY_MISMATCH:
            if required_registry is None or required_profiles:
                raise schema("ComponentRegistryMismatch requires a registry and an empty profile list")
        elif required_profiles or required_registry is not None:
            raise schema("nack registry and profile fields do not match its code")
        return
    if tag == 10:
        items = expect_array(payload, 2, "presence-update.payload")
        expect_uint(items[0], "presence-update.sequence")
        expect_bytes(items[1], "presence-update.body")
        return
    if tag in (11, 12, 13):
        expect_literal(payload, None, f"frame {FRAME_TAGS[tag]} payload")
        return
    if tag == 14:
        items = expect_array(payload, None, "client-open.payload")
        if len(items) not in (2, 3):
            raise schema(f"client-open.payload must have 2 or 3 elements, found {len(items)}")
        expect_uint(items[0], "client-open.max-frame-bytes")
        expect_bool(items[1], "client-open.presence")
        if len(items) == 3:
            options = items[2]
            if not isinstance(options, CborMap):
                raise schema("client-open.options must be a map")
            for key, item in options.items:
                if type(key) is not int or key not in (0, 1):
                    raise schema(f"client-open.options has unknown key {key!r}")
                if key == 0:
                    device_id = expect_text(item, "client-open.options.device-id")
                    if not (1 <= len(device_id.encode("utf-8")) <= 128):
                        raise schema("client-open.options.device-id must be 1..128 bytes")
                else:
                    if type(item) is not int or item not in (0, 1):
                        raise schema("client-open.options.actor-mode must be 0 or 1")
        return
    if tag == 15:
        items = expect_array(payload, 4, "server-open.payload")
        expect_uint(items[0], "server-open.max-frame-bytes")
        expect_bool(items[1], "server-open.presence")
        id32(items[2], "server-open.kernel-state-hash")
        expect_bytes(items[3], "server-open.registry-keys")
        return
    if tag == 16:
        items = expect_min_array(payload, 1, "command-request.payload")
        kind = items[0]
        if type(kind) is not int:
            raise schema("command-request.kind must be an integer")
        if kind in (0, 4):
            label = "execute" if kind == 0 else "execute-reapply-plan"
            bytes_label = "command-bytes" if kind == 0 else "plan-bytes"
            expect_array(payload, 4, f"command-request.{label}")
            expect_bytes(items[1], f"command-request.{bytes_label}")
            expect_bool(items[2], "command-request.undoable")
            if items[3] is not None:
                expect_text(items[3], "command-request.undo-group")
            return
        if kind in (1, 2, 3, 5):
            expect_array(payload, 1, "command-request.payload")
            return
        if kind == 6:
            expect_array(payload, 2, "command-request.undo-to-mark")
            expect_uint(items[1], "command-request.mark-id")
            return
        raise schema(f"command-request has unknown kind {kind!r}")
    if tag == 17:
        items = expect_array(payload, 6, "command-response.payload")
        if items[0] is not None:
            id32(items[0], "command-response.change-id")
        id32(items[1], "command-response.kernel-state-hash")
        expect_bytes(items[2], "command-response.patches")
        expect_bytes(items[3], "command-response.created")
        expect_bool(items[4], "command-response.can-undo")
        expect_bool(items[5], "command-response.can-redo")
        return
    if tag == 18:
        items = expect_min_array(payload, 1, "read-request.payload")
        kind = items[0]
        if type(kind) is not int:
            raise schema("read-request.kind must be an integer")
        if kind == 0:
            expect_array(payload, 2, "read-request.query")
            expect_bytes(items[1], "read-request.query-bytes")
            return
        if kind in (1, 2):
            expect_array(payload, 1, "read-request.payload")
            return
        if kind == 3:
            expect_array(payload, 3, "read-request.as-of-read")
            id16(items[1], "read-request.checkpoint-id")
            expect_bytes(items[2], "read-request.query-bytes")
            return
        raise schema(f"read-request has unknown kind {kind!r}")
    if tag == 19:
        items = expect_array(payload, None, "read-response.payload")
        if len(items) not in (2, 5):
            raise schema(f"read-response.payload must have 2 or 5 elements, found {len(items)}")
        id32(items[0], "read-response.kernel-state-hash")
        expect_bytes(items[1], "read-response.view-bytes")
        if len(items) == 5:
            if items[2] is not None:
                expect_uint(items[2], "read-response.ingest-cursor")
            if items[3] is not None:
                id16(items[3], "read-response.log-id")
            if items[4] is not None:
                expect_uint(items[4], "read-response.global-feed-cursor")
        return
    if tag == 20:
        items = expect_array(payload, 3, "patch-push.payload")
        change_ids = expect_min_array(items[0], 1, "patch-push.change-ids")
        for position, change_id in enumerate(change_ids):
            id32(change_id, f"patch-push.change-ids[{position}]")
        id32(items[1], "patch-push.kernel-state-hash")
        expect_bytes(items[2], "patch-push.patches")
        return
    if tag == 21:
        items = expect_array(payload, None, "seal-request.payload")
        if len(items) not in (2, 3):
            raise schema(f"seal-request.payload must have 2 or 3 elements, found {len(items)}")
        id16(items[0], "seal-request.successor-document-id")
        id16(items[1], "seal-request.successor-scope-id")
        if len(items) == 3:
            options = items[2]
            if not isinstance(options, CborMap):
                raise schema("seal-request.options must be a map")
            for key, item in options.items:
                if type(key) is not int or key not in (0, 1):
                    raise schema(f"seal-request.options has unknown key {key!r}")
                if key == 0:
                    id32(item, "seal-request.options.expected-state-hash")
                else:
                    expect_uint(item, "seal-request.options.expected-cursor")
        return
    if tag == 22:
        expect_literal(payload, None, "frame lineage-request payload")
        return
    if tag == 23:
        items = expect_array(payload, None, "scope-lineage.payload")
        if len(items) not in (2, 3):
            raise schema(f"scope-lineage.payload must have 2 or 3 elements, found {len(items)}")
        for link_index, link_label in ((0, "predecessor"), (1, "seal")):
            link = items[link_index]
            if link is None:
                continue
            fields = expect_array(link, 4, f"scope-lineage.{link_label}")
            id16(fields[0], f"scope-lineage.{link_label}.document-id")
            id16(fields[1], f"scope-lineage.{link_label}.scope-id")
            id32(fields[2], f"scope-lineage.{link_label}.state-hash")
            heads = expect_array(fields[3], None, f"scope-lineage.{link_label}.heads")
            for head_index, head in enumerate(heads):
                id32(head, f"scope-lineage.{link_label}.heads[{head_index}]")
            if any(earlier >= later for earlier, later in zip(heads, heads[1:])):
                raise schema(f"scope-lineage.{link_label}.heads must be strictly ascending and unique")
        if len(items) == 3 and items[2] is not None:
            expect_bytes(items[2], "scope-lineage.successor-id-map")
        return
    if tag == 24:
        items = expect_min_array(payload, 1, "plan-reapply-request.payload")
        kind = items[0]
        if type(kind) is not int or kind not in (0, 1):
            raise schema(f"plan-reapply-request has unknown kind {kind!r}")
        expect_array(payload, 2, "plan-reapply-request.payload")
        entries = expect_array(items[1], None, "plan-reapply-request.items")
        for position, entry in enumerate(entries):
            expect_bytes(entry, f"plan-reapply-request.items[{position}]")
        return
    if tag == 25:
        items = expect_array(payload, 1, "plan-reapply-response.payload")
        expect_bytes(items[0], "plan-reapply-response.plan-bytes")
        return
    if tag == 26:
        items = expect_array(payload, None, "conditional-change-batch.payload")
        if len(items) not in (2, 3):
            raise schema(
                f"conditional-change-batch.payload must have 2 or 3 elements, found {len(items)}"
            )
        changes = expect_min_array(items[0], 1, "conditional-change-batch.changes")
        for position, change in enumerate(changes):
            expect_bytes(change, f"conditional-change-batch.changes[{position}]")
        preconditions = expect_min_array(items[1], 1, "conditional-change-batch.preconditions")
        if len(preconditions) > MAX_HOST_PRECONDITIONS:
            raise schema(
                f"conditional-change-batch holds at most {MAX_HOST_PRECONDITIONS} preconditions"
            )
        for position, precondition in enumerate(preconditions):
            check_host_precondition(precondition, f"conditional-change-batch.preconditions[{position}]")
        if len(items) == 3:
            op_id = expect_text(items[2], "conditional-change-batch.client-operation-id")
            if not (1 <= len(op_id.encode("utf-8")) <= 128):
                raise schema("conditional-change-batch.client-operation-id must be 1..128 bytes")
        return
    if tag == 27:
        items = expect_array(payload, None, "feed-subscribe.payload")
        if len(items) not in (3, 4):
            raise schema(f"feed-subscribe.payload must have 3 or 4 elements, found {len(items)}")
        if items[0] is not None:
            expect_uint(items[0], "feed-subscribe.after-cursor")
        if type(items[1]) is not int or items[1] not in (0, 1):
            raise schema("feed-subscribe.mode must be 0 or 1")
        max_batch = expect_uint(items[2], "feed-subscribe.max-batch-changes")
        if not (1 <= max_batch <= 1024):
            raise schema("feed-subscribe.max-batch-changes must be 1..1024")
        if len(items) == 4 and items[3] is not None:
            id16(items[3], "feed-subscribe.expected-log-id")
        return
    if tag == 28:
        items = expect_array(payload, None, "feed-batch.payload")
        if len(items) not in (4, 5):
            raise schema(f"feed-batch.payload must have 4 or 5 elements, found {len(items)}")
        entries = expect_array(items[0], None, "feed-batch.entries")
        for position, entry in enumerate(entries):
            _check_feed_entry(entry, f"feed-batch.entries[{position}]")
        expect_uint(items[1], "feed-batch.next-cursor")
        expect_bool(items[2], "feed-batch.caught-up")
        id32(items[3], "feed-batch.kernel-state-hash")
        if len(items) == 5 and items[4] is not None:
            id16(items[4], "feed-batch.log-id")
        return
    if tag == 29:
        items = expect_array(payload, None, "feed-cursor-expired.payload")
        if len(items) not in (3, 4):
            raise schema(
                f"feed-cursor-expired.payload must have 3 or 4 elements, found {len(items)}"
            )
        expect_uint(items[0], "feed-cursor-expired.pruned-through-cursor")
        expect_uint(items[1], "feed-cursor-expired.latest-cursor")
        id32(items[2], "feed-cursor-expired.kernel-state-hash")
        if len(items) == 4 and items[3] is not None:
            id16(items[3], "feed-cursor-expired.log-id")
        return
    if tag == 30:
        expect_literal(payload, None, "frame feed-unsubscribe payload")
        return
    if tag == 31:
        items = expect_array(payload, None, "read-stream-start.payload")
        if len(items) not in (3, 6):
            raise schema(
                f"read-stream-start.payload must have 3 or 6 elements, found {len(items)}"
            )
        id32(items[0], "read-stream-start.kernel-state-hash")
        total_bytes = expect_uint(items[1], "read-stream-start.total-bytes")
        if total_bytes < 1 or total_bytes > U64_MAX:
            raise schema("read-stream-start.total-bytes must be at least 1")
        id32(items[2], "read-stream-start.view-sha256")
        if len(items) == 6:
            if items[3] is not None:
                expect_uint(items[3], "read-stream-start.ingest-cursor")
            if items[4] is not None:
                id16(items[4], "read-stream-start.log-id")
            if items[5] is not None:
                expect_uint(items[5], "read-stream-start.global-feed-cursor")
        return
    if tag == 32:
        items = expect_array(payload, 3, "read-stream-chunk.payload")
        expect_uint(items[0], "read-stream-chunk.offset")
        data = expect_bytes(items[1], "read-stream-chunk.data")
        if not (1 <= len(data) <= 16_777_216):
            raise schema("read-stream-chunk.data must be 1..16777216 bytes")
        expect_bool(items[2], "read-stream-chunk.done")
        return
    if tag == 33:
        items = expect_array(payload, 5, "bulk-command-start.payload")
        expect_uint(items[0], "bulk-command-start.upload-id")
        total_bytes = expect_uint(items[1], "bulk-command-start.total-bytes")
        if total_bytes < 1 or total_bytes > U64_MAX:
            raise schema("bulk-command-start.total-bytes must be at least 1")
        id32(items[2], "bulk-command-start.sha256")
        expect_bool(items[3], "bulk-command-start.undoable")
        if items[4] is not None:
            expect_text(items[4], "bulk-command-start.undo-group")
        return
    if tag == 34:
        items = expect_array(payload, 4, "bulk-command-chunk.payload")
        expect_uint(items[0], "bulk-command-chunk.upload-id")
        expect_uint(items[1], "bulk-command-chunk.offset")
        data = expect_bytes(items[2], "bulk-command-chunk.data")
        if not (1 <= len(data) <= 16_777_216):
            raise schema("bulk-command-chunk.data must be 1..16777216 bytes")
        expect_bool(items[3], "bulk-command-chunk.done")
        return
    if tag == 35:
        items = expect_array(payload, 1, "bulk-command-commit.payload")
        expect_uint(items[0], "bulk-command-commit.upload-id")
        return
    if tag == 36:
        items = expect_array(payload, None, "change-group-start.payload")
        if len(items) not in (3, 4, 5):
            raise schema(
                f"change-group-start.payload must have 3, 4, or 5 elements, found {len(items)}"
            )
        id16(items[0], "change-group-start.group-id")
        total_changes = expect_uint(items[1], "change-group-start.total-changes")
        if total_changes < 1 or total_changes > U64_MAX:
            raise schema("change-group-start.total-changes must be at least 1")
        total_bytes = expect_uint(items[2], "change-group-start.total-bytes")
        if total_bytes < 1 or total_bytes > U64_MAX:
            raise schema("change-group-start.total-bytes must be at least 1")
        if len(items) >= 4 and items[3] is not None:
            preconditions = expect_min_array(items[3], 1, "change-group-start.preconditions")
            if len(preconditions) > MAX_HOST_PRECONDITIONS:
                raise schema(
                    f"change-group-start holds at most {MAX_HOST_PRECONDITIONS} preconditions"
                )
            for position, precondition in enumerate(preconditions):
                check_host_precondition(
                    precondition, f"change-group-start.preconditions[{position}]"
                )
        if len(items) == 5:
            op_id = expect_text(items[4], "change-group-start.client-operation-id")
            if not (1 <= len(op_id.encode("utf-8")) <= 128):
                raise schema("change-group-start.client-operation-id must be 1..128 bytes")
        return
    if tag == 37:
        items = expect_array(payload, 4, "change-group-chunk.payload")
        id16(items[0], "change-group-chunk.group-id")
        expect_uint(items[1], "change-group-chunk.index")
        changes = expect_min_array(items[2], 1, "change-group-chunk.changes")
        for position, change in enumerate(changes):
            expect_bytes(change, f"change-group-chunk.changes[{position}]")
        expect_bool(items[3], "change-group-chunk.done")
        return
    if tag == 38:
        items = expect_array(payload, 1, "change-group-commit.payload")
        id16(items[0], "change-group-commit.group-id")
        return
    if tag == 39:
        items = expect_min_array(payload, 1, "checkpoint-request.payload")
        kind = items[0]
        if type(kind) is not int:
            raise schema("checkpoint-request.kind must be an integer")
        if kind == 0:
            expect_array(payload, 2, "checkpoint-request.create")
            expect_text(items[1], "checkpoint-request.label")
            return
        if kind == 1:
            expect_array(payload, 1, "checkpoint-request.list")
            return
        if kind == 2:
            expect_array(payload, 2, "checkpoint-request.delete")
            id16(items[1], "checkpoint-request.checkpoint-id")
            return
        raise schema(f"checkpoint-request has unknown kind {kind!r}")
    if tag == 40:
        items = expect_min_array(payload, 1, "checkpoint-response.payload")
        kind = items[0]
        if type(kind) is not int:
            raise schema("checkpoint-response.kind must be an integer")
        if kind == 0:
            expect_array(payload, 2, "checkpoint-response.created")
            _check_checkpoint_metadata(items[1], "checkpoint-response.metadata")
            return
        if kind == 1:
            expect_array(payload, 2, "checkpoint-response.list")
            entries = expect_array(items[1], None, "checkpoint-response.entries")
            for position, entry in enumerate(entries):
                _check_checkpoint_metadata(entry, f"checkpoint-response.entries[{position}]")
            return
        if kind == 2:
            expect_array(payload, 3, "checkpoint-response.deleted")
            id16(items[1], "checkpoint-response.checkpoint-id")
            expect_bool(items[2], "checkpoint-response.deleted")
            return
        raise schema(f"checkpoint-response has unknown kind {kind!r}")
    if tag == 41:
        items = expect_array(payload, None, "seal-from-checkpoint-request.payload")
        if len(items) not in (3, 4):
            raise schema(
                f"seal-from-checkpoint-request.payload must have 3 or 4 elements, found {len(items)}"
            )
        id16(items[0], "seal-from-checkpoint-request.checkpoint-id")
        id16(items[1], "seal-from-checkpoint-request.successor-document-id")
        id16(items[2], "seal-from-checkpoint-request.successor-scope-id")
        if len(items) == 4:
            options = items[3]
            if not isinstance(options, CborMap):
                raise schema("seal-from-checkpoint-request.options must be a map")
            for key, item in options.items:
                if type(key) is not int or key not in (0, 1, 2):
                    raise schema(f"seal-from-checkpoint-request.options has unknown key {key!r}")
                if key == 0:
                    id32(item, "seal-from-checkpoint-request.options.expected-state-hash")
                elif key == 1:
                    expect_uint(item, "seal-from-checkpoint-request.options.expected-cursor")
                else:
                    id16(item, "seal-from-checkpoint-request.options.source-scope-id")
        return
    if tag == 42:
        items = expect_array(payload, 8, "undo-mark-response.payload")
        expect_uint(items[0], "undo-mark-response.mark-id")
        expect_uint(items[1], "undo-mark-response.undo-depth")
        expect_uint(items[2], "undo-mark-response.redo-depth")
        change_ids = expect_array(items[3], None, "undo-mark-response.change-ids")
        for position, change_id in enumerate(change_ids):
            id32(change_id, f"undo-mark-response.change-ids[{position}]")
        id32(items[4], "undo-mark-response.kernel-state-hash")
        expect_bytes(items[5], "undo-mark-response.patches")
        expect_bool(items[6], "undo-mark-response.can-undo")
        expect_bool(items[7], "undo-mark-response.can-redo")
        return
    if tag == 43:
        expect_literal(payload, None, "frame successor-id-map-request payload")
        return
    if tag == 44:
        items = expect_array(payload, 4, "successor-id-map-response.payload")
        id32(items[0], "successor-id-map-response.sealed-state-hash")
        id16(items[1], "successor-id-map-response.successor-document-id")
        id16(items[2], "successor-id-map-response.successor-scope-id")
        expect_bytes(items[3], "successor-id-map-response.map-bytes")
        return
    if tag == 45:
        items = expect_array(payload, 5, "multi-feed-subscribe.payload")
        if items[0] is not None:
            expect_uint(items[0], "multi-feed-subscribe.after-cursor")
        if type(items[1]) is not int or items[1] not in (0, 1):
            raise schema("multi-feed-subscribe.mode must be 0 or 1")
        max_batch = expect_uint(items[2], "multi-feed-subscribe.max-batch-events")
        if not (1 <= max_batch <= 1024):
            raise schema("multi-feed-subscribe.max-batch-events must be 1..1024")
        if items[3] is not None:
            id16(items[3], "multi-feed-subscribe.expected-log-id")
        if items[4] is not None:
            docs = expect_array(items[4], None, "multi-feed-subscribe.document-filter")
            for position, doc in enumerate(docs):
                id16(doc, f"multi-feed-subscribe.document-filter[{position}]")
        return
    if tag == 46:
        items = expect_array(payload, 4, "multi-feed-batch.payload")
        events = expect_array(items[0], None, "multi-feed-batch.events")
        for position, event in enumerate(events):
            _check_multi_feed_event(event, f"multi-feed-batch.events[{position}]")
        expect_uint(items[1], "multi-feed-batch.next-cursor")
        expect_bool(items[2], "multi-feed-batch.caught-up")
        id16(items[3], "multi-feed-batch.log-id")
        return
    if tag == 47:
        items = expect_array(payload, 3, "multi-feed-cursor-expired.payload")
        expect_uint(items[0], "multi-feed-cursor-expired.pruned-through-cursor")
        expect_uint(items[1], "multi-feed-cursor-expired.latest-cursor")
        id16(items[2], "multi-feed-cursor-expired.log-id")
        return
    if tag == 48:
        expect_literal(payload, None, "frame multi-feed-unsubscribe payload")
        return
    raise schema(f"frame has unhandled tag {tag}")


def _check_change_attribution(value: Any, what: str) -> None:
    items = expect_array(value, 3, what)
    for idx, label in ((0, "principal-id"), (1, "origin"), (2, "acting-for")):
        if items[idx] is not None:
            expect_text(items[idx], f"{what}.{label}")


def _check_multi_feed_event(value: Any, what: str) -> None:
    items = expect_min_array(value, 1, what)
    kind = items[0]
    if type(kind) is not int:
        raise schema(f"{what}.kind must be an integer")
    if kind == 0:
        expect_array(value, 11, f"{what}.change")
        expect_uint(items[1], f"{what}.global-cursor")
        id16(items[2], f"{what}.document-id")
        id16(items[3], f"{what}.scope-id")
        expect_uint(items[4], f"{what}.ingest-cursor")
        id32(items[5], f"{what}.change-id")
        id16(items[6], f"{what}.actor-id")
        check_actor_sequence(items[7], f"{what}.actor-sequence")
        id16(items[8], f"{what}.transaction-id")
        if items[9] is not None:
            expect_bytes(items[9], f"{what}.canonical-bytes")
        if items[10] is not None:
            _check_change_attribution(items[10], f"{what}.attribution")
        return
    if kind == 1:
        expect_array(value, 9, f"{what}.scope-sealed")
        expect_uint(items[1], f"{what}.global-cursor")
        id16(items[2], f"{what}.document-id")
        id16(items[3], f"{what}.scope-id")
        expect_uint(items[4], f"{what}.sealed-ingest-cursor")
        id16(items[5], f"{what}.successor-document-id")
        id16(items[6], f"{what}.successor-scope-id")
        if items[7] is not None:
            id32(items[7], f"{what}.sealed-state-hash")
        expect_bool(items[8], f"{what}.is-checkpoint-restore")
        return
    if kind == 2:
        expect_array(value, 5, f"{what}.scope-purged")
        expect_uint(items[1], f"{what}.global-cursor")
        id16(items[2], f"{what}.document-id")
        id16(items[3], f"{what}.scope-id")
        if type(items[4]) is not int or items[4] not in (0, 1):
            raise schema(f"{what}.purge-mode must be 0 or 1")
        return
    raise schema(f"{what} has unknown kind {kind!r}")


def _check_feed_entry(value: Any, what: str) -> None:
    items = expect_array(value, None, what)
    if len(items) not in (6, 7):
        raise schema(f"{what} must have 6 or 7 elements, found {len(items)}")
    expect_uint(items[0], f"{what}.ingest-cursor")
    id32(items[1], f"{what}.change-id")
    id16(items[2], f"{what}.actor-id")
    check_actor_sequence(items[3], f"{what}.actor-sequence")
    id16(items[4], f"{what}.transaction-id")
    if items[5] is not None:
        expect_bytes(items[5], f"{what}.canonical-bytes")
    if len(items) == 7 and items[6] is not None:
        _check_change_attribution(items[6], f"{what}.attribution")


def _check_checkpoint_metadata(value: Any, what: str) -> None:
    # checkpoint-metadata = [checkpoint-id, snapshot-generation: uint, kernel-state-hash,
    #   ingest-cursor: uint, label: tstr, created-by: (tstr / null), created-at-unix-secs: uint]
    items = expect_array(value, 7, what)
    id16(items[0], f"{what}.checkpoint-id")
    expect_uint(items[1], f"{what}.snapshot-generation")
    id32(items[2], f"{what}.kernel-state-hash")
    expect_uint(items[3], f"{what}.ingest-cursor")
    expect_text(items[4], f"{what}.label")
    if items[5] is not None:
        expect_text(items[5], f"{what}.created-by")
    expect_uint(items[6], f"{what}.created-at-unix-secs")


def check_frame(value: Any, supported_versions: Sequence[int] = (FRAME_VERSION,)) -> int:
    """Validate a decoded sync-protocol frame; returns its frame tag."""

    version = frame_protocol_version(value)
    if type(version) is int and version not in supported_versions:
        raise Reject("version", "UnsupportedArtifactVersion", f"protocol_version {version}")
    envelope = expect_map(value, FRAME_ENVELOPE_KEYS, "frame")
    expect_literal(envelope.get("protocol_version"), FRAME_VERSION, "frame.protocol_version")
    tag = envelope.get("frame_type")
    if type(tag) is not int or tag not in FRAME_TAGS:
        raise schema(f"frame has unknown frame_type {tag!r}")
    id16(envelope.get("session_id"), "frame.session_id")
    id16(envelope.get("document_id"), "frame.document_id")
    scope = envelope.get("scope_id")
    if scope is not None:
        id16(scope, "frame.scope_id")
    request = envelope.get("request_id")
    if request is not None:
        expect_uint(request, "frame.request_id")
    checksum = envelope.get("checksum")
    if checksum is not None:
        expect_bytes(checksum, "frame.checksum")
    _check_frame_payload(tag, envelope.get("payload"))
    return tag


# ---------------------------------------------------------------------------
# Standalone text-anchor 1


def check_anchor_version(artifact_version: int, supported: Sequence[int] = (1,)) -> None:
    """decode_text_anchor checks the version before it decodes any bytes."""

    if artifact_version not in supported:
        raise Reject("version", "UnsupportedArtifactVersion", f"text-anchor {artifact_version}")


def check_standalone_anchor(value: Any, artifact_version: int, supported: Sequence[int] = (1,)) -> None:
    check_anchor_version(artifact_version, supported)
    check_text_anchor(value, "text-anchor")


# ---------------------------------------------------------------------------
# canonical-state 4 and snapshot-blob 4


# ---------------------------------------------------------------------------
# canonical-state 4 and snapshot-blob 4: decode-path admission
#
# The stages below follow the order of collab-snapshot decode (from_snapshot_fields
# and validate_decoded_dependency_topology) so that the first failing rule is the
# same rule Rust reports. Each rule maps to the Rust error or SnapshotInvariant
# class named in its comment. ChangeIdentityReuse is reached only by the
# in-memory RequiresValidation path; from canonical bytes Rust reports Structural
# for a duplicate change identity, and this module does the same.

CANONICAL_STATE_EPOCH = 4
SNAPSHOT_FORMAT_VERSION = 4
# SPEC-002 section 15: maximum frontier heads and operations per change.
MAX_FRONTIER_HEADS = 256
MAX_DIRECT_DEPENDENCIES = 256
MAX_OPERATIONS_PER_CHANGE = 4096
CANONICAL_STATE_KEYS = (
    "actor_max",
    "canonical_state_epoch",
    "component_placement",
    "component_registry",
    "components",
    "comments",
    "document_id",
    "heads",
    "quarantined",
    "root_owned_resources",
    "scope_id",
    "texts",
)
CANONICAL_STATE_OPTIONAL_KEYS = ("scope_policy",)
SNAPSHOT_KEYS = ("actor_clock", "canonical_state", "canonical_state_epoch", "snapshot_format_version")


def _invalid(invariant: str, detail: str = "") -> Reject:
    """InvalidSnapshot(invariant), the Rust CollabError::InvalidSnapshot class."""

    return Reject("semantic", "InvalidSnapshot", detail or invariant, invariant=invariant)


def _structural(detail: str) -> Reject:
    return Reject("semantic", "Structural", detail)


def _kernel(error: str, detail: str = "") -> Reject:
    return Reject("semantic", error, detail)


def op_key(operation_id: Any) -> Tuple[bytes, int, int]:
    """OperationId ordering: (actor, sequence, index)."""

    return (operation_id[0], operation_id[1], operation_id[2])


# Registry state, component definitions, and envelopes (ADR-0022 decisions 4 and 6).
#
# The definition grammar is the CDDL component-definition-v1 and value-schema rules
# of schemas/wire-protocol.cddl. Shape failures are schema rejections. The decidable
# rules of ADR-0022 rule R-f (steps 1 to 4 and the limits) are semantic rejections
# named with the code strings that collab-types reports. Steps 7 and 8 need the
# generic command table and the per-profile shapes of decision 5, which RM4.5 brings.

MAX_MANIFEST_BYTES = 64 * 1024
# Definitions per effective registry (ADR-0022 decision 8.5, rule B-4), refused at snapshot admission.
MAX_DEFINITIONS = 1024
# Components per scope by lifecycle (ADR-0022 decision 8.5, rule B-4): the components in state Attached or
# Detached (live), and the components in state Tombstoned, each against its own budget at snapshot
# admission. The placement log has no cap: it is bounded by the snapshot bytes and values only.
MAX_LIVE_COMPONENTS = 65_536
MAX_TOMBSTONED_COMPONENTS = 65_536
COMPONENT_BUDGETS = (MAX_LIVE_COMPONENTS, MAX_TOMBSTONED_COMPONENTS)
MAX_FIELDS = 256
MAX_SLOTS = 32
# ADR-0023 decision 2 fixes the only slot family prefix.
SLOT_FAMILY_PREFIX = "cell"
MAX_COMMANDS = 64
MAX_CAPABILITIES = 64
MAX_SLOT_ALLOWED = 64
MAX_SCOPE_POLICY_ITEMS = 64
MAX_SCOPE_ROOT_MAX = 65_536
PROTECTED_ACTIONS = ("create", "attach", "move", "detach", "tombstone", "restore", "set_field")
MAX_TYPE_ID_BYTES = 128
MAX_FIELD_NAME_BYTES = 64
MAX_VALUE_BOUND = 65_536
MAX_KEY_BOUND = 512
TYPE_ID_PATTERN = re.compile(r"[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+")
ANCHOR_FAMILIES = ("text_point", "text_range")
DEFINITION_KEYS = (
    "anchors",
    "capabilities",
    "commands",
    "fields",
    "manifest_format",
    "migration_policy",
    "schema_version",
    "slots",
    "state_profile",
    "type_id",
)
DEFINITION_OPTIONAL_KEYS = ("root_placeable",)
# kind -> (required keys besides "type", optional keys besides "type")
VALUE_SCHEMA_KINDS: Dict[str, Tuple[Tuple[str, ...], Tuple[str, ...]]] = {
    "null": ((), ()),
    "bool": ((), ()),
    "int": ((), ("min", "max")),
    "text": ((), ("max_bytes", "enum", "format")),
    "bytes": ((), ("exact_size", "max_bytes")),
    "array": (("items",), ("max_items",)),
    "record": (("fields",), ("open",)),
    "one_of": (("options",), ()),
    "any": ((), ()),
}
# The closed text formats of ADR-0023 decision 4, as the ADR states them.
_DECIMAL = r"(0|[1-9][0-9]*)(\.[0-9]*[1-9])?"
_NONZERO_DECIMAL = r"(0\.[0-9]*[1-9]|[1-9][0-9]*(\.[0-9]*[1-9])?)"
TEXT_FORMAT_PATTERNS = {
    "decimal": re.compile(_DECIMAL),
    "positive_decimal": re.compile(_NONZERO_DECIMAL),
    "signed_decimal": re.compile("-?" + _NONZERO_DECIMAL),
    "decimal_percent": re.compile(_DECIMAL + "%"),
    "ascii": re.compile(r"[\x20-\x7e]{1,64}"),
    "ascii_token": re.compile(r"[\x21-\x7e]{1,64}"),
}


def text_matches_format(name: str, text: str) -> bool:
    pattern = TEXT_FORMAT_PATTERNS.get(name)
    return pattern is not None and pattern.fullmatch(text) is not None


_OFFICIAL_STATE: Optional[Dict[str, Any]] = None


def _definition_error(detail: str) -> Reject:
    return _kernel("InvalidComponentDefinition", detail)


def official_state() -> Dict[str, Any]:
    """The hashes of O, recomputed from the official file (rules R-a and R-b)."""

    global _OFFICIAL_STATE
    if _OFFICIAL_STATE is None:
        registry = _official.load(_CONTRACT)
        by_hash: Dict[bytes, Dict[str, Any]] = {}
        for definition in registry.definitions:
            digest = _DOMAINS.sha256("component-definition-hash", encode(definition))
            by_hash[digest] = {
                "type_id": definition.get("type_id"),
                "version": definition.get("schema_version"),
                "profile": definition.get("state_profile"),
                "fields": definition.get("fields"),
                "capabilities": list(definition.get("capabilities")),
            }
        _OFFICIAL_STATE = {
            "hashes": sorted(by_hash),
            "by_hash": by_hash,
            "sha256": registry.sha256,
            "profiles": registry.profiles,
            "keys": registry.keys,
            "definitions": list(registry.definitions),
        }
    return _OFFICIAL_STATE


def _check_definition_key(value: Any, what: str) -> None:
    fields = expect_map(value, ("schema_version", "type_id"), what)
    expect_text(fields.get("type_id"), f"{what}.type_id")
    version = expect_uint(fields.get("schema_version"), f"{what}.schema_version")
    check_range(version, 1, U32_MAX, f"{what}.schema_version")


def _check_definition_key_semantics(value: Any, what: str) -> None:
    type_id = value.get("type_id")
    if not isinstance(type_id, str):
        raise schema(f"{what}.type_id must be a text string")
    _check_type_id(type_id, f"{what}.type_id")


def _check_type_id(value: str, what: str) -> str:
    """The type identifier grammar of ADR-0022 rule R-f step 3, also used for capabilities."""

    try:
        encoded = value.encode("ascii", "strict")
    except UnicodeEncodeError:
        raise _definition_error(f"{what} is not ASCII") from None
    if not 1 <= len(encoded) <= MAX_TYPE_ID_BYTES or TYPE_ID_PATTERN.fullmatch(value) is None:
        raise _definition_error(f"{what} is outside the type identifier grammar")
    return value


def _check_capability_id(value: str, what: str) -> str:
    """Capability identifier grammar (ADR-0028 + Decision D5): valid type_id grammar, and any
    `core.*` capability must belong to the closed official `core.*` capability set declared in O."""

    _check_type_id(value, what)
    if value.startswith("core.") and value not in _official.OFFICIAL_CORE_CAPABILITIES:
        raise _definition_error(f"{what} uses an undeclared core.* capability identifier: {value!r}")
    return value


def _check_operation_field_name(value: Any, what: str) -> None:
    """field-name = tstr .size (1..64) (wire-protocol.cddl), in operations 129 and 130."""

    text = expect_text(value, what)
    if not 1 <= len(text.encode("utf-8", "strict")) <= 64:
        raise schema(f"{what} must be 1 to 64 bytes")


def _check_operation_name_map(value: Any, what: str, check: Callable[[Any, str], None]) -> None:
    """A map from field names to values, with no duplicate key (operations 129)."""

    if not isinstance(value, CborMap):
        raise schema(f"{what} must be a map")
    seen: set = set()
    for key, item in value.items:
        _check_operation_field_name(key, f"{what}.key")
        if key in seen:
            raise schema(f"{what} repeats a key")
        seen.add(key)
        check(item, f"{what}.{key}")


def _check_component_reference(value: Any, what: str) -> None:
    # component-reference = [target-scope: scope-id, target-component: component-id]
    items = expect_array(value, 2, what)
    id16(items[0], f"{what}.target-scope")
    id16(items[1], f"{what}.target-component")


_SLOT_IDENTIFIER = re.compile(r"[a-z][a-z0-9_]{0,63}")


def _check_slot_identifier(value: Any, what: str) -> None:
    """The plain slot grammar: a lowercase letter, then lowercase letters, digits, and underscores, at most
    64 bytes. A family member name `<prefix>:<32 hex digits>` is a placement target, never a slot name
    of a manifest."""

    text = expect_text(value, what)
    if _SLOT_IDENTIFIER.fullmatch(text) is None:
        raise _definition_error(f"{what} {text!r} is not a plain slot identifier")


def _check_field_name(value: Any, what: str) -> None:
    text = expect_text(value, what)
    size = len(text.encode("utf-8", "strict"))
    if not 1 <= size <= MAX_FIELD_NAME_BYTES:
        raise _definition_error(f"{what} is {size} bytes, outside 1..{MAX_FIELD_NAME_BYTES}")


def _check_bound(value: Any, what: str, maximum: int) -> None:
    number = expect_uint(value, what)
    if number > maximum:
        raise _definition_error(f"{what} is {number}, above {maximum}")


def check_value_schema(value: Any, what: str) -> None:
    """The closed value-schema grammar (ADR-0022 decision 4; CDDL value-schema)."""

    if not isinstance(value, CborMap):
        raise schema(f"{what} must be a map")
    for key in value.keys():
        if not isinstance(key, str):
            raise schema(f"{what} has a non-text key")
    if value.find("type") is None:
        raise schema(f"{what} must name its type")
    kind = value.get("type")
    if not isinstance(kind, str):
        raise schema(f"{what}.type must be a text string")
    if kind not in VALUE_SCHEMA_KINDS:
        raise _definition_error(f"{what} names value schema type {kind!r}, outside the closed grammar")
    required, optional = VALUE_SCHEMA_KINDS[kind]
    allowed = ("type",) + required + optional
    for key in value.keys():
        if key not in allowed:
            raise _definition_error(f"{what} has key {key!r}, which the {kind} schema does not allow")
    for key in required:
        if value.find(key) is None:
            raise _definition_error(f"{what} lacks the {key} key of the {kind} schema")
    if kind == "int":
        for key in ("min", "max"):
            if value.find(key) is not None:
                check_i64(value.get(key), f"{what}.{key}")
    elif kind == "text":
        if value.find("max_bytes") is not None:
            _check_bound(value.get("max_bytes"), f"{what}.max_bytes", MAX_VALUE_BOUND)
        if value.find("enum") is not None:
            for index, option in enumerate(expect_min_array(value.get("enum"), 1, f"{what}.enum")):
                expect_text(option, f"{what}.enum[{index}]")
        if value.find("format") is not None:
            text_format = expect_text(value.get("format"), f"{what}.format")
            if text_format not in TEXT_FORMAT_PATTERNS:
                raise schema(f"{what}.format is not one of the closed text formats")
    elif kind == "bytes":
        if value.find("exact_size") is not None:
            expect_uint(value.get("exact_size"), f"{what}.exact_size")
        if value.find("max_bytes") is not None:
            _check_bound(value.get("max_bytes"), f"{what}.max_bytes", MAX_VALUE_BOUND)
    elif kind == "array":
        check_value_schema(value.get("items"), f"{what}.items")
        if value.find("max_items") is not None:
            _check_bound(value.get("max_items"), f"{what}.max_items", MAX_VALUE_BOUND)
    elif kind == "record":
        fields = value.get("fields")
        if not isinstance(fields, CborMap):
            raise schema(f"{what}.fields must be a map")
        for key, field in fields.items:
            expect_text(key, f"{what}.fields key")
            if not isinstance(field, CborMap):
                raise schema(f"{what}.fields.{key} must be a map")
            expect_map(field, ("optional", "schema"), f"{what}.fields.{key}")
            check_value_schema(field.get("schema"), f"{what}.fields.{key}.schema")
            expect_bool(field.get("optional"), f"{what}.fields.{key}.optional")
        if value.find("open") is not None and value.get("open") is not True:
            raise _definition_error(f"{what}.open must be true when present")
    elif kind == "one_of":
        for index, option in enumerate(expect_min_array(value.get("options"), 2, f"{what}.options")):
            check_value_schema(option, f"{what}.options[{index}]")


def check_key_schema(value: Any, what: str) -> None:
    """key-schema = { type: "text", max_bytes: uint .le 512 } (CDDL)."""

    fields = expect_map(value, ("max_bytes", "type"), what)
    expect_literal(fields.get("type"), "text", f"{what}.type")
    _check_bound(fields.get("max_bytes"), f"{what}.max_bytes", MAX_KEY_BOUND)


def _expect_map_with_optional(
    value: Any, required: Sequence[str], optional: Sequence[str], what: str
) -> CborMap:
    """Closed map with required keys and optional keys; rejects non-text or unknown keys."""

    if not isinstance(value, CborMap):
        raise schema(f"{what} must be a map")
    names: List[str] = []
    for key in value.keys():
        if not isinstance(key, str):
            raise schema(f"{what} has a non-text key")
        names.append(key)
    req_set = set(required)
    opt_set = set(optional)
    present_set = set(names)
    if not req_set.issubset(present_set) or not present_set.issubset(req_set | opt_set):
        raise schema(
            f"{what} must have keys {sorted(req_set)} and optional {sorted(opt_set)}, found {sorted(present_set)}"
        )
    return value


def _check_component_field(value: Any, what: str) -> None:
    """component-field shape (CDDL): kinds, state classes, and policies."""

    if not isinstance(value, CborMap):
        raise schema(f"{what} must be a map")
    kind = value.get("kind")
    if kind == "owned_resource":
        _expect_map_with_optional(
            value,
            ("kind", "primitive", "required", "state_class", "text_policy"),
            ("allowed_marks", "allowed_inlines"),
            what,
        )
        expect_literal(value.get("state_class"), "replicated", f"{what}.state_class")
        expect_literal(value.get("primitive"), "RText", f"{what}.primitive")
        expect_bool(value.get("required"), f"{what}.required")
        if value.get("text_policy") not in ("rich", "plain"):
            raise schema(f"{what}.text_policy must be rich or plain")
        if value.find("allowed_marks") is not None:
            for index, mark_key in enumerate(expect_array(value.get("allowed_marks"), None, f"{what}.allowed_marks")):
                expect_text(mark_key, f"{what}.allowed_marks[{index}]")
        if value.find("allowed_inlines") is not None:
            for index, inline_kind in enumerate(expect_array(value.get("allowed_inlines"), None, f"{what}.allowed_inlines")):
                expect_text(inline_kind, f"{what}.allowed_inlines[{index}]")
        return
    if kind == "profile_state":
        _expect_map_with_optional(
            value,
            ("immutable", "kind", "required", "state_class", "value_schema"),
            ("unique_among_siblings",),
            what,
        )
        expect_literal(value.get("state_class"), "replicated", f"{what}.state_class")
        expect_bool(value.get("required"), f"{what}.required")
        expect_bool(value.get("immutable"), f"{what}.immutable")
        if not isinstance(value.get("value_schema"), CborMap):
            raise schema(f"{what}.value_schema must be a map")
        if value.find("unique_among_siblings") is not None:
            expect_bool(value.get("unique_among_siblings"), f"{what}.unique_among_siblings")
        return
    if kind == "profile_map":
        expect_map(value, ("key_schema", "kind", "required", "state_class", "value_schema"), what)
        expect_literal(value.get("state_class"), "replicated", f"{what}.state_class")
        expect_literal(value.get("required"), False, f"{what}.required")
        if not isinstance(value.get("key_schema"), CborMap) or not isinstance(value.get("value_schema"), CborMap):
            raise schema(f"{what} key_schema and value_schema must be maps")
        return
    if kind == "reference":
        expect_map(
            value,
            ("immutable", "integrity", "kind", "required", "scope_policy", "state_class", "target_definitions"),
            what,
        )
        expect_literal(value.get("state_class"), "replicated", f"{what}.state_class")
        if value.get("integrity") not in ("strong_local", "soft_loadable"):
            raise schema(f"{what}.integrity is not a known policy")
        if value.get("scope_policy") not in ("same_scope", "same_document"):
            raise schema(f"{what}.scope_policy is not a known policy")
        expect_bool(value.get("required"), f"{what}.required")
        expect_bool(value.get("immutable"), f"{what}.immutable")
        targets = expect_min_array(value.get("target_definitions"), 1, f"{what}.target_definitions")
        for index, target in enumerate(targets):
            _check_definition_key(target, f"{what}.target_definitions[{index}]")
        return
    if kind == "local":
        expect_map(value, ("kind", "required", "state_class"), what)
        if value.get("state_class") not in ("derived", "user_scoped", "presence"):
            raise schema(f"{what}.state_class is not a known local class")
        expect_bool(value.get("required"), f"{what}.required")
        return
    raise schema(f"{what}.kind is not a known field kind")


def _check_component_definition_shape(value: Any, what: str) -> None:
    """component-definition-v1 shape (CDDL): keys, types, and literals."""

    if not isinstance(value, CborMap):
        raise schema(f"{what} must be a map")
    names: List[str] = []
    for key in value.keys():
        if not isinstance(key, str):
            raise schema(f"{what} has a non-text key")
        names.append(key)
    required = set(DEFINITION_KEYS)
    if not required.issubset(names) or not set(names).issubset(required | set(DEFINITION_OPTIONAL_KEYS)):
        raise schema(f"{what} must have the keys {sorted(required)}, optionally root_placeable; found {sorted(names)}")
    expect_literal(value.get("manifest_format"), 1, f"{what}.manifest_format")
    expect_text(value.get("type_id"), f"{what}.type_id")
    expect_uint(value.get("schema_version"), f"{what}.schema_version")
    expect_text(value.get("state_profile"), f"{what}.state_profile")
    field_map = value.get("fields")
    if not isinstance(field_map, CborMap):
        raise schema(f"{what}.fields must be a map")
    for key, item in field_map.items:
        expect_text(key, f"{what}.fields key")
        _check_component_field(item, f"{what}.fields.{key}")
    slot_map = value.get("slots")
    if not isinstance(slot_map, CborMap):
        raise schema(f"{what}.slots must be a map")
    for key, slot in slot_map.items:
        expect_text(key, f"{what}.slots key")
        # ADR-0023 decision 2 (slot_family) and ADR-0028 (allowed_capabilities; relaxed allowed_definitions).
        slot_fields = _expect_map_with_optional(
            slot,
            ("allowed_definitions", "max", "min"),
            ("allowed_capabilities", "slot_family"),
            f"{what}.slots.{key}",
        )
        allowed = expect_array(slot_fields.get("allowed_definitions"), None, f"{what}.slots.{key}.allowed")
        for index, definition in enumerate(allowed):
            _check_definition_key(definition, f"{what}.slots.{key}.allowed[{index}]")
        if slot_fields.find("allowed_capabilities") is not None:
            caps = expect_array(slot_fields.get("allowed_capabilities"), None, f"{what}.slots.{key}.allowed_capabilities")
            for index, cap in enumerate(caps):
                expect_text(cap, f"{what}.slots.{key}.allowed_capabilities[{index}]")
        expect_uint(slot_fields.get("min"), f"{what}.slots.{key}.min")
        maximum = slot_fields.get("max")
        if maximum is not None:
            expect_uint(maximum, f"{what}.slots.{key}.max")
        if slot_fields.find("slot_family") is not None:
            rule = expect_map(slot_fields.get("slot_family"), ("key_definition", "key_slot", "prefix"), f"{what}.slots.{key}.slot_family")
            expect_text(rule.get("prefix"), f"{what}.slots.{key}.slot_family.prefix")
            expect_text(rule.get("key_slot"), f"{what}.slots.{key}.slot_family.key_slot")
            _check_definition_key(rule.get("key_definition"), f"{what}.slots.{key}.slot_family.key_definition")
    for index, command in enumerate(expect_array(value.get("commands"), None, f"{what}.commands")):
        command_fields = expect_map(command, ("atomic", "name", "runtime_command"), f"{what}.commands[{index}]")
        expect_text(command_fields.get("name"), f"{what}.commands[{index}].name")
        expect_text(command_fields.get("runtime_command"), f"{what}.commands[{index}].runtime_command")
        expect_literal(command_fields.get("atomic"), True, f"{what}.commands[{index}].atomic")
    for index, anchor in enumerate(expect_array(value.get("anchors"), None, f"{what}.anchors")):
        if expect_text(anchor, f"{what}.anchors[{index}]") not in ANCHOR_FAMILIES:
            raise schema(f"{what}.anchors[{index}] is not an anchor family")
    for index, capability in enumerate(expect_array(value.get("capabilities"), None, f"{what}.capabilities")):
        expect_text(capability, f"{what}.capabilities[{index}]")
    expect_literal(value.get("migration_policy"), "explicit_only", f"{what}.migration_policy")
    if value.find("root_placeable") is not None:
        expect_bool(value.get("root_placeable"), f"{what}.root_placeable")


def _check_field_semantics(field: CborMap, name: str, what: str) -> None:
    _check_field_name(name, f"{what} name")
    kind = field.get("kind")
    if kind == "owned_resource":
        policy = field.get("text_policy")
        has_marks = field.find("allowed_marks") is not None
        has_inlines = field.find("allowed_inlines") is not None
        if policy == "plain" and (has_marks or has_inlines):
            raise _definition_error(f"{what} with text_policy 'plain' must not declare allowed_marks or allowed_inlines")
        if has_marks:
            marks = field.get("allowed_marks")
            if len(marks) > len(ACTIVE_MARK_KEYS) or len(set(marks)) != len(marks):
                raise _definition_error(f"{what}.allowed_marks must contain unique active mark keys")
            for mark_key in marks:
                if mark_key not in ACTIVE_MARK_KEYS:
                    raise _definition_error(f"{what}.allowed_marks contains unknown or disallowed key {mark_key!r}")
        if has_inlines:
            inlines = field.get("allowed_inlines")
            if len(inlines) > len(INLINE_KINDS) or len(set(inlines)) != len(inlines):
                raise _definition_error(f"{what}.allowed_inlines must contain unique inline kind ids")
            for inline_kind in inlines:
                if inline_kind not in INLINE_KINDS:
                    raise _definition_error(f"{what}.allowed_inlines contains unknown inline kind {inline_kind!r}")
    elif kind == "profile_state":
        if field.find("unique_among_siblings") is not None and field.get("unique_among_siblings") is True:
            if not (field.get("required") is True and field.get("immutable") is True):
                raise _definition_error(f"{what}.unique_among_siblings requires required=true and immutable=true")
        check_value_schema(field.get("value_schema"), f"{what}.value_schema")
    elif kind == "profile_map":
        check_key_schema(field.get("key_schema"), f"{what}.key_schema")
        check_value_schema(field.get("value_schema"), f"{what}.value_schema")
    elif kind == "reference":
        for index, target in enumerate(field.get("target_definitions")):
            _check_definition_key_semantics(target, f"{what}.target_definitions[{index}]")


def admit_definition(value: Any, what: str) -> Dict[str, Any]:
    """Shape, then ADR-0022 rule R-f steps 1 to 4 and the limits, then the hash (rule R-b).

    Returns the recomputed definition hash with the key and profile. A `core.` type
    identifier is admitted only when its recomputed hash is in O (rule R-f step 4).
    """

    _check_component_definition_shape(value, what)
    encoded = encode(value)
    if len(encoded) > MAX_MANIFEST_BYTES:
        raise semantic("LimitExceeded", f"{what} is {len(encoded)} bytes, above {MAX_MANIFEST_BYTES}")
    type_id = _check_type_id(value.get("type_id"), f"{what}.type_id")
    version = value.get("schema_version")
    check_range(version, 1, U32_MAX, f"{what}.schema_version")
    profile = value.get("state_profile")
    if profile not in DEFINITION_PROFILE_IDS:
        raise semantic(UNSUPPORTED_STATE_PROFILE, f"{what} names state profile {profile!r}")
    fields = value.get("fields")
    if len(fields.keys()) > MAX_FIELDS:
        raise semantic("LimitExceeded", f"{what} has more than {MAX_FIELDS} fields")
    for name, field in fields.items:
        _check_field_semantics(field, name, f"{what}.fields.{name}")
    slots = value.get("slots")
    if len(slots.keys()) > MAX_SLOTS:
        raise semantic("LimitExceeded", f"{what} has more than {MAX_SLOTS} slots")
    parsed_slots: Dict[str, Dict[str, Any]] = {}
    for name, slot in slots.items:
        _check_field_name(name, f"{what}.slots name")
        # A slot name is a plain slot identifier, so no static slot carries the family separator
        # (ADR-0023 rule F1).
        _check_slot_identifier(name, f"{what}.slots name")
        allowed_defs = slot.get("allowed_definitions")
        if len(allowed_defs) > MAX_SLOT_ALLOWED:
            raise _definition_error(f"{what}.slots.{name}.allowed_definitions exceeds {MAX_SLOT_ALLOWED}")
        for index, target in enumerate(allowed_defs):
            _check_definition_key_semantics(target, f"{what}.slots.{name}.allowed[{index}]")
        allowed_caps: List[str] = []
        if slot.find("allowed_capabilities") is not None:
            raw_caps = slot.get("allowed_capabilities")
            if len(raw_caps) == 0 or len(raw_caps) > MAX_SLOT_ALLOWED:
                raise _definition_error(f"{what}.slots.{name}.allowed_capabilities must have 1..{MAX_SLOT_ALLOWED} entries")
            if len(set(raw_caps)) != len(raw_caps):
                raise _definition_error(f"{what}.slots.{name}.allowed_capabilities must be unique")
            for index, cap in enumerate(raw_caps):
                _check_capability_id(cap, f"{what}.slots.{name}.allowed_capabilities[{index}]")
            allowed_caps = list(raw_caps)
        if len(allowed_defs) == 0 and len(allowed_caps) == 0:
            raise _definition_error(f"{what}.slots.{name} requires at least one allowed_definition or allowed_capability")
        family: Optional[Dict[str, Any]] = None
        if slot.find("slot_family") is not None:
            rule = slot.get("slot_family")
            prefix = rule.get("prefix")
            _check_slot_identifier(prefix, f"{what}.slots.{name}.slot_family.prefix")
            _check_slot_identifier(rule.get("key_slot"), f"{what}.slots.{name}.slot_family.key_slot")
            key_definition = rule.get("key_definition")
            _check_definition_key_semantics(key_definition, f"{what}.slots.{name}.slot_family.key_definition")
            check_range(key_definition.get("schema_version"), 1, U32_MAX, f"{what}.slots.{name}.slot_family.key_definition", "InvalidComponentDefinition")
            # ADR-0023 decision 2 fixes the only prefix; the entry is named by it, and a family has
            # min 0 and max null (rule F1).
            if prefix != SLOT_FAMILY_PREFIX:
                raise _definition_error(f'{what}.slots.{name}.slot_family.prefix must be "{SLOT_FAMILY_PREFIX}", got {prefix!r}')
            if prefix != name:
                raise _definition_error(f"{what}.slots.{name} is a slot family and must be named by its prefix {prefix!r}")
            if slot.get("min") != 0 or slot.get("max") is not None:
                raise _definition_error(f"{what}.slots.{name} is a slot family: min must be 0 and max null")
            family = {
                "prefix": prefix,
                "key_slot": rule.get("key_slot"),
                "key_definition": (key_definition.get("type_id"), key_definition.get("schema_version")),
            }
        parsed_slots[name] = {
            "allowed": [(item.get("type_id"), item.get("schema_version")) for item in allowed_defs],
            "allowed_capabilities": allowed_caps,
            "min": slot.get("min"),
            "max": slot.get("max"),
            "family": family,
        }
    commands = value.get("commands")
    if len(commands) > MAX_COMMANDS:
        raise semantic("LimitExceeded", f"{what} has more than {MAX_COMMANDS} commands")
    for index, command in enumerate(commands):
        _check_field_name(command.get("name"), f"{what}.commands[{index}].name")
    capabilities = value.get("capabilities")
    if len(capabilities) > MAX_CAPABILITIES:
        raise semantic("LimitExceeded", f"{what} has more than {MAX_CAPABILITIES} capabilities")
    for index, capability in enumerate(capabilities):
        _check_capability_id(capability, f"{what}.capabilities[{index}]")
    digest = _DOMAINS.sha256("component-definition-hash", encoded)
    if type_id.startswith("core.") and digest not in official_state()["by_hash"]:
        raise _definition_error(f"{what} is a core. type identifier whose hash is not in O")
    root_placeable = value.get("root_placeable") if value.find("root_placeable") is not None else True
    return {
        "hash": digest,
        "type_id": type_id,
        "version": version,
        "profile": profile,
        "fields": fields,
        "slots": parsed_slots,
        "capabilities": list(capabilities),
        "root_placeable": root_placeable,
    }


_OFFICIAL_ENTRIES: Optional[List[Dict[str, Any]]] = None


def _official_entries() -> List[Dict[str, Any]]:
    """The entries of O, admitted once: O has no provenance (ADR-0022 amendment RR1)."""

    global _OFFICIAL_ENTRIES
    if _OFFICIAL_ENTRIES is None:
        entries: List[Dict[str, Any]] = []
        for index, definition in enumerate(official_state()["definitions"]):
            admitted = admit_definition(definition, f"official.definitions[{index}]")
            entries.append(
                {
                    "hash": admitted["hash"],
                    "type_id": admitted["type_id"],
                    "version": admitted["version"],
                    "profile": admitted["profile"],
                    "fields": admitted["fields"],
                    "slots": admitted["slots"],
                    "capabilities": admitted["capabilities"],
                    "root_placeable": admitted["root_placeable"],
                    "introduced_by": [],
                }
            )
        _OFFICIAL_ENTRIES = entries
    return [dict(entry) for entry in _OFFICIAL_ENTRIES]


def _kernel_hash32(value: Any, what: str, wrong_length_error: str) -> bytes:
    """32-byte digest inside canonical component-kernel state. Non-bytes fails as a CDDL schema
    error without a kernel class; a byte string whose length is not 32 fails at the CDDL schema
    layer with the owning kernel class (InvalidComponentDefinition or InvalidComponentEnvelope),
    matching collab-snapshot ComponentRegistry::from_cbor and component_envelope_from_cbor."""

    expect_bytes(value, what)
    if len(value) != 32:
        raise Reject("schema", wrong_length_error, f"{what} must be a 32-byte string")
    return bytes(value)


def admit_registry(value: Any, clock_keys: set) -> Dict[str, Any]:
    """component-registry-state = [official, entries, diagnostics] (ADR-0022 rule R-i, amendment RR1).

    The official value is checked first: it must equal the SHA-256 of the official file, else the
    state is ComponentRegistryMismatch. The entries are the definitions appended by operation 131:
    strictly ascending by hash, each definition admitted and its hash recomputed, no hash of O
    among them, and each introduced-by list non-empty, sorted, distinct, and covered by the actor
    clock. The effective registry is O plus the entries, and the diagnostics must equal the
    DefinitionKeyConflict list recomputed from it.
    """

    official = official_state()
    items = expect_array(value, 3, "component_registry")
    _kernel_hash32(items[0], "component_registry.official", "InvalidComponentDefinition")
    if bytes(items[0]) != bytes.fromhex(official["sha256"]):
        raise Reject("semantic", REGISTRY_MISMATCH, "the official value is not the SHA-256 of the official registry file")
    raw_entries = expect_array(items[1], None, "component_registry.entries")
    # Rule B-4 is checked before the entries, as the Rust decoder checks it first.
    if len(raw_entries) > MAX_DEFINITIONS:
        raise semantic("LimitExceeded", f"component_registry carries {len(raw_entries)} definitions, above {MAX_DEFINITIONS}")
    raw_diagnostics = expect_array(items[2], None, "component_registry.diagnostics")
    entries: List[Dict[str, Any]] = _official_entries()
    previous: Optional[bytes] = None
    for index, raw in enumerate(raw_entries):
        parts = expect_array(raw, 3, f"component_registry.entries[{index}]")
        _kernel_hash32(parts[0], f"component_registry.entries[{index}].definition-hash", "InvalidComponentDefinition")
        digest = bytes(parts[0])
        if previous is not None and digest <= previous:
            raise _definition_error("registry entries are not strictly ascending by definition-hash bytes")
        previous = digest
        admitted = admit_definition(parts[1], f"component_registry.entries[{index}].definition")
        if admitted["hash"] != digest:
            raise _definition_error(f"entries[{index}] definition-hash does not match its recomputed hash")
        if digest in official["by_hash"]:
            raise _definition_error(f"entries[{index}] carries a definition of O, which the official value stands for")
        members = expect_array(parts[2], None, f"component_registry.entries[{index}].introduced-by")
        for position, member in enumerate(members):
            check_operation_id(member, f"component_registry.entries[{index}].introduced-by[{position}]")
        for earlier, later in zip(members, members[1:]):
            if op_key(earlier) >= op_key(later):
                raise _definition_error(f"entries[{index}] introduced-by is not sorted and distinct")
        if not members:
            raise _definition_error(f"entries[{index}] has no introduced-by")
        for member in members:
            if (member[0], member[1]) not in clock_keys:
                raise _invalid("operation_identity", f"entries[{index}] introduced-by is not covered by the actor clock")
        entries.append(
            {
                "hash": digest,
                "type_id": admitted["type_id"],
                "version": admitted["version"],
                "profile": admitted["profile"],
                "fields": admitted["fields"],
                "slots": admitted["slots"],
                "capabilities": admitted["capabilities"],
                "root_placeable": admitted["root_placeable"],
                "introduced_by": [op_key(member) for member in members],
            }
        )
    # Rule B-4: the budget counts the effective registry, O plus the carried entries.
    if len(entries) > MAX_DEFINITIONS:
        raise semantic("LimitExceeded", f"the effective registry holds {len(entries)} definitions, above {MAX_DEFINITIONS}")
    entries.sort(key=lambda entry: entry["hash"])
    key_counts: Dict[Tuple[str, int], int] = {}
    for entry in entries:
        key = (entry["type_id"], entry["version"])
        key_counts[key] = key_counts.get(key, 0) + 1
    expected = [(entry["hash"], 0) for entry in entries if key_counts[(entry["type_id"], entry["version"])] > 1]
    decoded: List[Tuple[bytes, int]] = []
    for index, raw in enumerate(raw_diagnostics):
        parts = expect_array(raw, 2, f"component_registry.diagnostics[{index}]")
        _kernel_hash32(parts[0], f"component_registry.diagnostics[{index}].definition-hash", "InvalidComponentDefinition")
        reason = expect_uint(parts[1], f"component_registry.diagnostics[{index}].reason")
        if reason != 0:
            raise _definition_error(f"diagnostics[{index}] has reason {reason}, outside the closed set")
        decoded.append((bytes(parts[0]), reason))
    if decoded != expected:
        raise _definition_error("registry diagnostics differ from the DefinitionKeyConflict list recomputed from the effective registry")
    return {"entries": entries, "by_hash": {entry["hash"]: entry for entry in entries}, "diagnostics": decoded}


def check_component_envelope(value: Any, index: int) -> Dict[str, Any]:
    """component-envelope-v1: eleven fields, with the pinned definition-hash at index 6 (rule R-c)."""

    what = f"components[{index}]"
    items = expect_array(value, 11, what)
    expect_literal(items[0], 1, f"{what}.envelope-version")
    id16(items[1], f"{what}.component-id")
    type_id = expect_text(items[2], f"{what}.type-id")
    version = expect_uint(items[3], f"{what}.component-schema-version")
    check_range(version, 1, U32_MAX, f"{what}.component-schema-version")
    id16(items[4], f"{what}.state-scope")
    check_operation_id(items[5], f"{what}.created-by")
    _kernel_hash32(items[6], f"{what}.definition-hash", "InvalidComponentEnvelope")
    for position, field_name in ((7, "durable-state"), (10, "extensions")):
        mapping = items[position]
        if not isinstance(mapping, CborMap):
            raise schema(f"{what}.{field_name} must be a map")
        for key, item in mapping.items:
            expect_text(key, f"{what}.{field_name} key")
            check_canonical_value(item, f"{what}.{field_name}.{key}")
    owned = items[8]
    if not isinstance(owned, CborMap):
        raise schema(f"{what}.owned-resources must be a map")
    owned_texts: Dict[str, bytes] = {}
    for key, item in owned.items:
        expect_text(key, f"{what}.owned-resources key")
        pair = expect_array(item, 2, f"{what}.owned-resources.{key}")
        expect_literal(pair[0], 0, f"{what}.owned-resources.{key}.kind")
        id16(pair[1], f"{what}.owned-resources.{key}.text-id")
        owned_texts[key] = bytes(pair[1])
    references = items[9]
    if not isinstance(references, CborMap):
        raise schema(f"{what}.references must be a map")
    reference_targets: Dict[str, Tuple[bytes, bytes]] = {}
    for key, item in references.items:
        expect_text(key, f"{what}.references key")
        pair = expect_array(item, 2, f"{what}.references.{key}")
        id16(pair[0], f"{what}.references.{key}.target-scope")
        id16(pair[1], f"{what}.references.{key}.target-component")
        reference_targets[key] = (bytes(pair[0]), bytes(pair[1]))
    return {
        "component_id": bytes(items[1]),
        "type_id": type_id,
        "version": version,
        "state_scope": bytes(items[4]),
        "created_by": items[5],
        "definition_hash": bytes(items[6]),
        "durable": items[7],
        "owned": owned_texts,
        "references": reference_targets,
    }


def derive_component_id(created_by: Any) -> bytes:
    """ComponentId of a generic component (ADR-0022 rule I1): the first 16 bytes of the
    domain-separated SHA-256 of the canonical OperationId of the creating operation 129."""

    return _DOMAINS.truncated_sha256("component-id", encode(created_by), 16)


def derive_comment_id(created_by: Any) -> bytes:
    """CommentId (ADR-0022 decision 2.1): the first 16 bytes of the domain-separated SHA-256 of the
    canonical OperationId of the creating operation 80."""

    return _DOMAINS.truncated_sha256("comment-id", encode(created_by), 16)


def derive_root_text_id(created_by: Any) -> bytes:
    """RootTextId (ADR-0022 decision 2.3, RT1): the first 16 bytes of the domain-separated SHA-256 of
    the canonical OperationId of the creating operation 36."""

    return _DOMAINS.truncated_sha256("root-text-id", encode(created_by), 16)


def derive_owned_text_id(created_by: Any, field: str) -> bytes:
    """OwnedTextId of an owned RText field (rule I3): derived from the creating OperationId and the
    field name."""

    return _DOMAINS.truncated_sha256("owned-text-id", encode([created_by, field]), 16)


def check_generic_identity(component: Dict[str, Any], text_ids: Sequence[bytes]) -> None:
    """Derived identities of one generic component (rules I1, I3, and C4).

    The ComponentId equals the derivation from `created-by`. The owned resources are exactly the
    owned_resource fields of the pinned definition, each under its derived TextId, and each of those
    texts exists in the state. No creating operation chooses an identity, so a value that differs
    from the derivation is invalid.
    """

    created_by = component["created_by"]
    if component["component_id"] != derive_component_id(created_by):
        raise _kernel("InvalidComponentEnvelope", "component identity is not derived from its creating operation")
    owned_fields = sorted(
        name for name, spec in _map_items(component["fields"], "definition fields")
        if _schema_get(spec, "kind") == "owned_resource"
    )
    if sorted(component["owned"]) != owned_fields:
        raise _kernel("OwnershipConflict", "owned resources differ from the owned fields of the definition")
    for name in owned_fields:
        text_id = component["owned"][name]
        if text_id != derive_owned_text_id(created_by, name):
            raise _kernel("OwnershipConflict", f"owned text of {name} is not derived from its creating operation")
        if text_id not in text_ids:
            raise _kernel("OwnershipConflict", f"owned text of {name} does not exist")


def visible_register_value(candidates: Sequence[Any]) -> Any:
    """The visible value of a register (rule R3): the value of the candidate with the greatest
    OperationId; a Clear has no value. Candidates are compared only by OperationId, because they are
    pairwise concurrent."""

    winner = max(candidates, key=lambda candidate: op_key(candidate[0]))
    mark = winner[1]
    return None if mark[0] == 0 else mark[1]


def _check_lifecycle_shape(value: Any, what: str) -> None:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is not int or tag not in (0, 1, 2):
        raise schema(f"{what} has an unknown lifecycle tag")
    if tag == 0:
        expect_array(value, 3, what)
        check_placement_target(items[1], f"{what}.target")
        expect_uint(items[2], f"{what}.index")
        return
    expect_array(value, 1, what)


def _check_placement_schema(value: Any) -> Tuple[List[Any], List[Any], List[Any]]:
    items = expect_array(value, 3, "component_placement")
    log_parts = expect_array(items[0], 4, "component_placement.log")
    log_actors_raw = expect_array(log_parts[0], None, "component_placement.log.actors")
    for index, raw_actor in enumerate(log_actors_raw):
        id16(raw_actor, f"component_placement.log.actors[{index}]")
    log_slots_raw = expect_array(log_parts[1], None, "component_placement.log.slots")
    for index, raw_slot in enumerate(log_slots_raw):
        expect_text(raw_slot, f"component_placement.log.slots[{index}]")
    expect_uint(log_parts[2], "component_placement.log.count")
    expect_bytes(log_parts[3], "component_placement.log.entries")

    states = expect_array(items[1], None, "component_placement.states")
    for index, entry in enumerate(states):
        parts = expect_array(entry, 2, f"component_placement.states[{index}]")
        id16(parts[0], f"component_placement.states[{index}].component-id")
        _check_lifecycle_shape(parts[1], f"component_placement.states[{index}].lifecycle")

    diag_parts = expect_array(items[2], 3, "component_placement.diagnostics")
    diag_actors_raw = expect_array(diag_parts[0], None, "component_placement.diagnostics.actors")
    for index, raw_actor in enumerate(diag_actors_raw):
        id16(raw_actor, f"component_placement.diagnostics.actors[{index}]")
    expect_uint(diag_parts[1], "component_placement.diagnostics.count")
    expect_bytes(diag_parts[2], "component_placement.diagnostics.entries")
    return log_parts, states, diag_parts


def _unpack_placement_log(log_parts: List[Any]) -> List[Any]:
    log_actors = [bytes(raw_actor) for raw_actor in log_parts[0]]
    for earlier, later in zip(log_actors, log_actors[1:]):
        if earlier >= later:
            raise _kernel("InvalidComponentPlacement", "placement log actors must be strictly ascending and unique")
    log_slots: List[str] = []
    for raw_slot in log_parts[1]:
        slot_text = str(raw_slot)
        if slot_text == "":
            raise semantic("InvalidRange", "placement slot is empty")
        log_slots.append(slot_text)
    for earlier, later in zip(log_slots, log_slots[1:]):
        if earlier.encode("utf-8") >= later.encode("utf-8"):
            raise _kernel("InvalidComponentPlacement", "placement log slots must be strictly ascending and unique")
    log_count = int(log_parts[2])
    check_range(log_count, 0, U32_MAX, "component_placement.log.count", error="InvalidRange")
    log_entries_bytes = bytes(log_parts[3])

    unpacked_log: List[Any] = []
    used_log_actors: set = set()
    used_log_slots: set = set()
    prev_op_key: Optional[Tuple[bytes, int, int]] = None
    try:
        offset = 0
        for _ in range(log_count):
            actor_idx, offset = decode_uvarint(log_entries_bytes, offset, U32_MAX)
            if actor_idx >= len(log_actors):
                raise _kernel("InvalidComponentPlacement", "placement log actor index out of bounds")
            used_log_actors.add(actor_idx)
            actor_seq, offset = decode_uvarint(log_entries_bytes, offset, U64_MAX)
            if actor_seq == 0:
                raise _structural("placement log actor sequence must start at 1")
            op_index, offset = decode_uvarint(log_entries_bytes, offset, U32_MAX)
            cur_op_id = [log_actors[actor_idx], actor_seq, op_index]
            cur_key = op_key(cur_op_id)
            if prev_op_key is not None and prev_op_key >= cur_key:
                raise _kernel("InvalidComponentPlacement", "placement log is not strictly ascending")
            prev_op_key = cur_key
            if offset + 17 > len(log_entries_bytes):
                raise CborError("UnexpectedEof")
            comp_id = bytes(log_entries_bytes[offset : offset + 16])
            action_tag = log_entries_bytes[offset + 16]
            offset += 17
            if action_tag in (0, 1, 4):
                if offset >= len(log_entries_bytes):
                    raise CborError("UnexpectedEof")
                target_tag = log_entries_bytes[offset]
                offset += 1
                if target_tag == 0:
                    target: List[Any] = [0]
                elif target_tag == 1:
                    if offset + 16 > len(log_entries_bytes):
                        raise CborError("UnexpectedEof")
                    parent_id = bytes(log_entries_bytes[offset : offset + 16])
                    offset += 16
                    slot_idx, offset = decode_uvarint(log_entries_bytes, offset, U32_MAX)
                    if slot_idx >= len(log_slots):
                        raise _kernel("InvalidComponentPlacement", "placement log slot index out of bounds")
                    used_log_slots.add(slot_idx)
                    target = [1, parent_id, log_slots[slot_idx]]
                else:
                    raise _kernel("InvalidComponentPlacement", f"unknown placement target tag {target_tag}")
                refs: List[List[Any]] = []
                for _ in range(2):
                    if offset >= len(log_entries_bytes):
                        raise CborError("UnexpectedEof")
                    ref_tag = log_entries_bytes[offset]
                    offset += 1
                    if ref_tag in (0, 1):
                        refs.append([ref_tag])
                    elif ref_tag == 2:
                        if offset + 16 > len(log_entries_bytes):
                            raise CborError("UnexpectedEof")
                        ref_id = bytes(log_entries_bytes[offset : offset + 16])
                        offset += 16
                        refs.append([2, ref_id])
                    else:
                        raise _kernel("InvalidComponentPlacement", f"unknown block reference tag {ref_tag}")
                if encode(refs[0]) == encode(refs[1]):
                    raise semantic("InvalidRange", "placement before equals after")
                action: List[Any] = [action_tag, target, refs[0], refs[1]]
            elif action_tag in (2, 3):
                action = [action_tag]
            else:
                raise _kernel("InvalidComponentPlacement", f"unknown placement action tag {action_tag}")
            unpacked_log.append([cur_op_id, comp_id, action])
        if offset != len(log_entries_bytes):
            raise CborError("TrailingBytes")
    except CborError as error:
        raise Reject("semantic", "Codec", f"component_placement.log.entries: {error.kind}") from None
    if len(used_log_actors) != len(log_actors):
        raise _kernel("InvalidComponentPlacement", "placement log actors contains an unreferenced actor")
    if len(used_log_slots) != len(log_slots):
        raise _kernel("InvalidComponentPlacement", "placement log slots contains an unreferenced slot")
    return unpacked_log


def _check_placement_state_entry_semantics(entry: List[Any], index: int) -> None:
    _check_lifecycle(entry[1], f"component_placement.states[{index}].lifecycle")
    if entry[1][0] == 0 and entry[1][1][0] == 1 and entry[1][1][2] == "":
        raise semantic("InvalidRange", "placement slot is empty")


def _unpack_placement_diagnostics(diag_parts: List[Any]) -> List[Any]:
    diag_actors = [bytes(raw_actor) for raw_actor in diag_parts[0]]
    for earlier, later in zip(diag_actors, diag_actors[1:]):
        if earlier >= later:
            raise _kernel("InvalidComponentPlacement", "placement diagnostics actors must be strictly ascending and unique")
    diag_count = int(diag_parts[1])
    check_range(diag_count, 0, U32_MAX, "component_placement.diagnostics.count", error="InvalidRange")
    diag_entries_bytes = bytes(diag_parts[2])

    unpacked_diagnostics: List[Any] = []
    used_diag_actors: set = set()
    try:
        offset = 0
        for _ in range(diag_count):
            actor_idx, offset = decode_uvarint(diag_entries_bytes, offset, U32_MAX)
            if actor_idx >= len(diag_actors):
                raise _kernel("InvalidComponentPlacement", "placement diagnostics actor index out of bounds")
            used_diag_actors.add(actor_idx)
            actor_seq, offset = decode_uvarint(diag_entries_bytes, offset, U64_MAX)
            if actor_seq == 0:
                raise _structural("placement diagnostics actor sequence must start at 1")
            op_index, offset = decode_uvarint(diag_entries_bytes, offset, U32_MAX)
            if offset + 17 > len(diag_entries_bytes):
                raise CborError("UnexpectedEof")
            comp_id = bytes(diag_entries_bytes[offset : offset + 16])
            reason = diag_entries_bytes[offset + 16]
            offset += 17
            if reason not in (0, 1, 2, 3, 4, 5):
                raise _kernel("InvalidComponentPlacement", f"unknown placement conflict reason {reason}")
            unpacked_diagnostics.append([[diag_actors[actor_idx], actor_seq, op_index], comp_id, [reason]])
        if offset != len(diag_entries_bytes):
            raise CborError("TrailingBytes")
    except CborError as error:
        raise Reject("semantic", "Codec", f"component_placement.diagnostics.entries: {error.kind}") from None
    if len(used_diag_actors) != len(diag_actors):
        raise _kernel("InvalidComponentPlacement", "placement diagnostics actors contains an unreferenced actor")
    return unpacked_diagnostics


def check_placement_state(value: Any) -> Dict[str, List[Any]]:
    """component-placement-state = [log, states, diagnostics] (ADR-0025)."""

    log_parts, states, diag_parts = _check_placement_schema(value)
    unpacked_log = _unpack_placement_log(log_parts)
    for index, entry in enumerate(states):
        _check_placement_state_entry_semantics(entry, index)
    unpacked_diagnostics = _unpack_placement_diagnostics(diag_parts)
    return {"log": unpacked_log, "states": states, "diagnostics": unpacked_diagnostics}


def _admit_placement_in_snapshot(
    value: Any,
    component_ids: List[bytes],
    components: Sequence[Dict[str, Any]],
    component_budgets: Tuple[int, int] = COMPONENT_BUDGETS,
) -> Dict[str, List[Any]]:
    log_parts, states, diag_parts = _check_placement_schema(value)
    unpacked_log = _unpack_placement_log(log_parts)
    created_by = {component["component_id"]: op_key(component["created_by"]) for component in components}
    for entry in unpacked_log:
        if entry[1] not in component_ids:
            raise _kernel("InvalidComponentPlacement", "placement log names an unknown component")
        if created_by.get(entry[1]) == op_key(entry[0]):
            raise _kernel("InvalidComponentPlacement", "a placement operation is the creation of its component")
    previous: Optional[bytes] = None
    for index, entry in enumerate(states):
        if (previous is not None and previous >= entry[0]) or entry[0] not in component_ids:
            raise _kernel("InvalidComponentPlacement", "placement states are not ascending or name an unknown component")
        previous = bytes(entry[0])
        _check_placement_state_entry_semantics(entry, index)
    if len(states) != len(component_ids):
        raise _kernel("InvalidComponentPlacement", "placement states do not name every component")
    tombstoned = sum(1 for entry in states if entry[1][0] == 2)
    live = len(states) - tombstoned
    live_budget, tombstoned_budget = component_budgets
    if live > live_budget:
        raise semantic("LimitExceeded", f"{live} live components per scope, above {live_budget}")
    if tombstoned > tombstoned_budget:
        raise semantic("LimitExceeded", f"{tombstoned} tombstoned components per scope, above {tombstoned_budget}")
    unpacked_diagnostics = _unpack_placement_diagnostics(diag_parts)
    for entry in unpacked_diagnostics:
        if entry[1] not in component_ids:
            raise _kernel("InvalidComponentPlacement", "a placement diagnostic names an unknown component")
    return {"log": unpacked_log, "states": states, "diagnostics": unpacked_diagnostics}


def pack_placement_log(entries: Sequence[Any]) -> List[Any]:
    """Pack unpacked placement log entries `[op_id, comp_id, action]` into `[actors, slots, count, entries_bstr]`."""

    actor_set: set = set()
    slot_set: set = set()
    for op_id, _comp_id, action in entries:
        actor_set.add(bytes(op_id[0]))
        if action[0] in (0, 1, 4) and action[1][0] == 1:
            slot_set.add(str(action[1][2]))
    actors = sorted(actor_set)
    slots = sorted(slot_set, key=lambda s: s.encode("utf-8"))
    actor_index = {actor: idx for idx, actor in enumerate(actors)}
    slot_index = {slot: idx for idx, slot in enumerate(slots)}
    buf = bytearray()
    for op_id, comp_id, action in entries:
        buf += encode_uvarint(actor_index[bytes(op_id[0])])
        buf += encode_uvarint(int(op_id[1]))
        buf += encode_uvarint(int(op_id[2]))
        buf += bytes(comp_id)
        tag = int(action[0])
        buf.append(tag)
        if tag in (0, 1, 4):
            target = action[1]
            if target[0] == 0:
                buf.append(0)
            else:
                buf.append(1)
                buf += bytes(target[1])
                buf += encode_uvarint(slot_index[str(target[2])])
            for ref in (action[2], action[3]):
                buf.append(int(ref[0]))
                if ref[0] == 2:
                    buf += bytes(ref[1])
    return [actors, slots, len(entries), bytes(buf)]


def _check_lifecycle(value: Any, what: str) -> None:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is not int or tag not in (0, 1, 2):
        raise schema(f"{what} has an unknown lifecycle tag")
    if tag == 0:
        expect_array(value, 3, what)
        check_placement_target(items[1], f"{what}.target")
        check_u32(items[2], f"{what}.index")
        return
    expect_array(value, 1, what)


def _check_operation_id_shape(value: Any, what: str) -> None:
    items = expect_array(value, 3, what)
    id16(items[0], f"{what}.actor-id")
    expect_uint(items[1], f"{what}.actor-sequence")
    expect_uint(items[2], f"{what}.operation-index")


def _check_atom_ref_shape(value: Any, what: str) -> None:
    expect_min_array(value, 1, what)
    tag = value[0]
    if type(tag) is int and tag in (0, 1):
        expect_array(value, 1, what)
        return
    if type(tag) is int and tag == 2:
        expect_array(value, 2, what)
        atom_items = expect_array(value[1], 2, f"{what}.atom-id")
        _check_operation_id_shape(atom_items[0], f"{what}.atom-id.operation-id")
        expect_uint(atom_items[1], f"{what}.atom-id.scalar-offset")
        return
    raise schema(f"{what} has unknown atom-ref tag {tag!r}")


def _check_text_anchor_shape(value: Any, what: str) -> None:
    items = expect_array(value, 4, what)
    id16(items[0], f"{what}.text-id")
    _check_atom_ref_shape(items[1], f"{what}.left")
    _check_atom_ref_shape(items[2], f"{what}.right")
    check_anchor_association(items[3], f"{what}.association")


def _check_snapshot_text_schema(value: Any, what: str) -> Dict[str, Any]:
    fields = expect_map(value, ("actors", "deletions", "inlines", "marks", "runs", "text_id"), what)
    id16(fields.get("text_id"), f"{what}.text_id")
    actors_raw = expect_array(fields.get("actors"), None, f"{what}.actors")
    for position, raw_actor in enumerate(actors_raw):
        id16(raw_actor, f"{what}.actors[{position}]")

    runs_field = expect_array(fields.get("runs"), 3, f"{what}.runs")
    expect_uint(runs_field[0], f"{what}.runs.count")
    expect_bytes(runs_field[1], f"{what}.runs.meta")
    expect_bytes(runs_field[2], f"{what}.runs.utf8")

    dels_field = expect_array(fields.get("deletions"), 2, f"{what}.deletions")
    expect_uint(dels_field[0], f"{what}.deletions.count")
    expect_bytes(dels_field[1], f"{what}.deletions.intervals")

    marks_raw = expect_array(fields.get("marks"), None, f"{what}.marks")
    for position, mark in enumerate(marks_raw):
        parts = expect_array(mark, 8, f"{what}.marks[{position}]")
        _check_operation_id_shape(parts[0], f"{what}.marks[{position}].operation-id")
        expect_text(parts[1], f"{what}.marks[{position}].key")
        _check_text_anchor_shape(parts[2], f"{what}.marks[{position}].start")
        _check_text_anchor_shape(parts[3], f"{what}.marks[{position}].end")
        check_mark_value(parts[4], f"{what}.marks[{position}].value")
        mode = parts[5]
        if type(mode) is not int or mode not in (0, 1, 2):
            raise schema(f"{what}.marks[{position}].boundary-mode must be 0, 1, or 2")
        check_nullable_association(parts[6], f"{what}.marks[{position}].start-association")
        check_nullable_association(parts[7], f"{what}.marks[{position}].end-association")

    inlines_raw = expect_array(fields.get("inlines"), None, f"{what}.inlines")
    for position, entry in enumerate(inlines_raw):
        parts = expect_array(entry, 3, f"{what}.inlines[{position}]")
        _check_operation_id_shape(parts[0], f"{what}.inlines[{position}].operation-id")
        expect_text(parts[1], f"{what}.inlines[{position}].inline-kind")
        check_canonical_value(parts[2], f"{what}.inlines[{position}].value")

    return {
        "fields": fields,
        "text_id": bytes(fields.get("text_id")),
        "actors_raw": actors_raw,
        "runs_field": runs_field,
        "dels_field": dels_field,
        "marks_raw": marks_raw,
        "inlines_raw": inlines_raw,
    }


def _decode_packed_snapshot_text_streams(checked: Dict[str, Any], what: str) -> Dict[str, Any]:
    actors = [bytes(raw_actor) for raw_actor in checked["actors_raw"]]
    for earlier, later in zip(actors, actors[1:]):
        if earlier >= later:
            raise _structural("snapshot text actors must be strictly ascending and unique")

    runs_field = checked["runs_field"]
    run_count = int(runs_field[0])
    check_range(run_count, 0, U32_MAX, f"{what}.runs.count", error="InvalidRange")
    runs_meta = bytes(runs_field[1])
    runs_utf8 = bytes(runs_field[2])

    used_actors: set = set()
    raw_run_records: List[Tuple[List[Any], List[Any], List[Any], bytes, int, int]] = []
    try:
        offset = 0
        utf8_offset = 0
        for _ in range(run_count):
            actor_idx, offset = decode_uvarint(runs_meta, offset, U32_MAX)
            if actor_idx >= len(actors):
                raise _structural("invalid snapshot text run operation id")
            used_actors.add(actor_idx)
            actor_seq, offset = decode_uvarint(runs_meta, offset, U64_MAX)
            if actor_seq == 0:
                raise _structural("invalid snapshot text run operation id")
            op_index, offset = decode_uvarint(runs_meta, offset, U32_MAX)
            if offset >= len(runs_meta):
                raise CborError("UnexpectedEof")
            flags = runs_meta[offset]
            offset += 1
            head_side = flags & 0x01
            left_tag = (flags >> 1) & 0x03
            right_tag = (flags >> 3) & 0x03
            if (flags >> 5) != 0 or left_tag == 3 or right_tag == 3:
                raise _structural("invalid snapshot text run flags")
            run_id = [actors[actor_idx], actor_seq, op_index]

            origin_refs: List[List[Any]] = []
            for tag in (left_tag, right_tag):
                if tag in (0, 1):
                    origin_refs.append([tag])
                else:
                    o_actor_idx, offset = decode_uvarint(runs_meta, offset, U32_MAX)
                    if o_actor_idx >= len(actors):
                        raise _structural("invalid snapshot text origin atom")
                    used_actors.add(o_actor_idx)
                    o_seq, offset = decode_uvarint(runs_meta, offset, U64_MAX)
                    if o_seq == 0:
                        raise _structural("invalid snapshot text origin atom")
                    o_op_idx, offset = decode_uvarint(runs_meta, offset, U32_MAX)
                    o_scalar, offset = decode_uvarint(runs_meta, offset, U32_MAX)
                    origin_refs.append([2, [[actors[o_actor_idx], o_seq, o_op_idx], o_scalar]])

            utf8_len, offset = decode_uvarint(runs_meta, offset, U32_MAX)
            scalar_count, offset = decode_uvarint(runs_meta, offset, U32_MAX)
            next_utf8 = utf8_offset + utf8_len
            if next_utf8 > len(runs_utf8):
                raise _structural("snapshot text runs.utf8 length does not match sum of utf8_len")
            chunk = bytes(runs_utf8[utf8_offset:next_utf8])
            utf8_offset = next_utf8
            raw_run_records.append((run_id, origin_refs[0], origin_refs[1], chunk, scalar_count, head_side))
        if offset != len(runs_meta):
            raise CborError("TrailingBytes")
    except CborError as error:
        raise Reject("semantic", "Codec", f"{what}.runs.meta: {error.kind}") from None

    if utf8_offset != len(runs_utf8):
        raise _structural("snapshot text runs.utf8 length does not match sum of utf8_len")

    dels_field = checked["dels_field"]
    del_count = int(dels_field[0])
    check_range(del_count, 0, U32_MAX, f"{what}.deletions.count", error="InvalidRange")
    del_intervals = bytes(dels_field[1])

    raw_deletions: List[List[Any]] = []
    try:
        d_offset = 0
        for _ in range(del_count):
            d_actor_idx, d_offset = decode_uvarint(del_intervals, d_offset, U32_MAX)
            if d_actor_idx >= len(actors):
                raise _structural("invalid snapshot text deletion operation id")
            used_actors.add(d_actor_idx)
            d_seq, d_offset = decode_uvarint(del_intervals, d_offset, U64_MAX)
            if d_seq == 0:
                raise _structural("invalid snapshot text deletion operation id")
            d_op_idx, d_offset = decode_uvarint(del_intervals, d_offset, U32_MAX)
            start_scalar, d_offset = decode_uvarint(del_intervals, d_offset, U32_MAX)
            del_scalars, d_offset = decode_uvarint(del_intervals, d_offset, U32_MAX)
            if del_scalars < 1:
                raise semantic("InvalidRange", "snapshot text deletion interval out of range")
            d_run_id = [actors[d_actor_idx], d_seq, d_op_idx]
            raw_deletions.append([d_run_id, start_scalar, del_scalars])
        if d_offset != len(del_intervals):
            raise CborError("TrailingBytes")
    except CborError as error:
        raise Reject("semantic", "Codec", f"{what}.deletions.intervals: {error.kind}") from None

    if len(used_actors) != len(actors):
        raise _structural("snapshot text actors contains an unreferenced actor")

    return {
        "raw_runs": raw_run_records,
        "raw_deletions": raw_deletions,
    }


def _validate_snapshot_text_records(
    raw_runs: List[Tuple[List[Any], List[Any], List[Any], bytes, int, int]],
    raw_deletions: List[List[Any]],
    marks_raw: List[Any],
    what: str,
) -> Dict[str, Any]:
    unpacked_runs: List[List[Any]] = []
    run_payloads: Dict[Tuple[bytes, int, int], Tuple[bytes, int]] = {}
    run_keys: List[Tuple[bytes, int, int]] = []
    for run_id, left_ref, right_ref, chunk, scalar_count, head_side in raw_runs:
        try:
            decoded_text = chunk.decode("utf-8", "strict")
        except UnicodeDecodeError:
            raise semantic("InvalidUtf8", f"{what}.runs.utf8 slice is not valid UTF-8") from None
        if len(decoded_text) != scalar_count:
            raise _structural("snapshot text run scalar_count does not match UTF-8 scalar count")
        if scalar_count == 0:
            raise semantic("EmptyInsertRun", "snapshot text run has zero scalars")
        key = op_key(run_id)
        if key in run_payloads:
            raise _structural("duplicate snapshot text run identity")
        run_payloads[key] = (chunk, scalar_count)
        run_keys.append(key)
        unpacked_runs.append([run_id, left_ref, right_ref, chunk, scalar_count, head_side])

    unpacked_deletions: List[List[Any]] = []
    del_tuples: List[Tuple[Tuple[bytes, int, int], int, int]] = []
    for d_run_id, start_scalar, del_scalars in raw_deletions:
        if start_scalar + del_scalars > U32_MAX:
            raise semantic("InvalidRange", "snapshot text deletion interval out of range")
        d_key = op_key(d_run_id)
        target_payload = run_payloads.get(d_key)
        if target_payload is None or start_scalar + del_scalars > target_payload[1]:
            raise _structural("snapshot text deletion references unknown or out-of-bounds run")
        unpacked_deletions.append([d_run_id, start_scalar, del_scalars])
        del_tuples.append((d_key, start_scalar, del_scalars))

    for _run_id, left_ref, right_ref, _chunk, _sc, _side in unpacked_runs:
        for ref in (left_ref, right_ref):
            if ref[0] == 2:
                target_op, target_offset = ref[1]
                target_payload = run_payloads.get(op_key(target_op))
                if target_payload is None or target_offset >= target_payload[1]:
                    raise _structural("snapshot text run origin references unknown or out-of-bounds atom")

    for mark in marks_raw:
        for anchor in (mark[2], mark[3]):
            for ref in (anchor[1], anchor[2]):
                if ref[0] == 2:
                    target_op, target_offset = ref[1]
                    target_payload = run_payloads.get(op_key(target_op))
                    if target_payload is None or target_offset >= target_payload[1]:
                        raise _structural("snapshot mark references unknown anchor atom")

    runs_canonical = all(earlier < later for earlier, later in zip(run_keys, run_keys[1:]))
    dels_canonical = all(
        r1 < r2 or (r1 == r2 and s1 + c1 < s2)
        for (r1, s1, c1), (r2, s2, _c2) in zip(del_tuples, del_tuples[1:])
    )
    return {
        "runs": unpacked_runs,
        "deletions": unpacked_deletions,
        "run_payloads": run_payloads,
        "runs_and_dels_canonical": runs_canonical and dels_canonical,
    }


def unpack_snapshot_text(value: Any, what: str = "snapshot-text") -> Dict[str, Any]:
    """Unpack and validate the columnar `actors`, `runs`, and `deletions` fields of a `snapshot-text` map."""

    checked = _check_snapshot_text_schema(value, what)
    packed = _decode_packed_snapshot_text_streams(checked, what)
    validated = _validate_snapshot_text_records(packed["raw_runs"], packed["raw_deletions"], [], what)
    return {
        "fields": checked["fields"],
        "text_id": checked["text_id"],
        "runs": validated["runs"],
        "deletions": validated["deletions"],
        "run_payloads": validated["run_payloads"],
        "runs_and_dels_canonical": validated["runs_and_dels_canonical"],
    }


def pack_snapshot_text(runs: Sequence[Any], deletions: Sequence[Any]) -> Tuple[List[bytes], List[Any], List[Any]]:
    """Pack unpacked `runs` (`[run_id, left_ref, right_ref, utf8, scalar_count, head_side]`) and
    `deletions` (`[run_id, start_scalar, scalar_count]`) into `(actors, packed_runs, packed_deletions)`."""

    actor_set: set = set()
    for run_id, left_ref, right_ref, _utf8, _sc, _side in runs:
        actor_set.add(bytes(run_id[0]))
        for ref in (left_ref, right_ref):
            if ref[0] == 2:
                actor_set.add(bytes(ref[1][0][0]))
    for run_id, _start, _count in deletions:
        actor_set.add(bytes(run_id[0]))
    actors = sorted(actor_set)
    actor_index = {actor: idx for idx, actor in enumerate(actors)}

    meta = bytearray()
    utf8 = bytearray()
    for run_id, left_ref, right_ref, chunk, scalar_count, head_side in runs:
        meta += encode_uvarint(actor_index[bytes(run_id[0])])
        meta += encode_uvarint(int(run_id[1]))
        meta += encode_uvarint(int(run_id[2]))
        flags = (int(head_side) & 0x01) | ((int(left_ref[0]) & 0x03) << 1) | ((int(right_ref[0]) & 0x03) << 3)
        meta.append(flags)
        for ref in (left_ref, right_ref):
            if ref[0] == 2:
                o_op, o_off = ref[1]
                meta += encode_uvarint(actor_index[bytes(o_op[0])])
                meta += encode_uvarint(int(o_op[1]))
                meta += encode_uvarint(int(o_op[2]))
                meta += encode_uvarint(int(o_off))
        raw_chunk = bytes(chunk)
        meta += encode_uvarint(len(raw_chunk))
        meta += encode_uvarint(int(scalar_count))
        utf8 += raw_chunk

    intervals = bytearray()
    for run_id, start_scalar, scalar_count in deletions:
        intervals += encode_uvarint(actor_index[bytes(run_id[0])])
        intervals += encode_uvarint(int(run_id[1]))
        intervals += encode_uvarint(int(run_id[2]))
        intervals += encode_uvarint(int(start_scalar))
        intervals += encode_uvarint(int(scalar_count))

    return actors, [len(runs), bytes(meta), bytes(utf8)], [len(deletions), bytes(intervals)]


def _check_snapshot_text(value: Any, index: int) -> Tuple[bytes, List[Any], Dict[str, bool]]:
    """snapshot-text shape; returns the text id, its identity-creating OperationIds (runs and marks:
    an inline atom is a run), and whether it holds formatting marks, inline atoms, and canonical order."""

    what = f"texts[{index}]"
    checked = _check_snapshot_text_schema(value, what)
    text_id = checked["text_id"]
    marks_raw = checked["marks_raw"]
    inlines_raw = checked["inlines_raw"]
    packed = _decode_packed_snapshot_text_streams(checked, what)
    raw_runs = packed["raw_runs"]

    operation_ids: List[Any] = [run[0] for run in raw_runs]
    for position, mark in enumerate(marks_raw):
        check_operation_id(mark[0], f"{what}.marks[{position}].operation-id")
        operation_ids.append(mark[0])
        check_text_anchor(mark[2], f"{what}.marks[{position}].start")
        check_text_anchor(mark[3], f"{what}.marks[{position}].end")
        if bytes(mark[2][0]) != text_id or bytes(mark[3][0]) != text_id:
            raise semantic("InvalidRange", "snapshot mark anchor names another text")
        check_mark_admission(mark[1], mark[4], f"{what}.marks[{position}]")
    marks_encoded = [encode(mark) for mark in marks_raw]
    marks_canonical = all(earlier <= later for earlier, later in zip(marks_encoded, marks_encoded[1:]))

    # ADR-0024 decision 1, admission rules of `inlines`: each entry is [operation-id, inline-kind,
    # value]; the kind and the value are admitted as a change admits them; the entries are strictly
    # ascending by OperationId; and each names a run whose payload is exactly U+FFFC with one scalar.
    inline_keys: List[Tuple[bytes, int, int]] = []
    for position, entry in enumerate(inlines_raw):
        check_operation_id(entry[0], f"{what}.inlines[{position}].operation-id")
        check_inline_kind(entry[1], f"{what}.inlines[{position}].inline-kind")
        check_inline_admission(entry[1], entry[2], f"{what}.inlines[{position}]")
        inline_keys.append(op_key(entry[0]))
    for earlier, later in zip(inline_keys, inline_keys[1:]):
        if earlier >= later:
            raise _structural("snapshot text inline entries are not strictly ascending by operation id")
    if inline_keys:
        inline_set = set(inline_keys)
        bound = 0
        for run_id, _left_ref, _right_ref, chunk, scalar_count, _side in raw_runs:
            if op_key(run_id) in inline_set:
                if chunk != INLINE_UTF8 or scalar_count != 1:
                    raise _structural("snapshot text inline entry names a run that is not exactly one U+FFFC scalar")
                bound += 1
        if bound < len(inline_set):
            raise _structural("snapshot text inline entry names no run of the text")

    validated = _validate_snapshot_text_records(raw_runs, packed["raw_deletions"], marks_raw, what)
    mark_keys = {str(mark[1]) for mark in marks_raw}
    inline_kinds_present = {str(entry[1]) for entry in inlines_raw}
    # ADR-0027 §2.3: TextPolicy::Plain rejects ALL marks (including suggestion keys while deferred)
    # and all inline atoms uniformly across command lowering, materialization, and snapshot admission.
    return text_id, operation_ids, {
        "formatting": bool(marks_raw),
        "inlines": bool(inline_keys),
        "mark_keys": mark_keys,
        "inline_kinds": inline_kinds_present,
        "canonical": validated["runs_and_dels_canonical"] and marks_canonical,
    }


def admit_text_policies(components: List[Dict[str, Any]], text_content_by_id: Dict[bytes, Dict[str, Any]]) -> None:
    """The text policy of an owned text (ADR-0022 decision 4; ADR-0024 decision 1 rule I4 and decision 3
    rule M3; ADR-0027 §2): a text whose owning field is plain holds no mark and no inline atom; a rich
    field with allowed_marks or allowed_inlines holds only marks/inlines in its declared subsets.
    The violation is InvalidSnapshot with the invariant text_ownership."""

    for envelope in components:
        field_map = dict(_map_items(envelope["fields"], "definition fields"))
        for name, text in envelope["owned"].items():
            spec = field_map.get(name)
            content = text_content_by_id.get(bytes(text))
            if spec is None or content is None:
                continue
            policy = _schema_get(spec, "text_policy")
            if policy == "plain":
                if (
                    content.get("formatting")
                    or content.get("mark_keys")
                    or content.get("inlines")
                    or content.get("inline_kinds")
                ):
                    raise _invalid("text_ownership", "a plain text holds a mark or an inline atom")
            elif policy == "rich":
                allowed_marks = _schema_get(spec, "allowed_marks")
                if allowed_marks is not None:
                    allowed_mark_set = set(allowed_marks)
                    present_marks = content.get("mark_keys")
                    if present_marks is not None:
                        if not present_marks <= allowed_mark_set:
                            raise _invalid("text_ownership", f"owned text {name} holds a mark outside allowed_marks")
                    elif not allowed_mark_set and content.get("formatting"):
                        raise _invalid("text_ownership", f"owned text {name} holds a mark when allowed_marks is empty")
                allowed_inlines = _schema_get(spec, "allowed_inlines")
                if allowed_inlines is not None:
                    allowed_inline_set = set(allowed_inlines)
                    present_inlines = content.get("inline_kinds")
                    if present_inlines is not None:
                        if not present_inlines <= allowed_inline_set:
                            raise _invalid("text_ownership", f"owned text {name} holds an inline outside allowed_inlines")
                    elif not allowed_inline_set and content.get("inlines"):
                        raise _invalid("text_ownership", f"owned text {name} holds an inline when allowed_inlines is empty")


def _admit_actor_clock_entries(raw_streams: List[Any]) -> Dict[str, Any]:
    """Wrapper actor-grouped actor-clock admission (ADR-0025)."""

    entries: List[Tuple[Tuple[bytes, int], bytes, List[bytes]]] = []
    seen_change_ids: set = set()
    seen_stream_actors: set = set()
    actor_intervals: Dict[bytes, List[Tuple[int, int]]] = {}
    canonical_ok = True
    prev_actor: Optional[bytes] = None

    for index, raw in enumerate(raw_streams):
        parts = expect_array(raw, 3, f"actor_clock[{index}]")
        id16(parts[0], f"actor_clock[{index}].actor-id")
        actor = bytes(parts[0])
        spans_raw = expect_array(parts[1], None, f"actor_clock[{index}].spans")
        if len(spans_raw) == 0:
            raise Reject("schema", "Structural", "snapshot actor-clock stream must contain at least one span")
        overrides_raw = expect_array(parts[2], None, f"actor_clock[{index}].dep-overrides")

        if prev_actor is not None and prev_actor >= actor:
            canonical_ok = False
        if actor in seen_stream_actors:
            canonical_ok = False
        seen_stream_actors.add(actor)
        prev_actor = actor

        parsed_spans: List[Tuple[int, int, bytes]] = []
        for span_idx, raw_span in enumerate(spans_raw):
            span_parts = expect_array(raw_span, 2, f"actor_clock[{index}].spans[{span_idx}]")
            start_seq = expect_uint(span_parts[0], f"actor_clock[{index}].spans[{span_idx}].start-seq")
            change_ids = expect_bytes(span_parts[1], f"actor_clock[{index}].spans[{span_idx}].change-ids")
            if len(change_ids) == 0 or len(change_ids) % 32 != 0:
                raise _structural("snapshot actor-clock span change_ids must be a non-empty multiple of 32 bytes")
            count = len(change_ids) // 32
            end_seq = start_seq + count - 1
            if end_seq > U64_MAX:
                raise _structural("snapshot actor-clock span sequence overflows u64")
            parsed_spans.append((start_seq, end_seq, bytes(change_ids)))

        parsed_overrides: List[Tuple[int, bool, List[bytes]]] = []
        for ov_idx, raw_ov in enumerate(overrides_raw):
            ov_parts = expect_array(raw_ov, 3, f"actor_clock[{index}].dep-overrides[{ov_idx}]")
            ov_seq = expect_uint(ov_parts[0], f"actor_clock[{index}].dep-overrides[{ov_idx}].seq")
            if ov_seq > U64_MAX:
                raise Reject("semantic", "Codec", "snapshot actor-clock dep-override seq overflows u64")
            include_prev = expect_bool(ov_parts[1], f"actor_clock[{index}].dep-overrides[{ov_idx}].include-prev")
            extra_raw = expect_array(ov_parts[2], None, f"actor_clock[{index}].dep-overrides[{ov_idx}].extra-deps")
            extra_deps: List[bytes] = []
            for dep_pos, dep in enumerate(extra_raw):
                id32(dep, f"actor_clock[{index}].dep-overrides[{ov_idx}].extra-deps[{dep_pos}]")
                extra_deps.append(bytes(dep))
            parsed_overrides.append((ov_seq, include_prev, extra_deps))

        for (prev_s, prev_e, _), (cur_s, _cur_e, _) in zip(parsed_spans, parsed_spans[1:]):
            if prev_s > cur_s:
                canonical_ok = False
            elif prev_e >= cur_s:
                raise _structural("overlapping spans in snapshot actor_clock stream")
            elif prev_e + 1 == cur_s:
                canonical_ok = False

        intervals = actor_intervals.setdefault(actor, [])
        for start_seq, end_seq, _ in parsed_spans:
            intervals.append((start_seq, end_seq))
        sorted_ivs = sorted(intervals)
        for (_s1, e1), (s2, _e2) in zip(sorted_ivs, sorted_ivs[1:]):
            if e1 >= s2:
                raise _structural("snapshot contains duplicate actor-clock identities")

        seq_info: Dict[int, Tuple[Optional[bytes], bytes]] = {}
        for start_seq, _end_seq, change_ids in parsed_spans:
            count = len(change_ids) // 32
            for pos in range(count):
                cid = change_ids[32 * pos : 32 * (pos + 1)]
                if cid in seen_change_ids:
                    raise _structural("snapshot contains duplicate actor-clock identities")
                seen_change_ids.add(cid)
                prev_in_span = None if pos == 0 else change_ids[32 * (pos - 1) : 32 * pos]
                seq_info[start_seq + pos] = (prev_in_span, cid)

        stream_overrides: Dict[int, List[bytes]] = {}
        prev_ov_seq: Optional[int] = None
        for ov_seq, include_prev, extra_deps in parsed_overrides:
            if ov_seq in stream_overrides:
                raise _structural("snapshot contains duplicate dep_override sequence")
            if prev_ov_seq is not None and ov_seq < prev_ov_seq:
                canonical_ok = False
            prev_ov_seq = ov_seq

            info = seq_info.get(ov_seq)
            if info is None:
                raise _structural("snapshot dep_override sequence is outside stream spans")
            prev_in_span, _cid = info

            seen_extra: set = set()
            extra_sorted = True
            prev_extra: Optional[bytes] = None
            for dep in extra_deps:
                if dep in seen_extra:
                    raise _structural("snapshot contains duplicate direct dependencies")
                seen_extra.add(dep)
                if prev_extra is not None and prev_extra > dep:
                    extra_sorted = False
                prev_extra = dep
            if prev_in_span is not None and include_prev and prev_in_span in seen_extra:
                raise _structural("snapshot contains duplicate direct dependencies")

            total_deps = len(extra_deps) + (1 if include_prev else 0)
            if total_deps > MAX_DIRECT_DEPENDENCIES:
                raise semantic("LimitExceeded", f"direct dependencies {total_deps} exceed {MAX_DIRECT_DEPENDENCIES}")

            if not extra_sorted:
                canonical_ok = False
            if prev_in_span is None:
                if include_prev or len(extra_deps) == 0:
                    canonical_ok = False
            else:
                if not include_prev and prev_in_span in seen_extra:
                    canonical_ok = False
                if include_prev and len(extra_deps) == 0:
                    canonical_ok = False

            reconstructed = list(extra_deps)
            if include_prev and prev_in_span is not None:
                reconstructed.append(prev_in_span)
            reconstructed.sort()
            stream_overrides[ov_seq] = reconstructed

        for start_seq, _end_seq, change_ids in parsed_spans:
            count = len(change_ids) // 32
            for pos in range(count):
                seq = start_seq + pos
                prev_in_span, cid = seq_info[seq]
                default_deps = [] if prev_in_span is None else [prev_in_span]
                deps = stream_overrides.get(seq, default_deps)
                entries.append(((actor, seq), cid, deps))

    if not canonical_ok:
        raise _invalid("canonical_cache", "actor_clock is not in canonical form")
    return {"entries": entries}


def unpack_actor_clock_flat(raw_streams: Sequence[Any]) -> List[Tuple[Tuple[bytes, int], bytes, List[bytes]]]:
    """Unpack a valid compact `actor_clock` stream list into flat `((actor, seq), change_id, deps)` entries."""

    return _admit_actor_clock_entries(list(raw_streams))["entries"]


def pack_actor_clock_flat(
    entries: Sequence[Tuple[Tuple[bytes, int], bytes, Sequence[bytes]]],
) -> List[Any]:
    """Pack flat `((actor, seq), change_id, deps)` entries into compact `[actor_id, spans, dep_overrides]` streams."""

    streams: List[Any] = []
    index = 0
    total = len(entries)
    while index < total:
        actor = bytes(entries[index][0][0])
        group: List[Tuple[int, bytes, List[bytes]]] = []
        while index < total and bytes(entries[index][0][0]) == actor:
            group.append((int(entries[index][0][1]), bytes(entries[index][1]), [bytes(d) for d in entries[index][2]]))
            index += 1
        spans: List[List[Any]] = []
        overrides: List[List[Any]] = []
        pos = 0
        while pos < len(group):
            start_seq = group[pos][0]
            cids = bytearray()
            span_items: List[Tuple[int, bytes, List[bytes]]] = []
            while pos < len(group) and (not span_items or group[pos][0] == span_items[-1][0] + 1):
                span_items.append(group[pos])
                cids += group[pos][1]
                pos += 1
            spans.append([start_seq, bytes(cids)])
            for item_idx, (seq, _cid, deps) in enumerate(span_items):
                prev_in_span = None if item_idx == 0 else span_items[item_idx - 1][1]
                if prev_in_span is not None and prev_in_span in deps:
                    include_prev = True
                    extra = list(deps)
                    extra.remove(prev_in_span)
                else:
                    include_prev = False
                    extra = list(deps)
                if len(set(extra)) == len(extra):
                    extra.sort()
                is_default = (
                    (prev_in_span is None and not include_prev and len(extra) == 0)
                    or (prev_in_span is not None and include_prev and len(extra) == 0)
                )
                if not is_default:
                    overrides.append([seq, include_prev, extra])
        streams.append([actor, spans, overrides])
    return streams


def _admit_actor_clock_topology(
    entries: List[Tuple[Tuple[bytes, int], bytes, List[bytes]]],
    actor_max: List[Tuple[bytes, int]],
    heads: List[bytes],
    quarantined: List[bytes],
) -> None:
    """validate_decoded_dependency_topology: ActorClock, Frontier, QuarantineOverlap.

    Order: the frontier budget, per-actor contiguity against actor_max, the
    head checks, quarantine overlap, then each entry's predecessor, self
    dependency, and dependency resolution (a dependency that is not an actor
    clock change identity is ActorClock), then acyclicity, then the frontier
    recomputed from the entries with no dependents.
    """

    if len(heads) > MAX_FRONTIER_HEADS:
        raise Reject("semantic", "LimitExceeded", f"frontier heads {len(heads)} exceed {MAX_FRONTIER_HEADS}")
    expected = iter(actor_max)
    open_group: Optional[Tuple[bytes, int]] = None
    for (actor, sequence), _, _ in entries:
        if open_group is not None and open_group[0] == actor:
            if sequence != open_group[1] + 1:
                raise _invalid("actor_clock", "actor sequences are not contiguous")
            open_group = (actor, sequence)
            continue
        if open_group is not None and next(expected, None) != open_group:
            raise _invalid("actor_clock", "actor maximum does not match the actor clock")
        if sequence != 1:
            raise _invalid("actor_clock", "an actor stream does not start at sequence 1")
        open_group = (actor, 1)
    if open_group is not None and next(expected, None) != open_group:
        raise _invalid("actor_clock", "actor maximum does not match the actor clock")
    if next(expected, None) is not None:
        raise _invalid("actor_clock", "actor maximum names an actor absent from the clock")
    if entries and not heads:
        raise _invalid("frontier", "non-empty actor clock with an empty frontier")
    clock_by_id = {change_id: key for key, change_id, _ in entries}
    maxima = dict(actor_max)
    for head in heads:
        if head not in clock_by_id:
            raise _invalid("frontier", "head is not an actor-clock change identity")
        actor, sequence = clock_by_id[head]
        if maxima.get(actor) != sequence:
            raise _invalid("frontier", "head is not the actor maximum")
    if quarantined and any(change_id in clock_by_id for change_id in quarantined):
        raise _invalid("quarantine_overlap", "a quarantined change is accepted")
    index_of = {change_id: index for index, (_, change_id, _) in enumerate(entries)}
    count = len(entries)
    remaining = [0] * count
    dependent_count = [0] * count
    adjacency: List[List[int]] = [[] for _ in range(count)]
    for index, ((actor, sequence), change_id, dependencies) in enumerate(entries):
        if change_id in dependencies:
            raise _invalid("actor_clock", "a change depends on itself")
        if sequence > 1:
            if index == 0:
                raise _invalid("actor_clock", "sequence without a predecessor")
            (previous_actor, previous_sequence), previous_change, _ = entries[index - 1]
            if previous_actor != actor or previous_sequence != sequence - 1:
                raise _invalid("actor_clock", "predecessor is not the previous sequence")
            if previous_change not in dependencies:
                raise _invalid("actor_clock", "predecessor is not a direct dependency")
        for dependency in dependencies:
            target = index_of.get(dependency)
            if target is None:
                raise _invalid("actor_clock", "direct dependency is not covered by the actor clock")
            dependent_count[target] += 1
            adjacency[target].append(index)
            remaining[index] += 1
    ready = [index for index in range(count) if remaining[index] == 0]
    visited = 0
    while ready:
        index = ready.pop()
        visited += 1
        for dependent in adjacency[index]:
            remaining[dependent] -= 1
            if remaining[dependent] == 0:
                ready.append(dependent)
    if visited != count:
        # A dependency cycle is always the wrapper's ActorClock, whether or not the placement log is
        # empty (planner ruling 6 of RM4.6 P2): the cycle is reported before any placement reduction.
        raise _invalid("actor_clock", "the dependency graph is cyclic")
    computed = sorted(change_id for index, (_, change_id, _) in enumerate(entries) if dependent_count[index] == 0)
    if computed != sorted(heads):
        raise _invalid("frontier", "frontier does not match the entries without dependents")


def _admit_operation_identities(
    operation_ids: List[Any],
    clock_keys: set,
) -> None:
    """validate_operation_identities: index bound, uniqueness, and actor-clock coverage."""

    keys = []
    for operation_id in operation_ids:
        if operation_id[2] >= MAX_OPERATIONS_PER_CHANGE:
            raise _invalid("operation_identity", "operation index exceeds the per-change maximum")
        keys.append(op_key(operation_id))
    if len(set(keys)) != len(keys):
        raise _invalid("operation_identity", "operation identities are not unique")
    for operation_id in operation_ids:
        if (operation_id[0], operation_id[1]) not in clock_keys:
            raise _invalid("operation_identity", "operation identity is not covered by the actor clock")


def admit_snapshot(
    value: Any,
    supported_versions: Sequence[int] = (SNAPSHOT_FORMAT_VERSION,),
    component_budgets: Tuple[int, int] = COMPONENT_BUDGETS,
) -> Dict[str, Any]:
    """Admit a decoded snapshot blob in the order of collab-snapshot decode.

    Stages: format version (UnsupportedArtifactVersion), wrapper epoch and
    actor-clock entries (Structural, CanonicalCache), the nested canonical state
    (Codec, Structural), registry state (InvalidComponentDefinition,
    ComponentRegistryMismatch, operation_identity) and components
    (UnsupportedComponentVersion, InvalidComponentEnvelope), root bindings
    (OwnershipConflict), the placement log (InvalidComponentPlacement), dataset
    registers (InvalidComponentEnvelope), references (InvalidComponentReference), the
    remaining identity lists (Structural), the canonical byte order of every list
    (CanonicalCache), actor-clock topology (ActorClock, Frontier,
    QuarantineOverlap), and finally operation identities (OperationIdentity).
    """

    if not isinstance(value, CborMap):
        raise schema("snapshot must be a map")
    format_index = value.find("snapshot_format_version")
    if format_index is not None:
        format_value = value.items[format_index][1]
        if type(format_value) is int and format_value not in supported_versions:
            raise Reject("version", "UnsupportedArtifactVersion", f"snapshot_format_version {format_value}")
    expect_map(value, SNAPSHOT_KEYS, "snapshot")
    expect_literal(value.get("snapshot_format_version"), SNAPSHOT_FORMAT_VERSION, "snapshot_format_version")
    wrapper_epoch = value.get("canonical_state_epoch")
    if type(wrapper_epoch) is not int:
        raise schema("canonical_state_epoch must be an integer")
    if wrapper_epoch != SNAPSHOT_FORMAT_VERSION:
        raise _invalid("canonical_cache", "wrapper epoch differs from the snapshot format version")
    nested_bytes = expect_bytes(value.get("canonical_state"), "canonical_state")
    admitted_clock = _admit_actor_clock_entries(expect_array(value.get("actor_clock"), None, "actor_clock"))
    entries = admitted_clock["entries"]
    clock_keys = {key for key, _, _ in entries}

    try:
        nested = decode(nested_bytes, snapshot_limits())
    except CborError as error:
        raise Reject("semantic", "Codec", f"nested canonical_state: {error.kind}") from None
    state = _expect_map_with_optional(nested, CANONICAL_STATE_KEYS, CANONICAL_STATE_OPTIONAL_KEYS, "canonical-state")
    expect_literal(state.get("canonical_state_epoch"), CANONICAL_STATE_EPOCH, "canonical_state_epoch")
    if state.get("canonical_state_epoch") != wrapper_epoch:
        raise _structural("snapshot wrapper and nested canonical-state epochs differ")
    registry = admit_registry(state.get("component_registry"), clock_keys)
    scope_policy_admitted: Optional[Dict[str, Any]] = None
    if state.find("scope_policy") is not None:
        scope_policy_admitted = admit_scope_policy_state(state.get("scope_policy"), clock_keys)
    effective_scope_policy = None if scope_policy_admitted is None else scope_policy_admitted["effective"]
    scope = expect_bytes(state.get("scope_id"), "scope_id")
    id16(state.get("scope_id"), "scope_id")
    components: List[Dict[str, Any]] = []
    component_ids: List[bytes] = []
    for index, raw in enumerate(expect_array(state.get("components"), None, "components")):
        envelope = check_component_envelope(raw, index)
        entry = registry["by_hash"].get(envelope["definition_hash"])
        if entry is None or (entry["type_id"], entry["version"]) != (envelope["type_id"], envelope["version"]):
            raise _kernel("UnsupportedComponentVersion", f"{envelope['type_id']}@{envelope['version']} is not pinned to a registry entry of its key and hash")
        envelope["profile"] = entry["profile"]
        envelope["fields"] = entry["fields"]
        if envelope["state_scope"] != scope or envelope["component_id"] in component_ids:
            raise _kernel("InvalidComponentEnvelope", "component scope or identity is invalid")
        component_ids.append(envelope["component_id"])
        components.append(envelope)
    # Root bindings (ADR-0022 decision 2.3, RT1): [0, text-id, created-by]. The text identity is the
    # derivation of its creating operation 36.
    roots: List[bytes] = []
    root_creators: Dict[bytes, Any] = {}
    for index, raw in enumerate(expect_array(state.get("root_owned_resources"), None, "root_owned_resources")):
        triple = expect_array(raw, 3, f"root_owned_resources[{index}]")
        expect_literal(triple[0], 0, f"root_owned_resources[{index}].kind")
        id16(triple[1], f"root_owned_resources[{index}].text-id")
        check_operation_id(triple[2], f"root_owned_resources[{index}].created-by")
        if triple[1] != derive_root_text_id(triple[2]):
            raise _kernel("OwnershipConflict", "a root binding is not the derivation of its creating operation")
        if triple[1] in roots:
            raise _kernel("OwnershipConflict", "duplicate root-owned text binding")
        roots.append(bytes(triple[1]))
        root_creators[bytes(triple[1])] = triple[2]
    placement = _admit_placement_in_snapshot(
        state.get("component_placement"), component_ids, components, component_budgets
    )
    # Generic durable state (ADR-0022 decision 4): every component is of one of the three profiles of
    # decision 5, and the registers of each are checked against the fields of its admitted
    # definition, with the causal relation of the actor clock (rule R1), then against the dataset
    # rules of ADR-0023. The reference reports every violation of the durable state as one class,
    # InvalidComponentEnvelope, whatever the register rule that it breaks.
    happens_before = snapshot_happens_before(entries)
    for envelope in components:
        try:
            admit_component_durable_state(
                envelope["durable"], envelope["fields"], clock_keys, envelope["created_by"], happens_before,
                causal=False,
            )
            if envelope["profile"] == DATASET_PROFILE:
                admit_dataset_state(envelope["durable"])
        except Reject as reject:
            if reject.error == "InvalidComponentEnvelope":
                raise
            raise _kernel("InvalidComponentEnvelope", reject.detail) from None
    # References (ADR-0022 rules C5 and O4).
    admit_component_references(components, scope)
    actor_max_raw = expect_array(state.get("actor_max"), None, "actor_max")
    actor_max: List[Tuple[bytes, int]] = []
    seen_actors: set = set()
    for index, pair in enumerate(actor_max_raw):
        parts = expect_array(pair, 2, f"actor_max[{index}]")
        id16(parts[0], f"actor_max[{index}].actor-id")
        check_actor_sequence(parts[1], f"actor_max[{index}].actor-sequence")
        if parts[0] in seen_actors:
            raise _structural("snapshot contains duplicate actor maxima")
        seen_actors.add(parts[0])
        actor_max.append((bytes(parts[0]), parts[1]))
    heads: List[bytes] = []
    for index, head in enumerate(expect_array(state.get("heads"), None, "heads")):
        id32(head, f"heads[{index}]")
        if head in heads:
            raise _structural("snapshot contains duplicate heads")
        heads.append(bytes(head))
    operation_ids: List[Any] = []
    text_ids: List[bytes] = []
    text_operations_by_id: Dict[bytes, List[Any]] = {}
    text_content_by_id: Dict[bytes, Dict[str, bool]] = {}
    texts_canonical = True
    for index, item in enumerate(expect_array(state.get("texts"), None, "texts")):
        text_id, text_operations, text_content = _check_snapshot_text(item, index)
        if text_id in text_ids:
            raise _structural("snapshot contains duplicate text ids")
        text_ids.append(text_id)
        text_operations_by_id[text_id] = text_operations
        text_content_by_id[text_id] = text_content
        texts_canonical = texts_canonical and text_content["canonical"]
        operation_ids.extend(text_operations)
    # Derived identities of every component (ADR-0022 decision 2.1): no component has a host-chosen
    # identity.
    for envelope in components:
        check_generic_identity(envelope, text_ids)
    # Ownership (collab-snapshot ComponentKernelMetadata state build): each text has at most one
    # owner, and the root bindings and the owned texts of the components are an exact partition of
    # the texts of the snapshot (ADR-0022 decision 2.3): no text without an owner, no owner without
    # a text, and no text with two owners.
    owned_texts = [text for envelope in components for text in envelope["owned"].values()]
    if len(set(owned_texts)) != len(owned_texts):
        raise _kernel("OwnershipConflict", "a text is owned by two component fields")
    if sorted(roots + owned_texts) != sorted(text_ids):
        raise _kernel("OwnershipConflict", "the root bindings and the owned texts differ from the texts of the snapshot")
    comment_ids: List[bytes] = []
    comment_operations: List[Any] = []
    comment_threads: List[Any] = []
    for index, comment in enumerate(expect_array(state.get("comments"), None, "comments")):
        check_comment_thread(comment, f"comments[{index}]")
        # ADR-0024 rule K1 with SPEC-010: the two anchors of a thread name one text.
        if bytes(comment[1][0][0]) != bytes(comment[1][1][0]):
            raise semantic("InvalidRange", "comment anchor spans two texts")
        if comment[0] in comment_ids:
            raise _structural("snapshot contains duplicate comment ids")
        comment_ids.append(bytes(comment[0]))
        # ADR-0024 decision 5: one message body is never empty, and both lists are strictly
        # ascending by operation-id (so each holds unique operations).
        for entry in comment[3]:
            if entry[1][1] == "":
                raise semantic("InvalidRange", "comment message is empty")
        message_keys = [op_key(entry[0]) for entry in comment[3]]
        if any(left >= right for left, right in zip(message_keys, message_keys[1:])):
            raise _structural("comment messages must be strictly ascending by OperationId")
        status_keys = [op_key(candidate[0]) for candidate in comment[2]]
        if any(left >= right for left, right in zip(status_keys, status_keys[1:])):
            raise _structural("register candidates must be strictly ascending by OperationId")
        # Rule K7: the comment identity is derived from the operation 80 that wrote one message.
        if not any(derive_comment_id(entry[0]) == bytes(comment[0]) for entry in comment[3]):
            raise _invalid("component_key", "comment identity is not derived from one of its messages")
        # Rule K7: every status candidate and every message is an operation of the accepted
        # history; the creating operation is both, so each thread contributes each operation once.
        recorded = {}
        for item in list(comment[2]) + list(comment[3]):
            recorded[op_key(item[0])] = item[0]
        comment_operations.extend(recorded[key] for key in sorted(recorded))
        comment_threads.append(comment)
    quarantined: List[bytes] = []
    for index, change_id in enumerate(expect_array(state.get("quarantined"), None, "quarantined")):
        id32(change_id, f"quarantined[{index}]")
        if change_id in quarantined:
            raise _structural("snapshot contains duplicate quarantined changes")
        quarantined.append(bytes(change_id))
    # Placement coverage is decided while the kernel state is encoded.
    for entry in placement["log"]:
        if (entry[0][0], entry[0][1]) not in clock_keys:
            raise _kernel("InvalidComponentPlacement", "placement operation is not covered by the actor clock")
    # The placement reduction: the oracle's own naive batch reducer recomputes (states, diagnostics)
    # from the log and the actor clock, and the claimed ones must equal them (ADR-0022 decision 8,
    # rules O1 and the table of 8.2, RM4.6 P2; ADR-0027; ADR-0028). It runs where the reference
    # encodes the kernel state.
    admit_placement_reduction(placement, components, registry, entries, effective_scope_policy=effective_scope_policy)
    if any(seq == 0 for (_, seq), _, _ in entries):
        raise _invalid("actor_clock", "actor sequence must start at 1")
    # The creator of every root text is part of the accepted history that the actor clock records
    # (the coverage of a registry provenance, rule R-i, applied to the operation 36).
    for creator in root_creators.values():
        if (creator[0], creator[1]) not in clock_keys:
            raise _invalid("operation_identity", "a root text creator is not covered by the actor clock")
    # Canonical byte order of every list (the canonical re-encode comparison).
    canonical = (
        actor_max == sorted(actor_max)
        and heads == sorted(heads)
        and quarantined == sorted(quarantined)
        and text_ids == sorted(text_ids)
        and texts_canonical
        and comment_ids == sorted(comment_ids)
        and component_ids == sorted(component_ids)
        and roots == sorted(roots)
    )
    if not canonical:
        raise _invalid("canonical_cache", "a canonical list is not in canonical order")
    _admit_actor_clock_topology(entries, actor_max, heads, quarantined)
    for component in components:
        operation_ids.append(component["created_by"])
    operation_ids.extend(root_creators.values())
    # The explicit placement log excludes the entry that places a component in the
    # operation that created it (collab-snapshot decode_state), so those are skipped.
    created_by = {component["component_id"]: op_key(component["created_by"]) for component in components}
    for entry in placement["log"]:
        if created_by.get(entry[1]) != op_key(entry[0]):
            operation_ids.append(entry[0])
    operation_ids.extend(comment_operations)
    if scope_policy_admitted is not None:
        operation_ids.extend(scope_policy_admitted["operation_ids"])
    _admit_operation_identities(operation_ids, clock_keys)
    # ADR-0027 SP4 causal invariants for scope_policy: all entries are pairwise concurrent, and
    # no ScopeRoot placement in component_placement.log causally precedes any scope_policy entry.
    if scope_policy_admitted is not None:
        sp_keys = [op_key(item[0]) for item in scope_policy_admitted["entries"]]
        for position, left in enumerate(sp_keys):
            for right in sp_keys[position + 1 :]:
                if left[0] == right[0] or happens_before(left, right) or happens_before(right, left):
                    raise _structural("scope_policy entries must be pairwise concurrent (ADR-0027 SP4)")
        for pl_entry in placement["log"]:
            pl_action = pl_entry[2]
            if pl_action[0] in (0, 1, 4) and pl_action[1][0] == 0:
                pl_key = op_key(pl_entry[0])
                for sp_key in sp_keys:
                    if happens_before(pl_key, sp_key):
                        raise _structural("a ScopeRoot placement causally precedes a scope_policy entry (ADR-0027 SP4)")
    # The actor clock is admitted: the registers are checked against it (rule R1), as the reference
    # does after the wrapper validation, so a malformed clock reports the wrapper class.
    for envelope in components:
        try:
            admit_register_causality(envelope["durable"], envelope["fields"], clock_keys, happens_before)
        except Reject as reject:
            if reject.error == "InvalidComponentEnvelope":
                raise
            raise _kernel("InvalidComponentEnvelope", reject.detail) from None
    # Rule O1 at admission (ADR-0022 decision 1): the 129 of a component happens before every use of
    # the component that the snapshot records, decided from the same actor clock.
    for envelope in components:
        admit_creation_precedes_registers(envelope, happens_before)
    admit_creation_precedes_placements(components, placement["log"], happens_before)
    # The text policy of an owned text (ADR-0022 decision 4; ADR-0024 decision 1 rule I4 and decision 3
    # rule M3): a text whose owning field is plain holds no formatting mark and no inline atom. The
    # insert and delete suggestion marks are review metadata and stay admissible.
    admit_text_policies(components, text_content_by_id)
    # Rule O1a for texts (ADR-0022 decision 2.3): every run and mark of a text happens after the
    # creator of the text, the operation 36 of a root text or the 129 of the owning component.
    creators: Dict[bytes, Any] = dict(root_creators)
    for envelope in components:
        for text in envelope["owned"].values():
            creators[bytes(text)] = envelope["created_by"]
    for text_id, text_operations in text_operations_by_id.items():
        creator = creators.get(text_id)
        if creator is None:
            continue
        for operation in text_operations:
            if not happens_before(op_key(creator), op_key(operation)):
                raise _invalid("text_ownership", "a run or mark of a text does not follow the creator of the text")
    # The causal rules of comment threads, decided from the same actor clock: the operation 80 of a
    # thread follows the creator of the anchored text (ADR-0022 decision 2.3), every reply and every
    # status candidate follows that operation 80 (ADR-0024 rule K5), and the status candidates are
    # pairwise concurrent (ADR-0024 rule K7 by ADR-0022 rule R1).
    for comment in comment_threads:
        creating = next(
            entry[0] for entry in comment[3] if derive_comment_id(entry[0]) == bytes(comment[0])
        )
        text_creator = creators.get(bytes(comment[1][0][0]))
        if text_creator is not None and not happens_before(op_key(text_creator), op_key(creating)):
            raise _invalid("text_ownership", "a comment thread does not follow the creator of its text")
        recorded = {op_key(item[0]) for item in list(comment[2]) + list(comment[3])}
        for key in sorted(recorded):
            if key != op_key(creating) and not happens_before(op_key(creating), key):
                raise _invalid("operation_identity", "a comment operation does not follow the creation of its thread")
        status_keys = [op_key(candidate[0]) for candidate in comment[2]]
        for position, left in enumerate(status_keys):
            for right in status_keys[position + 1:]:
                if left[0] == right[0] or happens_before(left, right) or happens_before(right, left):
                    raise _invalid("operation_identity", "comment status candidates are not pairwise concurrent")
    # SPEC-010: a thread is anchored on a text that the snapshot holds.
    for comment in comment_threads:
        if bytes(comment[1][0][0]) not in text_ids:
            raise _invalid("anchor", "a comment thread is anchored on a text that the snapshot does not hold")
    return {
        "nested_bytes": nested_bytes,
        "nested": nested,
        "state": state,
        "registry": registry,
        "components": components,
        "heads": heads,
        "actor_max": actor_max,
        "entries": entries,
        "quarantined": quarantined,
        "scope_policy": scope_policy_admitted,
    }


def admit_snapshot_bytes(
    blob: bytes,
    supported_versions: Sequence[int] = (SNAPSHOT_FORMAT_VERSION,),
    component_budgets: Tuple[int, int] = COMPONENT_BUDGETS,
) -> Dict[str, Any]:
    """Strict decode under the snapshot profile, then admission.

    Mirrors collab-snapshot decode_canonical: when the snapshot profile rejects
    a byte string that exceeds its per-payload ceiling and the wrapper parses
    as a versioned snapshot under the snapshot-wrapper profile, the version
    check runs first, so an unsupported version wins over the nested size.
    """

    value = decode(blob, snapshot_limits())
    return admit_snapshot(value, supported_versions, component_budgets)




# ---------------------------------------------------------------------------
# Generic component durable state (RM4.5 R2 item G0a). ADR-0022 decision 4: every profile_state
# value and every profile_map entry is one causal register. Rules R1 (sorted, pairwise distinct
# candidates; every candidate covered by the actor clock; pairwise concurrent), R4 (a value validates
# against its schema when admitted), P5 (a map key validates against key_schema), and P6 (Clear is
# valid only for an optional profile_state field or a profile_map key).


GENERIC_REGISTER_PROFILES = ("core.generic.v1", "core.dataset.v3", "core.derived-view.v1")


def _map_items(value: Any, what: str) -> List[Tuple[Any, Any]]:
    if isinstance(value, CborMap):
        return list(value.items)
    if isinstance(value, dict):
        return list(value.items())
    raise schema(f"{what} must be a map")


def _schema_get(schema_value: Any, key: str) -> Any:
    for name, item in _map_items(schema_value, "value schema"):
        if name == key:
            return item
    return None


def value_matches_schema(value: Any, schema_value: Any) -> bool:
    """The closed value-schema grammar of ADR-0022 decision 4 applied to one canonical value."""

    kind = _schema_get(schema_value, "type")
    if kind == "any":
        return True
    if kind == "null":
        return value is None
    if kind == "bool":
        return isinstance(value, bool)
    if kind == "int":
        if not (type(value) is int):
            return False
        low, high = _schema_get(schema_value, "min"), _schema_get(schema_value, "max")
        return (low is None or value >= low) and (high is None or value <= high)
    if kind == "text":
        if not isinstance(value, str):
            return False
        limit = _schema_get(schema_value, "max_bytes")
        if limit is not None and len(value.encode("utf-8")) > limit:
            return False
        allowed = _schema_get(schema_value, "enum")
        if allowed is not None and value not in allowed:
            return False
        text_format = _schema_get(schema_value, "format")
        return text_format is None or text_matches_format(text_format, value)
    if kind == "bytes":
        if not isinstance(value, bytes):
            return False
        exact = _schema_get(schema_value, "exact_size")
        limit = _schema_get(schema_value, "max_bytes")
        return (exact is None or len(value) == exact) and (limit is None or len(value) <= limit)
    if kind == "array":
        if not isinstance(value, list):
            return False
        limit = _schema_get(schema_value, "max_items")
        if limit is not None and len(value) > limit:
            return False
        item_schema = _schema_get(schema_value, "items")
        return all(value_matches_schema(item, item_schema) for item in value)
    if kind == "record":
        if not isinstance(value, (CborMap, dict)):
            return False
        pairs = _map_items(value, "record value")
        if any(not isinstance(name, str) for name, _ in pairs):
            return False
        present = {name: item for name, item in pairs}
        fields = _map_items(_schema_get(schema_value, "fields"), "record fields")
        declared = {name: spec for name, spec in fields}
        for name, spec in fields:
            optional = _schema_get(spec, "optional") is True
            if name not in present:
                if not optional:
                    return False
                continue
            if not value_matches_schema(present[name], _schema_get(spec, "schema")):
                return False
        if _schema_get(schema_value, "open") is not True:
            return all(name in declared for name in present)
        return True
    if kind == "one_of":
        return any(value_matches_schema(value, option) for option in _schema_get(schema_value, "options"))
    return False


def same_actor_happens_before(candidate: Tuple[bytes, int, int], current: Tuple[bytes, int, int]) -> bool:
    """Within one actor the operations are ordered by (sequence, index); across actors the snapshot
    probes carry no dependency edges, so they are concurrent."""

    return candidate[0] == current[0] and (candidate[1], candidate[2]) < (current[1], current[2])


def admit_profile_register(
    value: Any,
    what: str,
    clock_keys: set,
    optional: bool,
    schema_value: Optional[Any],
    happens_before: Callable[[Tuple[bytes, int, int], Tuple[bytes, int, int]], bool] = same_actor_happens_before,
    causal: bool = True,
) -> None:
    """A register is [+ [operation-id, mark-value]] (rules R1 and R4, P6). With `causal` false the
    clock coverage and the antichain are left to `admit_register_causality`, which the snapshot
    admission runs after it has admitted the actor clock."""

    candidates = expect_min_array(value, 1, what)
    previous: Optional[Tuple[bytes, int, int]] = None
    seen: set = set()
    keys: List[Tuple[bytes, int, int]] = []
    for index, candidate in enumerate(candidates):
        pair = expect_array(candidate, 2, f"{what}[{index}]")
        check_operation_id(pair[0], f"{what}[{index}].operation-id")
        check_mark_value(pair[1], f"{what}[{index}].mark-value")
        key = op_key(pair[0])
        if key in seen:
            raise _structural(f"{what} repeats a candidate identity")
        if previous is not None and key < previous:
            raise _invalid("canonical_cache", f"{what} candidates are not sorted by OperationId bytes")
        seen.add(key)
        previous = key
        if causal and (pair[0][0], pair[0][1]) not in clock_keys:
            raise _invalid("operation_identity", f"{what} candidate is not covered by the actor clock")
        if pair[1][0] == 0:
            if not optional:
                raise _structural(f"{what} clears a required field")
        elif schema_value is not None and not value_matches_schema(pair[1][1], schema_value):
            raise _structural(f"{what} value does not match its value schema")
        keys.append(key)
    if causal:
        _check_antichain(keys, what, happens_before)


def _check_antichain(
    keys: List[Tuple[bytes, int, int]],
    what: str,
    happens_before: Callable[[Tuple[bytes, int, int], Tuple[bytes, int, int]], bool],
) -> None:
    """Rule R1: no two candidates are comparable. One actor is a chain, so two candidates of one
    actor are refused first; the pairs that remain come from distinct actors."""

    if len({key[0] for key in keys}) != len(keys):
        raise _structural(f"{what} holds two candidates of one actor")
    for position, left in enumerate(keys):
        for right in keys[position + 1:]:
            if happens_before(left, right) or happens_before(right, left):
                raise _structural(f"{what} candidates are not pairwise concurrent")


def admit_register_causality(
    durable: Any,
    fields: Any,
    clock_keys: set,
    happens_before: Callable[[Tuple[bytes, int, int], Tuple[bytes, int, int]], bool],
) -> None:
    """The causal half of rule R1 for every register of one component: each candidate is covered by
    the actor clock, and the candidates of one register are pairwise concurrent. The structure of the
    registers was admitted before."""

    definition = {name: spec for name, spec in _map_items(fields, "definition fields")}
    for name, value in _map_items(durable, "durable-state"):
        kind = _schema_get(definition[name], "kind")
        registers = [(f"durable-state.{name}", value)] if kind == "profile_state" else [
            (f"durable-state.{name}[{key}]", register) for key, register in _map_items(value, f"durable-state.{name}")
        ]
        for what, register in registers:
            keys = [op_key(candidate[0]) for candidate in register]
            for key in keys:
                if (key[0], key[1]) not in clock_keys:
                    raise _invalid("operation_identity", f"{what} candidate is not covered by the actor clock")
            _check_antichain(keys, what, happens_before)


def admit_creation_precedes_registers(
    envelope: Dict[str, Any],
    happens_before: Callable[[Tuple[bytes, int, int], Tuple[bytes, int, int]], bool],
) -> None:
    """Rule O1 for the registers of one component: every candidate is the creating operation itself
    (the initial values of the 129) or happens after it. Operations of one actor are a chain, so a
    candidate of the creating change counts by its operation index; every other operation is related
    through the direct dependencies of the actor clock."""

    creation = op_key(envelope["created_by"])
    definition = {name: spec for name, spec in _map_items(envelope["fields"], "definition fields")}
    for name, value in _map_items(envelope["durable"], "durable-state"):
        kind = _schema_get(definition[name], "kind")
        registers = [(f"durable-state.{name}", value)] if kind == "profile_state" else [
            (f"durable-state.{name}[{key}]", register) for key, register in _map_items(value, f"durable-state.{name}")
        ]
        for what, register in registers:
            for candidate in register:
                key = op_key(candidate[0])
                if key != creation and not happens_before(creation, key):
                    raise _kernel(
                        "InvalidComponentEnvelope", f"{what} candidate does not follow the creation of its component"
                    )


def _placement_named_components(action: Any) -> List[bytes]:
    """The components that a placement action names: the parent of its slot target and its block
    anchors. The tags 0, 1 and 4 (attach, move, restore) carry a target and two block references; a
    slot target is [1, parent, slot] and a component anchor is [2, component]."""

    if action[0] not in (0, 1, 4):
        return []
    named: List[bytes] = []
    if action[1][0] == 1:
        named.append(action[1][1])
    for anchor in (action[2], action[3]):
        if anchor[0] == 2:
            named.append(anchor[1])
    return named


def _target_tuple(raw: Any) -> Tuple[Any, ...]:
    """A placement target [0] or [1, parent, slot] as the reducer's tuple."""

    return ("root",) if raw[0] == 0 else ("slot", bytes(raw[1]), raw[2])


def _block_tuple(raw: Any) -> Tuple[Any, ...]:
    """A block reference [0], [1], or [2, component] as the reducer's tuple."""

    if raw[0] == 0:
        return ("start",)
    if raw[0] == 1:
        return ("end",)
    return ("component", bytes(raw[1]))


def _action_tuple(raw: Any) -> Tuple[Any, ...]:
    """A placement action as the reducer's tuple: 0 attach, 1 move, 2 detach, 3 tombstone, 4 restore."""

    names = {0: "attach", 1: "move", 4: "restore"}
    if raw[0] in names:
        return (names[raw[0]], _target_tuple(raw[1]), _block_tuple(raw[2]), _block_tuple(raw[3]))
    return ("detach",) if raw[0] == 2 else ("tombstone",)


def _lifecycle_tuple(raw: Any) -> Tuple[Any, ...]:
    """A canonical lifecycle [0, target, index], [1], or [2] as the reducer's tuple."""

    if raw[0] == 0:
        return ("attached", _target_tuple(raw[1]), raw[2])
    return ("detached",) if raw[0] == 1 else ("tombstoned",)


def admit_placement_claims(
    placement: Dict[str, List[Any]],
    component_ids: List[bytes],
    components: Sequence[Dict[str, Any]],
    component_budgets: Tuple[int, int] = COMPONENT_BUDGETS,
) -> None:
    """The decode-time checks of the claimed states and diagnostics (collab-snapshot decode_state):
    the states are strictly ascending by component and name every component once, the live and the
    tombstoned components each fit their budget (rule B-4), a diagnostic names a component of the
    snapshot, and no entry places a component in the operation that created it."""

    created_by = {component["component_id"]: op_key(component["created_by"]) for component in components}
    for entry in placement["log"]:
        if created_by.get(entry[1]) == op_key(entry[0]):
            raise _kernel("InvalidComponentPlacement", "a placement operation is the creation of its component")
    previous: Optional[bytes] = None
    for entry in placement["states"]:
        if (previous is not None and previous >= entry[0]) or entry[0] not in component_ids:
            raise _kernel("InvalidComponentPlacement", "placement states are not ascending or name an unknown component")
        previous = bytes(entry[0])
    if len(placement["states"]) != len(component_ids):
        raise _kernel("InvalidComponentPlacement", "placement states do not name every component")
    # Rule B-4: a lifecycle tag of 2 is Tombstoned, and the tags 0 (Attached) and 1 (Detached) are live.
    tombstoned = sum(1 for entry in placement["states"] if entry[1][0] == 2)
    live = len(placement["states"]) - tombstoned
    live_budget, tombstoned_budget = component_budgets
    if live > live_budget:
        raise semantic("LimitExceeded", f"{live} live components per scope, above {live_budget}")
    if tombstoned > tombstoned_budget:
        raise semantic("LimitExceeded", f"{tombstoned} tombstoned components per scope, above {tombstoned_budget}")
    for entry in placement["diagnostics"]:
        if entry[1] not in component_ids:
            raise _kernel("InvalidComponentPlacement", "a placement diagnostic names an unknown component")


def _placement_causal_graph_sanity(entries: List[Tuple[Tuple[bytes, int], bytes, List[bytes]]]) -> None:
    """What the reference reports while it builds the causal graph of a snapshot that has a placement
    log: a dependency outside the clock, a cycle, a clock that is not contiguous, and a missing
    same-actor predecessor edge are all the wrapper's ActorClock (planner ruling 6)."""

    covered = {change_id for _, change_id, _ in entries}
    for _, change_id, dependencies in entries:
        if any(dependency not in covered for dependency in dependencies):
            raise _invalid("actor_clock", "a direct dependency is not covered by the actor clock")
    highest: Dict[bytes, int] = {}
    present = {key for key, _, _ in entries}
    for (actor, sequence), _, _ in entries:
        highest[actor] = max(highest.get(actor, 0), sequence)
    for actor, maximum in highest.items():
        if any((actor, sequence) not in present for sequence in range(1, maximum + 1)):
            raise _invalid("actor_clock", "an actor stream is not contiguous")
    by_key = {key: (change_id, dependencies) for key, change_id, dependencies in entries}
    for (actor, sequence), change_id, dependencies in entries:
        previous = by_key.get((actor, sequence - 1))
        if sequence > 1 and previous is not None and previous[0] not in dependencies:
            raise _invalid("actor_clock", "a change lacks its same-actor predecessor edge")
    remaining = {change_id: len(dependencies) for _, change_id, dependencies in entries}
    dependents: Dict[bytes, List[bytes]] = {}
    for _, change_id, dependencies in entries:
        for dependency in dependencies:
            dependents.setdefault(dependency, []).append(change_id)
    ready = [change_id for change_id, count in remaining.items() if count == 0]
    visited = 0
    while ready:
        current = ready.pop()
        visited += 1
        for dependent in dependents.get(current, ()):
            remaining[dependent] -= 1
            if remaining[dependent] == 0:
                ready.append(dependent)
    if visited != len(entries):
        raise _invalid("actor_clock", "the dependency graph is cyclic")


def admit_placement_reduction(
    placement: Dict[str, List[Any]],
    components: Sequence[Dict[str, Any]],
    registry: Dict[str, Any],
    clock_entries: List[Tuple[Tuple[bytes, int], bytes, List[bytes]]],
    effective_scope_policy: Optional[Dict[str, Any]] = None,
) -> None:
    """Recomputes (states, diagnostics) of the placement log with the independent naive batch reducer
    and requires the claimed ones to equal them (InvalidComponentPlacement otherwise)."""

    log = placement["log"]
    clock_keys = {key for key, _, _ in clock_entries}
    if log:
        _placement_causal_graph_sanity(clock_entries)
    change_of = {key: change_id for key, change_id, _ in clock_entries}
    dependencies = {change_id: deps for _, change_id, deps in clock_entries}
    happens_before = _reducer.make_happens_before(change_of, dependencies)
    world: Dict[bytes, Dict[str, Any]] = {}
    for component in components:
        entry = registry["by_hash"][component["definition_hash"]]
        unique_fields: Dict[str, bytes] = {}
        immutable_fields: Dict[str, bytes] = {}
        immutable_field_names: set = set()
        durable_map = dict(_map_items(component["durable"], "durable-state"))
        for fname, fspec in _map_items(entry["fields"], "definition fields"):
            if _schema_get(fspec, "kind") == "profile_state":
                is_imm = _schema_get(fspec, "immutable") is True
                is_uniq = _schema_get(fspec, "unique_among_siblings") is True
                if is_imm:
                    immutable_field_names.add(fname)
                if (is_imm or is_uniq) and fname in durable_map:
                    reg = durable_map[fname]
                    if reg and reg[0][1][0] == 1:
                        val_bytes = encode(reg[0][1][1])
                        if is_imm:
                            immutable_fields[fname] = val_bytes
                        if is_uniq:
                            unique_fields[fname] = val_bytes
        world[component["component_id"]] = {
            "created_by": op_key(component["created_by"]),
            "key": (component["type_id"], component["version"]),
            "slots": entry["slots"],
            "capabilities": set(entry.get("capabilities", ())),
            "unique_fields": unique_fields,
            "immutable_fields": immutable_fields,
            "immutable_field_names": immutable_field_names,
            "root_placeable": entry["root_placeable"],
        }
    entries = [(op_key(item[0]), bytes(item[1]), _action_tuple(item[2])) for item in log]
    # The premise of an ordered replay (rule O1): every component that an entry names and that the
    # snapshot holds has its 129 before the entry.
    for operation, component, action in entries:
        named = [component]
        if action[0] in ("attach", "move", "restore"):
            if action[1][0] == "slot":
                named.append(action[1][1])
            named.extend(ref[1] for ref in (action[2], action[3]) if ref[0] == "component")
        for identity in named:
            if identity in world and not happens_before(world[identity]["created_by"], operation):
                raise _kernel("InvalidComponentPlacement", "a placement entry does not follow the creation of a component it names")
    states, diagnostics = _reducer.reduce_log(
        entries, world, happens_before, effective_scope_policy=effective_scope_policy
    )
    claimed_states = {bytes(item[0]): _lifecycle_tuple(item[1]) for item in placement["states"]}
    if claimed_states != states:
        raise _kernel("InvalidComponentPlacement", "the claimed lifecycle states differ from the replay of the placement log")
    claimed_diagnostics = [(op_key(item[0]), bytes(item[1]), item[2][0]) for item in placement["diagnostics"]]
    if claimed_diagnostics != diagnostics:
        raise _kernel("InvalidComponentPlacement", "the claimed diagnostics differ from the replay of the placement log")
    del clock_keys


def admit_creation_precedes_placements(
    components: Sequence[Dict[str, Any]],
    log: Sequence[Any],
    happens_before: Callable[[Tuple[bytes, int, int], Tuple[bytes, int, int]], bool],
) -> None:
    """Rule O1 for the placement log: every entry happens after the 129 of the component that it
    places and of every component that its action names. A component that the snapshot does not hold
    has no creation to compare with, so an anchor that names one stays a recorded diagnostic of the
    reducer (ADR-0022 decision 8.2)."""

    created_by = {component["component_id"]: op_key(component["created_by"]) for component in components}
    for entry in log:
        operation = op_key(entry[0])
        for component_id in [entry[1], *_placement_named_components(entry[2])]:
            creation = created_by.get(component_id)
            if creation is not None and not happens_before(creation, operation):
                raise _kernel(
                    "InvalidComponentPlacement", "a placement entry does not follow the creation of a component it names"
                )


def admit_component_durable_state(
    durable: Any,
    fields: Any,
    clock_keys: set,
    created_by: Optional[Any] = None,
    happens_before: Callable[[Tuple[bytes, int, int], Tuple[bytes, int, int]], bool] = same_actor_happens_before,
    causal: bool = True,
) -> None:
    """Checks the durable state of one generic component against its definition fields.

    `fields` maps each field name to its definition entry (`kind`, `required`, `value_schema`,
    `key_schema`), in CborMap or dict form. Owned, reference, and local fields never appear in the
    durable state (rule P2), and a required profile_state field must be present. When `created_by`
    is given, an immutable profile_state field holds exactly one Set candidate, written by the
    creating operation (rule P4).
    """

    definition = {name: spec for name, spec in _map_items(fields, "definition fields")}
    present: set = set()
    for name, value in _map_items(durable, "durable-state"):
        if not isinstance(name, str):
            raise schema("durable-state key must be text")
        spec = definition.get(name)
        if spec is None:
            raise _structural(f"durable-state field {name} is not in the definition")
        kind = _schema_get(spec, "kind")
        required = _schema_get(spec, "required") is True
        if kind == "profile_state":
            admit_profile_register(
                value, f"durable-state.{name}", clock_keys,
                optional=not required, schema_value=_schema_get(spec, "value_schema"),
                happens_before=happens_before, causal=causal,
            )
            if created_by is not None and _schema_get(spec, "immutable") is True:
                if len(value) != 1 or op_key(value[0][0]) != op_key(created_by) or value[0][1][0] != 1:
                    raise _structural(f"immutable field {name} is not the one Set of the creating operation")
        elif kind == "profile_map":
            key_schema = _schema_get(spec, "key_schema")
            value_schema = _schema_get(spec, "value_schema")
            if not _map_items(value, f"durable-state.{name}"):
                raise _structural(f"durable-state.{name} is an empty map, which is never stored")
            for key, register in _map_items(value, f"durable-state.{name}"):
                if not isinstance(key, str) or not value_matches_schema(key, key_schema):
                    raise _structural(f"durable-state.{name} key does not match its key schema")
                admit_profile_register(
                    register, f"durable-state.{name}[{key}]", clock_keys,
                    optional=True, schema_value=value_schema,
                    happens_before=happens_before, causal=causal,
                )
        else:
            raise _structural(f"durable-state field {name} is not a register field")
        present.add(name)
    for name, spec in definition.items():
        if _schema_get(spec, "kind") == "profile_state" and _schema_get(spec, "required") is True:
            if name not in present:
                raise _structural(f"required profile_state field {name} is missing")


# ---------------------------------------------------------------------------
# Dataset cells (ADR-0023 decision 1, rules D1 to D5) and derived-view references (rules V1 to V3,
# ADR-0022 rules C5 and O4). The closed value schemas of the official definitions state the shape
# of `columns` and of a cell value; the rules below are the ones that no value schema can state.

DATASET_PROFILE = "core.dataset.v3"
DERIVED_VIEW_PROFILE = "core.derived-view.v1"
DATASET_KEY = ("core.dataset", 1)
IDENTIFIER_MAX_BYTES = 64


def _identifier(value: Any) -> bool:
    """A row or field identifier (rule D2): text of 1 to 64 bytes."""

    return isinstance(value, str) and 1 <= len(value.encode("utf-8")) <= IDENTIFIER_MAX_BYTES


def dataset_cell_key(row_id: str, field_id: str) -> str:
    """The key of a dataset cell (rule D2): the lowercase hexadecimal encoding of the canonical CBOR
    of the two-element array [row-id, field-id], both text of 1 to 64 bytes."""

    if not _identifier(row_id) or not _identifier(field_id):
        raise _kernel("InvalidComponentEnvelope", "a dataset row or field identifier is not text of 1 to 64 bytes")
    return encode([row_id, field_id]).hex()


def parse_dataset_cell_key(key: str) -> Tuple[str, str]:
    """The row and field identifiers of a cell key, or a refusal when the key is not exactly the
    encoding of rule D2: lowercase hexadecimal, one canonical two-element array of two identifiers,
    and no trailing byte."""

    if len(key) % 2 != 0 or any(ch not in "0123456789abcdef" for ch in key):
        raise _kernel("InvalidComponentEnvelope", "a dataset cell key is not lowercase hexadecimal of whole bytes")
    try:
        decoded = decode(bytes.fromhex(key), snapshot_limits())
    except CborError:
        raise _kernel("InvalidComponentEnvelope", "a dataset cell key is not one canonical CBOR item") from None
    if not (isinstance(decoded, list) and len(decoded) == 2 and all(_identifier(item) for item in decoded)):
        raise _kernel("InvalidComponentEnvelope", "a dataset cell key is not [row-id, field-id] of identifiers")
    return decoded[0], decoded[1]


def dataset_columns(durable: Any) -> Dict[str, str]:
    """The columns of a dataset (rule D1) from the visible value of its `columns` register: the
    field identifier of each column and its type. A column identifier is an identifier of rule D2,
    and the identifiers are unique. The closed value schema of the definition already fixed the
    record shape and the two types."""

    register = None
    for name, value in _map_items(durable, "durable-state"):
        if name == "columns":
            register = value
    if register is None or len(register) != 1 or register[0][1][0] != 1:
        raise _kernel("InvalidComponentEnvelope", "the columns register is not one Set candidate")
    columns: Dict[str, str] = {}
    for record in register[0][1][1]:
        pairs = dict(_map_items(record, "column"))
        field_id, column_type = pairs.get("field_id"), pairs.get("type")
        if not _identifier(field_id) or column_type not in ("text", "int") or field_id in columns:
            raise _kernel("InvalidComponentEnvelope", "a dataset column is empty, mistyped, or repeated")
        columns[field_id] = column_type
    return columns


def admit_dataset_state(durable: Any) -> None:
    """The dataset rules of ADR-0023 for one decoded `core.dataset.v3` component: unique columns
    (D1), and for every candidate of every cell register the key rule and the column of the key
    (D2), the type of the value (D3), and no Clear (D4)."""

    columns = dataset_columns(durable)
    for name, value in _map_items(durable, "durable-state"):
        if name != "cells":
            continue
        for key, register in _map_items(value, "cells"):
            _, field_id = parse_dataset_cell_key(key)
            column_type = columns.get(field_id)
            if column_type is None:
                raise _kernel("InvalidComponentEnvelope", "a dataset cell names a field that is not a column")
            for _, mark in register:
                if mark[0] == 0:
                    raise _kernel("InvalidComponentEnvelope", "a dataset cell is never cleared")
                cell = mark[1]
                typed = isinstance(cell, str) if column_type == "text" else type(cell) is int
                if not typed:
                    raise _kernel("InvalidComponentEnvelope", "a dataset cell value does not have the type of its column")


def _target_keys(spec: Any) -> List[Tuple[str, int]]:
    return [
        (_schema_get(target, "type_id"), _schema_get(target, "schema_version"))
        for target in (_schema_get(spec, "target_definitions") or [])
    ]


def admit_component_references(components: Sequence[Dict[str, Any]], scope: bytes) -> None:
    """References of every component (ADR-0022 rules C5 and O4). The references of a component are
    exactly its reference fields, and each required reference field is present. Then every reference
    names a target in this scope. A strong_local reference names an existing component whose
    definition key is one of the field's target definitions."""

    by_id = {component["component_id"]: component for component in components}
    for component in components:
        fields = {name: spec for name, spec in _map_items(component["fields"], "definition fields")}
        references = component["references"]
        for name in references:
            spec = fields.get(name)
            if spec is None or _schema_get(spec, "kind") != "reference":
                raise _kernel("InvalidComponentReference", f"{name} is not a reference field of the definition")
        for name, spec in fields.items():
            if _schema_get(spec, "kind") == "reference" and _schema_get(spec, "required") is True and name not in references:
                raise _kernel("InvalidComponentReference", f"required reference {name} is missing")
    for component in components:
        fields = {name: spec for name, spec in _map_items(component["fields"], "definition fields")}
        for name, (target_scope, target_component) in component["references"].items():
            spec = fields[name]
            if _schema_get(spec, "integrity") == "soft_loadable":
                if target_scope != scope:
                    raise _kernel("InvalidComponentReference", f"{name} leaves the scope")
                continue
            target = by_id.get(target_component)
            if target is None or target_scope != scope:
                raise _kernel("InvalidComponentReference", f"{name} does not name a component of this scope")
            if (target["type_id"], target["version"]) not in _target_keys(spec):
                raise _kernel("InvalidComponentReference", f"{name} names a definition outside its target definitions")


def snapshot_happens_before(
    entries: Sequence[Tuple[Tuple[bytes, int], bytes, List[bytes]]],
) -> Callable[[Tuple[bytes, int, int], Tuple[bytes, int, int]], bool]:
    """Happens-before over OperationIds from the actor clock of a snapshot (rule R1): one actor is
    a chain, and two actors are related through the direct dependencies of the accepted changes."""

    change_of = {key: change_id for key, change_id, _ in entries}
    dependencies = {change_id: deps for _, change_id, deps in entries}

    def happens_before(candidate: Tuple[bytes, int, int], current: Tuple[bytes, int, int]) -> bool:
        if candidate[0] == current[0]:
            return (candidate[1], candidate[2]) < (current[1], current[2])
        source = change_of.get((candidate[0], candidate[1]))
        target = change_of.get((current[0], current[1]))
        if source is None or target is None:
            return False
        seen: set = set()
        stack = [target]
        while stack:
            change = stack.pop()
            for dependency in dependencies.get(change, ()):
                if dependency == source:
                    return True
                if dependency not in seen:
                    seen.add(dependency)
                    stack.append(dependency)
        return False

    return happens_before


# ---------------------------------------------------------------------------
# successor-reapply-plan v1 (ADR-0026, RM10)

# ADR-0027 §5: reapply-step intentionally excludes host-set-scope-policy (tag 19) because
# successor genesis seeding carries the predecessor's effective scope_policy forward directly.
SUCCESSOR_REAPPLY_PLAN_VERSION = int(_CONTRACT["supporting_profiles"]["successor-reapply-plan"]["version"])
REAPPLY_STEP_TAGS = (1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18)
REAPPLY_SKIP_REASONS = (0, 1, 2, 3, 4, 5)


def _parse_reapply_id_ref(value: Any, what: str) -> Tuple[Any, ...]:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is int and tag == 0:
        expect_array(value, 2, what)
        id16(items[1], f"{what}.id")
        return ("concrete", bytes(items[1]))
    if type(tag) is int and tag == 1:
        expect_array(value, 3, what)
        step_index = expect_uint(items[1], f"{what}.step-index")
        check_range(step_index, 0, U32_MAX, f"{what}.step-index", "InvalidRange")
        slot = expect_uint(items[2], f"{what}.slot")
        check_range(slot, 0, U32_MAX, f"{what}.slot", "InvalidRange")
        return ("created", step_index, slot)
    raise schema(f"{what} has unknown reapply-id-ref tag {tag!r}")


def _parse_reapply_block_ref(value: Any, what: str) -> Tuple[Any, ...]:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is int and tag in (0, 1):
        expect_array(value, 1, what)
        return ("bound", tag)
    if type(tag) is int and tag == 2:
        expect_array(value, 2, what)
        return ("component", _parse_reapply_id_ref(items[1], f"{what}.component"))
    raise schema(f"{what} has unknown reapply-block-ref tag {tag!r}")


def _parse_reapply_placement_target(value: Any, what: str) -> Tuple[Any, ...]:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is int and tag == 0:
        expect_array(value, 1, what)
        return ("root",)
    if type(tag) is int and tag == 1:
        expect_array(value, 3, what)
        parent = _parse_reapply_id_ref(items[1], f"{what}.parent")
        slot = expect_text(items[2], f"{what}.slot")
        return ("slot", parent, slot)
    if type(tag) is int and tag == 2:
        expect_array(value, 4, what)
        parent = _parse_reapply_id_ref(items[1], f"{what}.parent")
        expect_literal(items[2], "cell", f"{what}.prefix")
        key = _parse_reapply_id_ref(items[3], f"{what}.key")
        return ("cell", parent, key)
    raise schema(f"{what} has unknown reapply-placement-target tag {tag!r}")


def _parse_reapply_field_key(value: Any, what: str) -> Tuple[Any, ...]:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is int and tag == 0:
        expect_array(value, 1, what)
        return ("none",)
    if type(tag) is int and tag == 1:
        expect_array(value, 2, what)
        return ("literal", expect_text(items[1], f"{what}.key"))
    if type(tag) is int and tag == 2:
        expect_array(value, 2, what)
        return ("column", _parse_reapply_id_ref(items[1], f"{what}.column"))
    raise schema(f"{what} has unknown reapply-field-key tag {tag!r}")


def _parse_reapply_text_pos(value: Any, what: str) -> Tuple[Any, ...]:
    items = expect_min_array(value, 1, what)
    tag = items[0]
    if type(tag) is int and tag == 0:
        expect_array(value, 2, what)
        scalar = expect_uint(items[1], f"{what}.scalar-index")
        check_range(scalar, 0, U64_MAX, f"{what}.scalar-index", "InvalidRange")
        return ("scalar", scalar)
    if type(tag) is int and tag == 1:
        expect_array(value, 3, what)
        intra_gap_offset = expect_uint(items[1], f"{what}.intra-gap-offset")
        check_range(intra_gap_offset, 0, U64_MAX, f"{what}.intra-gap-offset", "InvalidRange")
        raw_anchor = expect_bytes(items[2], f"{what}.anchor-cbor")
        return ("anchor", intra_gap_offset, raw_anchor)
    raise schema(f"{what} has unknown reapply-text-pos tag {tag!r}")


def _parse_reapply_text_span(value: Any, what: str) -> Tuple[Tuple[Any, ...], Tuple[Any, ...]]:
    items = expect_array(value, 2, what)
    return (
        _parse_reapply_text_pos(items[0], f"{what}.start"),
        _parse_reapply_text_pos(items[1], f"{what}.end"),
    )


def check_successor_reapply_plan(
    value: Any,
    supported_versions: Sequence[int] = (SUCCESSOR_REAPPLY_PLAN_VERSION,),
) -> None:
    """Validate a decoded successor-reapply-plan v1 (wire-protocol.cddl#successor-reapply-plan)."""

    items = expect_array(value, 9, "successor-reapply-plan")
    version = items[0]
    if type(version) is int and version not in supported_versions:
        raise Reject("version", "Structural", f"successor-reapply-plan {version}")
    expect_literal(version, SUCCESSOR_REAPPLY_PLAN_VERSION, "successor-reapply-plan.plan-format-version")
    id16(items[1], "successor-reapply-plan.predecessor-document-id")
    id16(items[2], "successor-reapply-plan.predecessor-scope-id")
    id32(items[3], "successor-reapply-plan.predecessor-state-hash")
    id16(items[4], "successor-reapply-plan.successor-document-id")
    id16(items[5], "successor-reapply-plan.successor-scope-id")
    source_ids = expect_array(items[6], None, "successor-reapply-plan.source-change-ids")
    for idx, cid in enumerate(source_ids):
        id32(cid, f"successor-reapply-plan.source-change-ids[{idx}]")
    raw_steps = expect_array(items[7], None, "successor-reapply-plan.steps")
    raw_skipped = expect_array(items[8], None, "successor-reapply-plan.skipped")

    for idx, skip in enumerate(raw_skipped):
        s_items = expect_array(skip, 4, f"skipped[{idx}]")
        src_idx = expect_uint(s_items[0], f"skipped[{idx}].source-index")
        check_range(src_idx, 0, U32_MAX, f"skipped[{idx}].source-index", "InvalidRange")
        if s_items[1] is not None:
            op_idx = expect_uint(s_items[1], f"skipped[{idx}].operation-index")
            check_range(op_idx, 0, U32_MAX, f"skipped[{idx}].operation-index", "InvalidRange")
        reason = s_items[2]
        if type(reason) is not int or reason not in REAPPLY_SKIP_REASONS:
            raise schema(f"skipped[{idx}].reason must be in 0..5")
        expect_text(s_items[3], f"skipped[{idx}].detail")

    parsed_steps: List[Tuple[int, Any]] = []
    for idx, step in enumerate(raw_steps):
        what = f"steps[{idx}]"
        pair = expect_array(step, 2, what)
        tag = pair[0]
        if type(tag) is not int or tag not in REAPPLY_STEP_TAGS:
            raise schema(f"{what} has unknown reapply-step tag {tag!r}")
        payload = pair[1]
        if tag == 1:
            body = expect_array(payload, 3, what)
            parsed_steps.append((1, (_parse_reapply_id_ref(body[0], f"{what}.text"), _parse_reapply_text_pos(body[1], f"{what}.pos"), expect_text(body[2], f"{what}.content"))))
        elif tag == 2:
            body = expect_array(payload, 2, what)
            parsed_steps.append((2, (_parse_reapply_id_ref(body[0], f"{what}.text"), _parse_reapply_text_span(body[1], f"{what}.span"))))
        elif tag == 3:
            body = expect_array(payload, 5, what)
            t_ref = _parse_reapply_id_ref(body[0], f"{what}.text")
            span = _parse_reapply_text_span(body[1], f"{what}.span")
            key = expect_text(body[2], f"{what}.key")
            check_canonical_value(body[3], f"{what}.value")
            if type(body[4]) is not int or body[4] not in (0, 1, 2):
                raise schema(f"{what}.boundary-mode must be 0, 1, or 2")
            parsed_steps.append((3, (t_ref, span, key, body[3])))
        elif tag == 4:
            body = expect_array(payload, 4, what)
            t_ref = _parse_reapply_id_ref(body[0], f"{what}.text")
            span = _parse_reapply_text_span(body[1], f"{what}.span")
            key = expect_text(body[2], f"{what}.key")
            if type(body[3]) is not int or body[3] not in (0, 1, 2):
                raise schema(f"{what}.boundary-mode must be 0, 1, or 2")
            parsed_steps.append((4, (t_ref, span, key)))
        elif tag == 5:
            body = expect_array(payload, 5, what)
            t_ref = _parse_reapply_id_ref(body[0], f"{what}.text")
            span = _parse_reapply_text_span(body[1], f"{what}.span")
            msg = expect_text(body[2], f"{what}.body")
            check_metadata_value(body[3], f"{what}.created-by")
            if body[4] is not None:
                expect_text(body[4], f"{what}.quoted-context")
            parsed_steps.append((5, (t_ref, span, msg)))
        elif tag == 6:
            body = expect_array(payload, 3, what)
            def_key = expect_array(body[0], 3, f"{what}.definition-key")
            type_id = expect_text(def_key[0], f"{what}.type-id")
            if not 1 <= len(type_id.encode("utf-8", "strict")) <= 128:
                raise schema(f"{what}.type-id must be 1 to 128 bytes")
            ver = expect_uint(def_key[1], f"{what}.schema-version")
            if not 1 <= ver <= U32_MAX:
                raise schema(f"{what}.schema-version must be 1..{U32_MAX}")
            id32(def_key[2], f"{what}.definition-hash")
            _check_operation_name_map(body[1], f"{what}.initial-fields", check_canonical_value)
            ref_targets: List[Tuple[Any, ...]] = []

            def _check_reapply_ref(ref_val: Any, ref_what: str) -> None:
                r_items = expect_array(ref_val, 2, ref_what)
                id16(r_items[0], f"{ref_what}.target-scope")
                ref_targets.append(_parse_reapply_id_ref(r_items[1], f"{ref_what}.target-component"))

            _check_operation_name_map(body[2], f"{what}.references", _check_reapply_ref)
            parsed_steps.append((6, ref_targets))
        elif tag == 7:
            body = expect_array(payload, 4, what)
            c_ref = _parse_reapply_id_ref(body[0], f"{what}.component")
            _check_operation_field_name(body[1], f"{what}.field")
            f_key = _parse_reapply_field_key(body[2], f"{what}.key")
            check_mark_value(body[3], f"{what}.value-or-clear")
            parsed_steps.append((7, (c_ref, f_key)))
        elif tag == 8:
            body = expect_array(payload, 1, what)
            defs = body[0]
            if not isinstance(defs, list):
                raise schema(f"{what}.definitions must be an array")
            if len(defs) == 0:
                raise _structural("reapply registry-append requires at least one definition")
            for d_idx, definition in enumerate(defs):
                if not isinstance(definition, CborMap):
                    raise _structural("reapply registry-append definitions must be maps")
                _check_component_definition_shape(definition, f"{what}.definitions[{d_idx}]")
            parsed_steps.append((8, None))
        elif tag in (9, 10, 13):
            body = expect_array(payload, 4, what)
            c_ref = _parse_reapply_id_ref(body[0], f"{what}.component")
            target = _parse_reapply_placement_target(body[1], f"{what}.target")
            before = _parse_reapply_block_ref(body[2], f"{what}.before")
            after = _parse_reapply_block_ref(body[3], f"{what}.after")
            parsed_steps.append((tag, (c_ref, target, before, after, body[2], body[3])))
        elif tag in (11, 12):
            body = expect_array(payload, 1, what)
            parsed_steps.append((tag, _parse_reapply_id_ref(body[0], f"{what}.component")))
        elif tag == 15:
            expect_array(payload, 0, what)
            parsed_steps.append((15, None))
        elif tag == 16:
            body = expect_array(payload, 4, what)
            t_ref = _parse_reapply_id_ref(body[0], f"{what}.text")
            pos = _parse_reapply_text_pos(body[1], f"{what}.pos")
            kind = expect_text(body[2], f"{what}.inline-kind")
            check_canonical_value(body[3], f"{what}.value")
            if kind not in INLINE_KINDS:
                raise semantic("InvalidRange", f"{what}.inline-kind is unknown")
            parsed_steps.append((16, (t_ref, pos, kind, body[3])))
        elif tag == 17:
            body = expect_array(payload, 3, what)
            cm_ref = _parse_reapply_id_ref(body[0], f"{what}.comment")
            msg = expect_text(body[1], f"{what}.body")
            check_metadata_value(body[2], f"{what}.author")
            parsed_steps.append((17, (cm_ref, msg)))
        elif tag == 18:
            body = expect_array(payload, 2, what)
            cm_ref = _parse_reapply_id_ref(body[0], f"{what}.comment")
            if type(body[1]) is not int or body[1] not in (0, 1):
                raise schema(f"{what}.status must be 0 or 1")
            parsed_steps.append((18, cm_ref))

    if (bytes(items[1]), bytes(items[2])) == (bytes(items[4]), bytes(items[5])):
        raise semantic("InvalidRange", "predecessor and successor scopes must differ")

    creations: List[str] = []
    for current_idx, (tag, data) in enumerate(parsed_steps):
        def check_id(id_ref: Tuple[Any, ...], expected: str) -> None:
            if id_ref[0] == "concrete":
                return
            step_index, slot = id_ref[1], id_ref[2]
            if step_index >= current_idx:
                raise semantic("InvalidRange", "symbolic reapply-id-ref must point to an earlier step")
            created_kind = creations[step_index]
            if created_kind == "none":
                raise _structural("symbolic reapply-id-ref points to a non-creating step")
            if created_kind == "component":
                actual = "component" if slot == 0 else "text"
            elif created_kind == "root_text":
                if slot != 0:
                    raise _structural("CreateRootText symbolic slot must be 0")
                actual = "text"
            else:
                if slot != 0:
                    raise _structural("CreateComment symbolic slot must be 0")
                actual = "comment"
            if actual != expected:
                raise _structural("symbolic reapply-id-ref kind mismatch")

        def check_text_pos(t_ref: Tuple[Any, ...], pos: Tuple[Any, ...]) -> None:
            if pos[0] == "scalar":
                return
            if t_ref[0] != "concrete":
                raise semantic("InvalidAnchor", "SeedAnchor requires a concrete text-id")
            raw_anchor = pos[2]
            try:
                decoded_anchor = decode(raw_anchor, text_anchor_limits())
            except CborError as exc:
                raise semantic("Codec", str(exc)) from None
            try:
                check_text_anchor(decoded_anchor, "seed-anchor")
            except Reject as reject:
                if reject.layer == "schema":
                    raise _structural(reject.detail) from None
                raise
            if encode(decoded_anchor) != raw_anchor:
                raise semantic("Codec", "non-canonical seed anchor")
            if bytes(decoded_anchor[0]) != t_ref[1]:
                raise semantic("InvalidAnchor", "SeedAnchor text-id mismatch")

        def check_text_span(t_ref: Tuple[Any, ...], span: Tuple[Tuple[Any, ...], Tuple[Any, ...]], non_empty: bool) -> None:
            start, end = span
            check_text_pos(t_ref, start)
            check_text_pos(t_ref, end)
            if start[0] == "scalar" and end[0] == "scalar":
                if (non_empty and start[1] >= end[1]) or (not non_empty and start[1] > end[1]):
                    raise semantic("InvalidRange", "invalid scalar text span")

        creation = "none"
        if tag == 1:
            t_ref, pos, content = data
            check_id(t_ref, "text")
            check_text_pos(t_ref, pos)
            if content == "":
                raise semantic("EmptyInsertRun", "empty insert text")
        elif tag == 2:
            t_ref, span = data
            check_id(t_ref, "text")
            check_text_span(t_ref, span, True)
        elif tag == 3:
            t_ref, span, key, val = data
            check_id(t_ref, "text")
            check_text_span(t_ref, span, False)
            check_mark_admission(key, [1, val], f"steps[{current_idx}].mark")
        elif tag == 4:
            t_ref, span, key = data
            check_id(t_ref, "text")
            check_text_span(t_ref, span, False)
            check_mark_admission(key, [0], f"steps[{current_idx}].mark")
        elif tag == 5:
            t_ref, span, msg = data
            check_id(t_ref, "text")
            check_text_span(t_ref, span, False)
            if msg == "":
                raise semantic("InvalidRange", "empty comment body")
            creation = "comment"
        elif tag == 6:
            for target_ref in data:
                check_id(target_ref, "component")
            creation = "component"
        elif tag == 7:
            c_ref, f_key = data
            check_id(c_ref, "component")
            if f_key[0] == "column":
                check_id(f_key[1], "component")
        elif tag == 8:
            pass
        elif tag in (9, 10, 13):
            c_ref, target, before, after, raw_before, raw_after = data
            check_id(c_ref, "component")
            if target[0] == "slot":
                check_id(target[1], "component")
                if target[2] == "":
                    raise semantic("InvalidRange", "placement slot is empty")
            elif target[0] == "cell":
                check_id(target[1], "component")
                check_id(target[2], "component")
            if before[0] == "component":
                check_id(before[1], "component")
            if after[0] == "component":
                check_id(after[1], "component")
            if encode(raw_before) == encode(raw_after):
                raise semantic("InvalidRange", "placement before equals after")
        elif tag in (11, 12):
            check_id(data, "component")
        elif tag == 15:
            creation = "root_text"
        elif tag == 16:
            t_ref, pos, kind, val = data
            check_id(t_ref, "text")
            check_text_pos(t_ref, pos)
            check_inline_admission(kind, val, f"steps[{current_idx}].inline")
        elif tag == 17:
            cm_ref, msg = data
            check_id(cm_ref, "comment")
            if msg == "":
                raise semantic("InvalidRange", "empty comment body")
        elif tag == 18:
            check_id(data, "comment")
        creations.append(creation)


# ---------------------------------------------------------------------------
# projection-patch-batch v1, table-projection v1, chart-projection v1 (RM6a)


def check_projection_patch_batch(value: Any) -> None:
    """Validate a decoded projection-patch-batch v1 (wire-protocol.cddl#projection-patch-batch)."""

    items = expect_array(value, 7, "projection-patch-batch")
    batch_version = expect_uint(items[0], "projection-patch-batch.batch-version")
    patch_version = expect_uint(items[1], "projection-patch-batch.patch-format-version")
    if batch_version != 1 or patch_version != 1:
        raise Reject("semantic", "UnsupportedVersion", "unsupported projection-patch-batch or patch-list version")
    id16(items[2], "projection-patch-batch.instance-id")
    if bytes(items[2]) == b"\x00" * 16:
        raise _structural("projection instance id must be non-zero")
    base = expect_uint(items[3], "projection-patch-batch.base-revision")
    check_range(base, 0, U64_MAX, "projection-patch-batch.base-revision", "InvalidRange")
    rev = expect_uint(items[4], "projection-patch-batch.revision")
    check_range(rev, 0, U64_MAX, "projection-patch-batch.revision", "InvalidRange")
    patches = check_patch_list(items[5])
    raw_diags = expect_array(items[6], None, "projection-patch-batch.diagnostics")
    for idx, diag in enumerate(raw_diags):
        what = f"projection-patch-batch.diagnostics[{idx}]"
        parts = expect_min_array(diag, 1, what)
        tag = parts[0]
        if type(tag) is int and tag == 0:
            expect_array(diag, 2, what)
            count = expect_uint(parts[1], f"{what}.count")
            check_range(count, 0, U64_MAX, f"{what}.count", "InvalidRange")
        elif type(tag) is int and tag == 1:
            expect_array(diag, 4, what)
            id16(parts[1], f"{what}.actor-id")
            id32(parts[2], f"{what}.canonical")
            id32(parts[3], f"{what}.quarantined")
            if bytes(parts[2]) == bytes(parts[3]):
                raise _structural(f"{what} canonical and quarantined change ids must differ")
        elif type(tag) is int and tag == 2:
            expect_array(diag, 2, what)
            raw_cids = expect_min_array(parts[1], 1, f"{what}.changes")
            cids: List[bytes] = []
            for c_idx, raw_cid in enumerate(raw_cids):
                id32(raw_cid, f"{what}.changes[{c_idx}]")
                cids.append(bytes(raw_cid))
            for left, right in zip(cids, cids[1:]):
                if left >= right:
                    raise _structural(f"{what}.changes must be strictly ascending and unique")
        else:
            raise schema(f"{what} has unknown projection-diagnostic tag {tag!r}")
    if not ((rev == base and len(patches) == 0) or rev == base + 1):
        raise Reject("semantic", "InvalidBatch", "projection-patch-batch violates revision progression rule")


def check_table_projection(value: Any) -> None:
    """Validate a decoded table-projection v1 (wire-protocol.cddl#table-projection)."""

    items = expect_array(value, 4, "table-projection")
    id16(items[0], "table-projection.component-id")
    id16(items[1], "table-projection.dataset-id")
    fields = expect_array(items[2], None, "table-projection.fields")
    for idx, field in enumerate(fields):
        pair = expect_array(field, 2, f"table-projection.fields[{idx}]")
        expect_text(pair[0], f"table-projection.fields[{idx}].field-id")
        if type(pair[1]) is not int or pair[1] not in (0, 1):
            raise schema(f"table-projection.fields[{idx}].field-type must be 0 or 1")
    rows = expect_array(items[3], None, "table-projection.rows")
    for r_idx, row in enumerate(rows):
        row_pair = expect_array(row, 2, f"table-projection.rows[{r_idx}]")
        expect_text(row_pair[0], f"table-projection.rows[{r_idx}].row-id")
        cells = expect_array(row_pair[1], None, f"table-projection.rows[{r_idx}].cells")
        for c_idx, cell in enumerate(cells):
            c_what = f"table-projection.rows[{r_idx}].cells[{c_idx}]"
            cell_pair = expect_array(cell, 2, c_what)
            expect_text(cell_pair[0], f"{c_what}.field-id")
            cell_val = cell_pair[1]
            if cell_val is None:
                continue
            val_pair = expect_array(cell_val, 2, f"{c_what}.cell")
            if type(val_pair[0]) is int and val_pair[0] == 0:
                expect_text(val_pair[1], f"{c_what}.cell.text")
            elif type(val_pair[0]) is int and val_pair[0] == 1:
                if type(val_pair[1]) is not int:
                    raise schema(f"{c_what}.cell.int must be an integer")
                check_range(val_pair[1], I64_MIN, I64_MAX, f"{c_what}.cell.int", "Codec")
            else:
                raise schema(f"{c_what}.cell tag must be 0 or 1")


def check_chart_projection(value: Any) -> None:
    """Validate a decoded chart-projection v1 (wire-protocol.cddl#chart-projection)."""

    items = expect_array(value, 5, "chart-projection")
    id16(items[0], "chart-projection.component-id")
    id16(items[1], "chart-projection.dataset-id")
    expect_text(items[2], "chart-projection.label-field-id")
    expect_text(items[3], "chart-projection.value-field-id")
    points = expect_array(items[4], None, "chart-projection.points")
    for idx, point in enumerate(points):
        what = f"chart-projection.points[{idx}]"
        triple = expect_array(point, 3, what)
        expect_text(triple[0], f"{what}.row-id")
        expect_text(triple[1], f"{what}.label")
        if type(triple[2]) is not int:
            raise schema(f"{what}.value must be an integer")
        check_range(triple[2], I64_MIN, I64_MAX, f"{what}.value", "Codec")


def check_reference_resolution_view(value: Any) -> None:
    """Validate a decoded reference-resolution-view (wire-protocol.cddl#reference-resolution-view)."""

    if value is None:
        return
    items = expect_array(value, 2, "reference-resolution-view")
    state = items[0]
    if type(state) is not int or state not in (0, 1, 2, 3, 4):
        raise schema("reference-resolution-view.state must be in 0..4")
    target = expect_array(items[1], 2, "reference-resolution-view.target")
    id16(target[0], "reference-resolution-view.target.scope-id")
    id16(target[1], "reference-resolution-view.target.component-id")


def check_effective_registry_view(value: Any) -> None:
    """Validate a decoded effective-registry-view (wire-protocol.cddl#effective-registry-view)."""

    entries = expect_array(value, None, "effective-registry-view")
    previous: Optional[bytes] = None
    for idx, entry in enumerate(entries):
        what = f"effective-registry-view[{idx}]"
        pair = expect_array(entry, 2, what)
        id32(pair[0], f"{what}.definition-hash")
        digest = bytes(pair[0])
        if previous is not None and digest <= previous:
            raise _structural("effective-registry-view entries must be strictly ascending by definition-hash")
        previous = digest
        definition = pair[1]
        _check_component_definition_shape(definition, f"{what}.definition")
        _check_type_id(definition.get("type_id"), f"{what}.definition.type_id")
        check_range(definition.get("schema_version"), 1, U32_MAX, f"{what}.definition.schema_version")
        _check_type_id(definition.get("state_profile"), f"{what}.definition.state_profile")
        for fname, field in definition.get("fields").items:
            _check_field_semantics(field, fname, f"{what}.definition.fields.{fname}")
        for sname, slot in definition.get("slots").items:
            _check_field_name(sname, f"{what}.definition.slots name")
            allowed_defs = slot.get("allowed_definitions")
            for a_idx, target in enumerate(allowed_defs):
                _check_definition_key_semantics(target, f"{what}.definition.slots.{sname}.allowed[{a_idx}]")
            allowed_caps = slot.get("allowed_capabilities") if slot.find("allowed_capabilities") is not None else []
            if slot.find("allowed_capabilities") is not None:
                if len(allowed_caps) == 0 or len(allowed_caps) > MAX_SLOT_ALLOWED or len(set(allowed_caps)) != len(allowed_caps):
                    raise _structural(f"{what}.definition.slots.{sname}.allowed_capabilities must be 1..{MAX_SLOT_ALLOWED} unique capability ids")
                for c_idx, cap in enumerate(allowed_caps):
                    _check_type_id(cap, f"{what}.definition.slots.{sname}.allowed_capabilities[{c_idx}]")
                    if cap.startswith("core.") and cap not in _official.OFFICIAL_CORE_CAPABILITIES:
                        raise _structural(
                            f"{what}.definition.slots.{sname}.allowed_capabilities[{c_idx}] uses an undeclared core.* capability identifier: {cap!r}"
                        )
            if len(allowed_defs) == 0 and len(allowed_caps) == 0:
                raise _structural(f"{what}.definition.slots.{sname} requires at least one allowed_definition or allowed_capability")
            if slot.find("slot_family") is not None:
                rule = slot.get("slot_family")
                if rule.get("prefix") != SLOT_FAMILY_PREFIX:
                    raise _structural(f'{what}.definition.slots.{sname}.slot_family.prefix must be "{SLOT_FAMILY_PREFIX}"')
                _check_field_name(rule.get("key_slot"), f"{what}.definition.slots.{sname}.slot_family.key_slot")
                _check_definition_key_semantics(rule.get("key_definition"), f"{what}.definition.slots.{sname}.slot_family.key_definition")
        for c_idx, command in enumerate(definition.get("commands")):
            _check_field_name(command.get("name"), f"{what}.definition.commands[{c_idx}].name")
        for cap_idx, cap in enumerate(definition.get("capabilities")):
            _check_type_id(cap, f"{what}.definition.capabilities[{cap_idx}]")
            if cap.startswith("core.") and cap not in _official.OFFICIAL_CORE_CAPABILITIES:
                raise _structural(
                    f"{what}.definition.capabilities[{cap_idx}] uses an undeclared core.* capability identifier: {cap!r}"
                )
        recomputed = _DOMAINS.sha256("component-definition-hash", encode(definition))
        if recomputed != digest:
            raise _structural(f"{what} definition-hash does not match recomputed SHA-256")


# ---------------------------------------------------------------------------
# Document scope policy (ADR-0027, operation 132, canonical-state.scope_policy, read query 9)


def _check_policy_type_id(value: str, what: str) -> str:
    try:
        encoded = value.encode("ascii", "strict")
    except UnicodeEncodeError:
        raise _structural(f"{what} is not ASCII") from None
    if not 1 <= len(encoded) <= MAX_TYPE_ID_BYTES or TYPE_ID_PATTERN.fullmatch(value) is None:
        raise _structural(f"{what} is outside the type identifier grammar")
    return value


def _check_policy_field_name(value: str, what: str) -> str:
    if _SLOT_IDENTIFIER.fullmatch(value) is None:
        raise _structural(f"{what} {value!r} is outside the field-name identifier grammar")
    return value


def check_scope_policy(value: Any, what: str = "scope-policy-v1") -> None:
    """Validate the CDDL shape of scope-policy-v1 (schemas/wire-protocol.cddl)."""

    policy = _expect_map_with_optional(
        value, (), ("scope_root", "protected_definitions", "text_policy_overrides"), what
    )
    if policy.find("scope_root") is not None:
        sr = _expect_map_with_optional(
            policy.get("scope_root"),
            ("allowed_definitions",),
            ("allowed_capabilities", "max", "leading"),
            f"{what}.scope_root",
        )
        for idx, item in enumerate(expect_array(sr.get("allowed_definitions"), None, f"{what}.scope_root.allowed_definitions")):
            _check_definition_key(item, f"{what}.scope_root.allowed_definitions[{idx}]")
        if sr.find("allowed_capabilities") is not None:
            caps = expect_min_array(sr.get("allowed_capabilities"), 1, f"{what}.scope_root.allowed_capabilities")
            for idx, cap in enumerate(caps):
                cap_text = expect_text(cap, f"{what}.scope_root.allowed_capabilities[{idx}]")
                if not 1 <= len(cap_text.encode("utf-8", "strict")) <= MAX_TYPE_ID_BYTES:
                    raise schema(f"{what}.scope_root.allowed_capabilities[{idx}] must be 1..{MAX_TYPE_ID_BYTES} bytes")
        if sr.find("max") is not None:
            sr_max = expect_uint(sr.get("max"), f"{what}.scope_root.max")
            check_range(sr_max, 0, U64_MAX, f"{what}.scope_root.max")
        if sr.find("leading") is not None:
            ld = expect_map(sr.get("leading"), ("entries", "max"), f"{what}.scope_root.leading")
            ld_max = expect_uint(ld.get("max"), f"{what}.scope_root.leading.max")
            if ld_max < 1:
                raise schema(f"{what}.scope_root.leading.max must be > 0")
            check_range(ld_max, 1, U64_MAX, f"{what}.scope_root.leading.max")
            ld_entries = expect_min_array(ld.get("entries"), 1, f"{what}.scope_root.leading.entries")
            for idx, entry in enumerate(ld_entries):
                ent_what = f"{what}.scope_root.leading.entries[{idx}]"
                ent_map = _expect_map_with_optional(entry, ("definition",), ("field_equals", "empty_texts"), ent_what)
                _check_definition_key(ent_map.get("definition"), f"{ent_what}.definition")
                if ent_map.find("field_equals") is not None:
                    _check_operation_name_map(ent_map.get("field_equals"), f"{ent_what}.field_equals", check_canonical_value)
                if ent_map.find("empty_texts") is not None:
                    et = expect_min_array(ent_map.get("empty_texts"), 1, f"{ent_what}.empty_texts")
                    for f_idx, fname in enumerate(et):
                        _check_operation_field_name(fname, f"{ent_what}.empty_texts[{f_idx}]")
    if policy.find("protected_definitions") is not None:
        rules = expect_min_array(policy.get("protected_definitions"), 1, f"{what}.protected_definitions")
        for idx, rule in enumerate(rules):
            r_what = f"{what}.protected_definitions[{idx}]"
            r_map = _expect_map_with_optional(rule, ("definition", "protected_actions"), ("protected_fields",), r_what)
            _check_definition_key(r_map.get("definition"), f"{r_what}.definition")
            actions = expect_array(r_map.get("protected_actions"), None, f"{r_what}.protected_actions")
            for a_idx, action in enumerate(actions):
                act_str = expect_text(action, f"{r_what}.protected_actions[{a_idx}]")
                if act_str not in PROTECTED_ACTIONS:
                    raise schema(f"{r_what}.protected_actions[{a_idx}] is not a protected-action: {act_str!r}")
            if r_map.find("protected_fields") is not None:
                pfields = expect_min_array(r_map.get("protected_fields"), 1, f"{r_what}.protected_fields")
                for f_idx, fname in enumerate(pfields):
                    _check_operation_field_name(fname, f"{r_what}.protected_fields[{f_idx}]")
    if policy.find("text_policy_overrides") is not None:
        overrides = expect_min_array(policy.get("text_policy_overrides"), 1, f"{what}.text_policy_overrides")
        for idx, override in enumerate(overrides):
            o_what = f"{what}.text_policy_overrides[{idx}]"
            o_map = _expect_map_with_optional(
                override, ("definition", "field"), ("allowed_marks", "allowed_inlines"), o_what
            )
            _check_definition_key(o_map.get("definition"), f"{o_what}.definition")
            _check_operation_field_name(o_map.get("field"), f"{o_what}.field")
            if o_map.find("allowed_marks") is not None:
                marks = expect_array(o_map.get("allowed_marks"), None, f"{o_what}.allowed_marks")
                for m_idx, mk in enumerate(marks):
                    mk_str = expect_text(mk, f"{o_what}.allowed_marks[{m_idx}]")
                    if mk_str not in ACTIVE_MARK_KEYS:
                        raise schema(f"{o_what}.allowed_marks[{m_idx}] is not a mark-catalog-key: {mk_str!r}")
            if o_map.find("allowed_inlines") is not None:
                inlines = expect_array(o_map.get("allowed_inlines"), None, f"{o_what}.allowed_inlines")
                for i_idx, ik in enumerate(inlines):
                    ik_str = expect_text(ik, f"{o_what}.allowed_inlines[{i_idx}]")
                    if ik_str not in INLINE_KINDS:
                        raise schema(f"{o_what}.allowed_inlines[{i_idx}] is not an inline-kind-id: {ik_str!r}")


def admit_scope_policy(value: CborMap, what: str = "scope-policy-v1") -> Dict[str, Any]:
    """Validate ADR-0027 SP1 semantic/canonical rules on a shape-checked scope-policy-v1 map
    and return its parsed representation for placement reduction and inspection."""

    has_sr = value.find("scope_root") is not None
    has_pd = value.find("protected_definitions") is not None
    has_to = value.find("text_policy_overrides") is not None
    if not (has_sr or has_pd or has_to):
        raise _structural(f"{what} must declare at least one of scope_root, protected_definitions, or text_policy_overrides")

    parsed_scope_root: Optional[Dict[str, Any]] = None
    if has_sr:
        sr = value.get("scope_root")
        raw_defs = sr.get("allowed_definitions")
        if len(raw_defs) > MAX_SCOPE_POLICY_ITEMS:
            raise _structural(f"{what}.scope_root.allowed_definitions exceeds {MAX_SCOPE_POLICY_ITEMS}")
        def_keys: List[Tuple[str, int]] = []
        for idx, item in enumerate(raw_defs):
            tid = _check_policy_type_id(item.get("type_id"), f"{what}.scope_root.allowed_definitions[{idx}].type_id")
            ver = int(item.get("schema_version"))
            def_keys.append((tid, ver))
        if any(left >= right for left, right in zip(def_keys, def_keys[1:])):
            raise _structural(f"{what}.scope_root.allowed_definitions must be strictly ascending and unique")

        cap_list: List[str] = []
        if sr.find("allowed_capabilities") is not None:
            raw_caps = sr.get("allowed_capabilities")
            if not 1 <= len(raw_caps) <= MAX_SCOPE_POLICY_ITEMS:
                raise _structural(f"{what}.scope_root.allowed_capabilities must have 1..{MAX_SCOPE_POLICY_ITEMS} entries")
            for idx, cap in enumerate(raw_caps):
                cap_list.append(_check_policy_type_id(cap, f"{what}.scope_root.allowed_capabilities[{idx}]"))
            if any(left >= right for left, right in zip(cap_list, cap_list[1:])):
                raise _structural(f"{what}.scope_root.allowed_capabilities must be strictly ascending and unique")

        sr_max: Optional[int] = None
        if sr.find("max") is not None:
            sr_max = int(sr.get("max"))
            if not 0 <= sr_max <= MAX_SCOPE_ROOT_MAX:
                raise _structural(f"{what}.scope_root.max {sr_max} outside 0..{MAX_SCOPE_ROOT_MAX}")

        parsed_leading: Optional[Dict[str, Any]] = None
        if sr.find("leading") is not None:
            ld = sr.get("leading")
            ld_max = int(ld.get("max"))
            if not 1 <= ld_max <= MAX_SCOPE_ROOT_MAX:
                raise _structural(f"{what}.scope_root.leading.max {ld_max} outside 1..{MAX_SCOPE_ROOT_MAX}")
            raw_entries = ld.get("entries")
            if not 1 <= len(raw_entries) <= MAX_SCOPE_POLICY_ITEMS:
                raise _structural(f"{what}.scope_root.leading.entries must have 1..{MAX_SCOPE_POLICY_ITEMS} entries")
            seen_entries: set = set()
            parsed_entries: List[Dict[str, Any]] = []
            for idx, ent in enumerate(raw_entries):
                ent_what = f"{what}.scope_root.leading.entries[{idx}]"
                ent_bytes = encode(ent)
                if ent_bytes in seen_entries:
                    raise _structural(f"{what}.scope_root.leading.entries contains a duplicate entry")
                seen_entries.add(ent_bytes)
                dk = ent.get("definition")
                ent_def = (_check_policy_type_id(dk.get("type_id"), f"{ent_what}.definition.type_id"), int(dk.get("schema_version")))
                field_equals: Dict[str, bytes] = {}
                if ent.find("field_equals") is not None:
                    fe_map = ent.get("field_equals")
                    if not 1 <= len(fe_map.items) <= MAX_SCOPE_POLICY_ITEMS:
                        raise _structural(f"{ent_what}.field_equals must have 1..{MAX_SCOPE_POLICY_ITEMS} entries")
                    for fname, fval in fe_map.items:
                        _check_policy_field_name(fname, f"{ent_what}.field_equals.{fname}")
                        field_equals[fname] = encode(fval)
                empty_texts: List[str] = []
                if ent.find("empty_texts") is not None:
                    raw_et = ent.get("empty_texts")
                    if not 1 <= len(raw_et) <= MAX_SCOPE_POLICY_ITEMS:
                        raise _structural(f"{ent_what}.empty_texts must have 1..{MAX_SCOPE_POLICY_ITEMS} entries")
                    for f_idx, fname in enumerate(raw_et):
                        _check_policy_field_name(fname, f"{ent_what}.empty_texts[{f_idx}]")
                        if fname in field_equals:
                            raise _structural(f"{ent_what}.empty_texts[{f_idx}] {fname!r} overlaps field_equals")
                        empty_texts.append(fname)
                    if any(left >= right for left, right in zip(empty_texts, empty_texts[1:])):
                        raise _structural(f"{ent_what}.empty_texts must be strictly ascending and unique")
                parsed_entries.append({
                    "definition": ent_def,
                    "field_equals": field_equals,
                    "empty_texts": set(empty_texts),
                })
            parsed_leading = {"max": ld_max, "entries": parsed_entries}

        parsed_scope_root = {
            "allowed_definitions": set(def_keys),
            "allowed_capabilities": set(cap_list),
            "max": sr_max,
            "leading": parsed_leading,
        }

    parsed_protected: List[Dict[str, Any]] = []
    if has_pd:
        raw_rules = value.get("protected_definitions")
        if not 1 <= len(raw_rules) <= MAX_SCOPE_POLICY_ITEMS:
            raise _structural(f"{what}.protected_definitions must have 1..{MAX_SCOPE_POLICY_ITEMS} entries")
        rule_defs: List[Tuple[str, int]] = []
        for idx, rule in enumerate(raw_rules):
            r_what = f"{what}.protected_definitions[{idx}]"
            dk = rule.get("definition")
            r_def = (_check_policy_type_id(dk.get("type_id"), f"{r_what}.definition.type_id"), int(dk.get("schema_version")))
            rule_defs.append(r_def)
            acts = list(rule.get("protected_actions"))
            if any(left >= right for left, right in zip(acts, acts[1:])):
                raise _structural(f"{r_what}.protected_actions must be strictly ascending and unique")
            pfields: List[str] = []
            if rule.find("protected_fields") is not None:
                raw_pf = rule.get("protected_fields")
                if not 1 <= len(raw_pf) <= MAX_SCOPE_POLICY_ITEMS:
                    raise _structural(f"{r_what}.protected_fields must have 1..{MAX_SCOPE_POLICY_ITEMS} entries")
                for f_idx, fname in enumerate(raw_pf):
                    pfields.append(_check_policy_field_name(fname, f"{r_what}.protected_fields[{f_idx}]"))
                if any(left >= right for left, right in zip(pfields, pfields[1:])):
                    raise _structural(f"{r_what}.protected_fields must be strictly ascending and unique")
            if not acts and not pfields:
                raise _structural(f"{r_what} must declare at least one protected action or protected field")
            parsed_protected.append({
                "definition": r_def,
                "protected_actions": set(acts),
                "protected_fields": set(pfields),
            })
        if any(left >= right for left, right in zip(rule_defs, rule_defs[1:])):
            raise _structural(f"{what}.protected_definitions must be strictly ascending and unique by definition")

    parsed_overrides: List[Dict[str, Any]] = []
    if has_to:
        raw_ovs = value.get("text_policy_overrides")
        if not 1 <= len(raw_ovs) <= MAX_SCOPE_POLICY_ITEMS:
            raise _structural(f"{what}.text_policy_overrides must have 1..{MAX_SCOPE_POLICY_ITEMS} entries")
        ov_targets: List[Tuple[str, int, str]] = []
        for idx, ov in enumerate(raw_ovs):
            o_what = f"{what}.text_policy_overrides[{idx}]"
            dk = ov.get("definition")
            o_tid = _check_policy_type_id(dk.get("type_id"), f"{o_what}.definition.type_id")
            o_ver = int(dk.get("schema_version"))
            o_field = _check_policy_field_name(ov.get("field"), f"{o_what}.field")
            ov_targets.append((o_tid, o_ver, o_field))
            has_am = ov.find("allowed_marks") is not None
            has_ai = ov.find("allowed_inlines") is not None
            if not (has_am or has_ai):
                raise _structural(f"{o_what} must specify at least one of allowed_marks or allowed_inlines")
            am_set: Optional[set] = None
            if has_am:
                marks = list(ov.get("allowed_marks"))
                if len(marks) > len(ACTIVE_MARK_KEYS) or any(left >= right for left, right in zip(marks, marks[1:])):
                    raise _structural(f"{o_what}.allowed_marks must be strictly ascending and unique")
                am_set = set(marks)
            ai_set: Optional[set] = None
            if has_ai:
                inlines = list(ov.get("allowed_inlines"))
                if len(inlines) > len(INLINE_KINDS) or any(left >= right for left, right in zip(inlines, inlines[1:])):
                    raise _structural(f"{o_what}.allowed_inlines must be strictly ascending and unique")
                ai_set = set(inlines)
            parsed_overrides.append({
                "definition": (o_tid, o_ver),
                "field": o_field,
                "allowed_marks": am_set,
                "allowed_inlines": ai_set,
            })
        if any(left >= right for left, right in zip(ov_targets, ov_targets[1:])):
            raise _structural(f"{what}.text_policy_overrides must be strictly ascending and unique by (definition, field)")

    return {
        "scope_root": parsed_scope_root,
        "protected_definitions": parsed_protected,
        "text_policy_overrides": parsed_overrides,
    }


def check_scope_policy_state(value: Any, what: str = "scope_policy") -> List[Tuple[List[Any], CborMap]]:
    """scope-policy-state = [entries: [+ [operation-id, scope-policy-v1]]] (ADR-0027)."""

    outer = expect_array(value, 1, what)
    raw_entries = expect_min_array(outer[0], 1, f"{what}.entries")
    entries: List[Tuple[List[Any], CborMap]] = []
    for idx, raw_entry in enumerate(raw_entries):
        pair = expect_array(raw_entry, 2, f"{what}.entries[{idx}]")
        check_operation_id(pair[0], f"{what}.entries[{idx}].operation-id")
        check_scope_policy(pair[1], f"{what}.entries[{idx}].policy")
        entries.append((pair[0], pair[1]))
    return entries


def admit_scope_policy_state(value: Any, clock_keys: set, what: str = "scope_policy") -> Dict[str, Any]:
    """Admit canonical-state.scope_policy (ADR-0027 SP1, SP3, SP4)."""

    entries = check_scope_policy_state(value, what)
    keys = [op_key(op_id) for op_id, _ in entries]
    if any(left >= right for left, right in zip(keys, keys[1:])):
        raise _structural(f"{what}.entries must be strictly ascending and unique by OperationId")
    for idx, (op_id, _) in enumerate(entries):
        if (op_id[0], op_id[1]) not in clock_keys:
            raise _invalid("operation_identity", f"{what}.entries[{idx}] operation id is not covered by the actor clock")
    parsed_entries = [
        (op_id, policy_map, admit_scope_policy(policy_map, f"{what}.entries[{idx}].policy"))
        for idx, (op_id, policy_map) in enumerate(entries)
    ]
    return {
        "entries": parsed_entries,
        "effective": parsed_entries[0][2],
        "operation_ids": [op_id for op_id, _, _ in parsed_entries],
    }


def check_scope_policy_view(value: Any) -> None:
    """Validate a decoded scope-policy-view = scope-policy-state / null (read-query tag 9)."""

    if value is None:
        return
    entries = check_scope_policy_state(value, "scope-policy-view")
    keys = [op_key(op_id) for op_id, _ in entries]
    if any(left >= right for left, right in zip(keys, keys[1:])):
        raise _structural("scope-policy-view entries must be strictly ascending and unique by OperationId")
    for idx, (_, policy_map) in enumerate(entries):
        admit_scope_policy(policy_map, f"scope-policy-view.entries[{idx}].policy")
