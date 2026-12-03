//! RM4.7 T2 sections 1 and 2 (ADR-0024 decision 1, rules I1, I5, and I6): operation 35 creates one
//! inline atom. Its payload is exactly five elements, and its kind and value are the inline catalog,
//! a property of the change alone: a change whose kind or value is outside the catalog is refused as
//! a whole, with the one class of the text catalogs (`InvalidRange`, the class that T1 chose for a
//! mark), on construction and on decode, so every replica gives the same verdict.

use collab_codec::{decode_canonical, encode, CborValue};
use collab_history::{ChangeBody, ChangeBodyInit, ChangeRecord};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    ActorId, AtomRef, CanonicalValue, ChangeMetadata, CollabError, DocumentId, Operation, ScopeId,
    TextId, TextInsertInline, TextInsertRun, TransactionId, CHANGE_BODY_OPERATION_TAGS,
};

fn text_id() -> TextId {
    TextId::from_bytes([3; 16])
}

fn text(value: &str) -> CanonicalValue {
    CanonicalValue::Text(value.to_string())
}

fn map(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
    CanonicalValue::Map(entries.into_iter().map(|(k, v)| (text(k), v)).collect())
}

fn inline(kind: InlineKind, value: CanonicalValue) -> Operation {
    Operation::TextInsertInline(TextInsertInline {
        text_id: text_id(),
        left_origin: AtomRef::Start,
        right_origin: AtomRef::End,
        kind,
        value,
    })
}

fn body(operations: Vec<Operation>) -> Result<ChangeBody, CollabError> {
    ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: ActorId::from_bytes([9; 16]),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations,
    })
}

fn assert_admitted(kind: InlineKind, value: CanonicalValue) {
    let built = body(vec![inline(kind, value.clone())]);
    assert!(built.is_ok(), "{kind:?} should admit {value:?}: {built:?}");
    // The decode path gives the same verdict as the constructor.
    let bytes = built.unwrap().canonical_bytes().unwrap();
    assert!(
        ChangeRecord::decode(&bytes).is_ok(),
        "{kind:?} should decode with {value:?}"
    );
}

fn assert_refused(kind: InlineKind, value: CanonicalValue) {
    let built = body(vec![inline(kind, value.clone())]);
    assert!(
        matches!(built, Err(CollabError::InvalidRange)),
        "{kind:?} should be refused with InvalidRange for {value:?}, got {built:?}"
    );
}

#[test]
fn operation_35_is_registered_and_has_the_opcode_35() {
    let operation = inline(InlineKind::Date, map(vec![("value", text("2026-11-13"))]));
    assert_eq!(operation.opcode(), 35);
    assert!(CHANGE_BODY_OPERATION_TAGS.contains(&35));
    assert!(CHANGE_BODY_OPERATION_TAGS
        .windows(2)
        .all(|pair| pair[0] < pair[1]));
}

#[test]
fn every_kind_round_trips_through_the_canonical_bytes() {
    let cases = [
        (
            InlineKind::Mention,
            map(vec![("ref", text("user:1")), ("label", text("Ada"))]),
        ),
        (InlineKind::Mention, map(vec![("ref", text("user:1"))])),
        (InlineKind::Date, map(vec![("value", text("2026-11-13"))])),
        (
            InlineKind::InlineEquation,
            map(vec![("tex", text("E = mc^2"))]),
        ),
        (InlineKind::InlineEquation, map(vec![("tex", text(""))])),
        (
            InlineKind::FootnoteReference,
            map(vec![("identifier", text("fn-1"))]),
        ),
    ];
    for (kind, value) in cases {
        let operation = inline(kind, value.clone());
        let built = body(vec![
            Operation::RootTextCreate,
            operation.clone(),
            Operation::TextInsertRun(
                TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
        ])
        .unwrap();
        let bytes = built.canonical_bytes().unwrap();
        let decoded = ChangeBody::decode_canonical(&bytes).unwrap();
        assert_eq!(decoded.operations()[1], operation, "{kind:?}");
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes, "{kind:?}");
    }
}

/// The wire shape of the operation, read back from the canonical bytes: `[35, [text-id,
/// left-origin, right-origin, inline-kind, value]]`.
#[test]
fn the_wire_shape_is_the_opcode_and_five_payload_elements() {
    let built = body(vec![inline(
        InlineKind::Mention,
        map(vec![("ref", text("u1"))]),
    )])
    .unwrap();
    let decoded = decode_canonical(&built.canonical_bytes().unwrap()).unwrap();
    let CborValue::Array(fields) = decoded else {
        panic!("a change is an array");
    };
    let CborValue::Array(operations) = fields.last().unwrap() else {
        panic!("the operations are the last element");
    };
    let CborValue::Array(operation) = &operations[0] else {
        panic!("an operation is an array");
    };
    assert_eq!(operation[0], CborValue::Int(35));
    let CborValue::Array(payload) = &operation[1] else {
        panic!("the payload is an array");
    };
    assert_eq!(payload.len(), 5);
    assert_eq!(payload[3], CborValue::Text("core.mention".into()));
    assert!(matches!(payload[4], CborValue::Map(_)));
}

fn change_with(operation: CborValue) -> Vec<u8> {
    let id16 = |byte: u8| CborValue::Bytes(vec![byte; 16]);
    encode(&CborValue::Array(vec![
        CborValue::Int(2),
        id16(1),
        id16(2),
        id16(3),
        CborValue::Int(1),
        CborValue::Array(Vec::new()),
        id16(8),
        CborValue::Map(Vec::new()),
        CborValue::Array(vec![operation]),
    ]))
    .unwrap()
}

fn payload_with(elements: usize) -> CborValue {
    let mut payload = vec![
        CborValue::Bytes(vec![3; 16]),
        CborValue::Array(vec![CborValue::Int(0)]),
        CborValue::Array(vec![CborValue::Int(1)]),
        CborValue::Text("core.mention".into()),
        CborValue::Map(vec![(
            CborValue::Text("ref".into()),
            CborValue::Text("u1".into()),
        )]),
    ];
    payload.truncate(elements.min(5));
    while payload.len() < elements {
        payload.push(CborValue::Null);
    }
    CborValue::Array(payload)
}

#[test]
fn the_payload_has_exactly_five_elements() {
    let exact = change_with(CborValue::Array(vec![CborValue::Int(35), payload_with(5)]));
    assert!(
        ChangeBody::decode_canonical(&exact).is_ok(),
        "five elements decode"
    );
    for count in [0, 1, 2, 3, 4, 6, 7] {
        let bytes = change_with(CborValue::Array(vec![
            CborValue::Int(35),
            payload_with(count),
        ]));
        decode_canonical(&bytes).expect("the bytes are canonical CBOR");
        assert!(
            matches!(
                ChangeBody::decode_canonical(&bytes),
                Err(CollabError::Codec(_))
            ),
            "{count} elements are refused as a malformed operation"
        );
    }
    // A payload that is not an array, and a kind that is not a text, are shape failures too.
    for payload in [CborValue::Null, CborValue::Int(5)] {
        let bytes = change_with(CborValue::Array(vec![CborValue::Int(35), payload]));
        assert!(matches!(
            ChangeBody::decode_canonical(&bytes),
            Err(CollabError::Codec(_))
        ));
    }
    let mut payload = payload_with(5);
    let CborValue::Array(items) = &mut payload else {
        unreachable!()
    };
    items[3] = CborValue::Int(0);
    let bytes = change_with(CborValue::Array(vec![CborValue::Int(35), payload]));
    assert!(matches!(
        ChangeBody::decode_canonical(&bytes),
        Err(CollabError::Codec(_))
    ));
}

#[test]
fn mention_boundaries_are_admitted_and_refused_by_the_catalog() {
    let kind = InlineKind::Mention;
    assert_admitted(kind, map(vec![("ref", text("u"))]));
    assert_admitted(kind, map(vec![("ref", text(&"r".repeat(512)))]));
    assert_refused(kind, map(vec![("ref", text(&"r".repeat(513)))]));
    assert_refused(kind, map(vec![("ref", text(""))]));
    assert_admitted(kind, map(vec![("ref", text("u")), ("label", text(""))]));
    assert_admitted(
        kind,
        map(vec![("ref", text("u")), ("label", text(&"l".repeat(512)))]),
    );
    assert_refused(
        kind,
        map(vec![("ref", text("u")), ("label", text(&"l".repeat(513)))]),
    );
    assert_refused(kind, map(vec![("label", text("Ada"))]));
    assert_refused(
        kind,
        map(vec![("ref", text("u")), ("extra", CanonicalValue::Null)]),
    );
    assert_refused(kind, map(vec![("ref", text("u")), ("ref", text("v"))]));
    assert_refused(kind, map(vec![("ref", CanonicalValue::Int(1))]));
    assert_refused(kind, text("u"));
}

#[test]
fn date_equation_and_footnote_boundaries_are_admitted_and_refused_by_the_catalog() {
    assert_admitted(
        InlineKind::Date,
        map(vec![("value", text(&"d".repeat(64)))]),
    );
    assert_refused(
        InlineKind::Date,
        map(vec![("value", text(&"d".repeat(65)))]),
    );
    assert_refused(InlineKind::Date, map(vec![("value", text(""))]));
    assert_refused(InlineKind::Date, map(Vec::new()));
    assert_admitted(
        InlineKind::InlineEquation,
        map(vec![("tex", text(&"t".repeat(16_384)))]),
    );
    assert_refused(
        InlineKind::InlineEquation,
        map(vec![("tex", text(&"t".repeat(16_385)))]),
    );
    assert_admitted(InlineKind::InlineEquation, map(vec![("tex", text(""))]));
    assert_refused(
        InlineKind::InlineEquation,
        map(vec![
            ("tex", text("x")),
            ("display", CanonicalValue::Bool(true)),
        ]),
    );
    assert_admitted(
        InlineKind::FootnoteReference,
        map(vec![("identifier", text(&"i".repeat(64)))]),
    );
    assert_refused(
        InlineKind::FootnoteReference,
        map(vec![("identifier", text(&"i".repeat(65)))]),
    );
    assert_refused(
        InlineKind::FootnoteReference,
        map(vec![("identifier", text(""))]),
    );
    for bad in ["a b", " ", "a\u{7f}", "\u{e9}", "a\nb"] {
        assert_refused(
            InlineKind::FootnoteReference,
            map(vec![("identifier", text(bad))]),
        );
    }
    assert_refused(
        InlineKind::FootnoteReference,
        map(vec![("identifier", CanonicalValue::Int(1))]),
    );
}

#[test]
fn one_invalid_inline_refuses_the_whole_change() {
    let insert = Operation::TextInsertRun(
        TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "hello").unwrap(),
    );
    let valid = inline(InlineKind::Mention, map(vec![("ref", text("u1"))]));
    assert!(body(vec![insert.clone(), valid.clone()]).is_ok());
    let invalid = inline(InlineKind::Mention, map(vec![("ref", text(""))]));
    assert!(matches!(
        body(vec![insert.clone(), valid.clone(), invalid.clone()]),
        Err(CollabError::InvalidRange)
    ));
    assert!(matches!(
        body(vec![invalid, insert, valid]),
        Err(CollabError::InvalidRange)
    ));
}

/// Canonical bytes of a valid change with one inline, edited in place without changing any length
/// so that the bytes stay canonical CBOR: the decoder, not the constructor, must refuse them.
fn decode_with_edit(
    kind: InlineKind,
    value: CanonicalValue,
    from: &[u8],
    to: &[u8],
) -> Result<ChangeRecord, CollabError> {
    assert_eq!(from.len(), to.len());
    let mut bytes = body(vec![inline(kind, value)])
        .unwrap()
        .canonical_bytes()
        .unwrap();
    let positions: Vec<usize> = bytes
        .windows(from.len())
        .enumerate()
        .filter(|(_, window)| *window == from)
        .map(|(index, _)| index)
        .collect();
    assert_eq!(positions.len(), 1, "the edited bytes occur once");
    bytes[positions[0]..positions[0] + from.len()].copy_from_slice(to);
    ChangeRecord::decode(&bytes)
}

#[test]
fn a_decoded_change_with_a_kind_or_value_outside_the_catalog_is_refused() {
    let mention = map(vec![("ref", text("u1"))]);
    // A kind identifier of the same length that is not in the closed set.
    for replacement in [
        &b"core.mentiox"[..],
        b"core.Mention",
        b"xxxx.mention",
        b"mention.core",
    ] {
        let decoded = decode_with_edit(
            InlineKind::Mention,
            mention.clone(),
            b"core.mention",
            replacement,
        );
        assert!(
            matches!(decoded, Err(CollabError::InvalidRange)),
            "{replacement:?}: {decoded:?}"
        );
    }
    // A value key renamed to a key outside the schema: "ref" -> "rex".
    let decoded = decode_with_edit(
        InlineKind::Mention,
        mention.clone(),
        &[0x63, b'r', b'e', b'f'],
        &[0x63, b'r', b'e', b'x'],
    );
    assert!(
        matches!(decoded, Err(CollabError::InvalidRange)),
        "{decoded:?}"
    );
    // A footnote identifier with a space: "fn-1" -> "fn 1".
    let decoded = decode_with_edit(
        InlineKind::FootnoteReference,
        map(vec![("identifier", text("fn-1"))]),
        &[0x64, b'f', b'n', b'-', b'1'],
        &[0x64, b'f', b'n', b' ', b'1'],
    );
    assert!(
        matches!(decoded, Err(CollabError::InvalidRange)),
        "{decoded:?}"
    );
    // The unedited control decodes.
    let bytes = body(vec![inline(InlineKind::Mention, mention)])
        .unwrap()
        .canonical_bytes()
        .unwrap();
    assert!(ChangeRecord::decode(&bytes).is_ok());
}
