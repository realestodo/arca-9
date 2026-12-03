//! RM4.7 T1 section 1 (ADR-0024 decision 3, rules M1 and M2): the admission of operation 34 is the
//! mark catalog, a property of the change alone. A change whose mark key or value is outside the
//! catalog is refused as a whole, with one error class (`InvalidRange`, the class of the empty-key
//! check that it replaces), on construction and on decode, so every replica gives the same verdict.

use collab_history::{ChangeBody, ChangeBodyInit, ChangeRecord};
use collab_types::{
    ActorId, AnchorAssociation, AtomRef, CanonicalValue, ChangeMetadata, CollabError, DocumentId,
    MarkBoundaryMode, MarkValue, Operation, ScopeId, TextAnchor, TextId, TextInsertRun,
    TextMarkSpan, TransactionId,
};

const FLAG_KEYS: [&str; 9] = [
    "core.bold",
    "core.italic",
    "core.underline",
    "core.strikethrough",
    "core.code",
    "core.subscript",
    "core.superscript",
    "core.highlight",
    "core.kbd",
];
const ASCII_KEYS: [&str; 4] = [
    "core.color",
    "core.background-color",
    "core.font-size",
    "core.font-family",
];

fn text_id() -> TextId {
    TextId::from_bytes([3; 16])
}

fn anchor(association: AnchorAssociation) -> TextAnchor {
    TextAnchor {
        text_id: text_id(),
        left: AtomRef::Start,
        right: AtomRef::End,
        association,
    }
}

fn mark(key: &str, value: MarkValue) -> Operation {
    Operation::TextMarkSpan(TextMarkSpan {
        text_id: text_id(),
        start: anchor(AnchorAssociation::AfterConcurrent),
        end: anchor(AnchorAssociation::BeforeConcurrent),
        key: key.to_string(),
        value,
        boundary_mode: MarkBoundaryMode::Fixed,
        explicit_start_association: None,
        explicit_end_association: None,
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

fn set(value: CanonicalValue) -> MarkValue {
    MarkValue::Set(value)
}

fn text(value: &str) -> CanonicalValue {
    CanonicalValue::Text(value.to_string())
}

fn link(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
    CanonicalValue::Map(entries.into_iter().map(|(k, v)| (text(k), v)).collect())
}

fn assert_admitted(key: &str, value: MarkValue) {
    let built = body(vec![mark(key, value.clone())]);
    assert!(built.is_ok(), "{key} should admit {value:?}: {built:?}");
    // The decode path gives the same verdict as the constructor.
    let bytes = built.unwrap().canonical_bytes().unwrap();
    assert!(
        ChangeRecord::decode(&bytes).is_ok(),
        "{key} should decode with {value:?}"
    );
}

fn assert_refused(key: &str, value: MarkValue) {
    let built = body(vec![mark(key, value.clone())]);
    assert!(
        matches!(built, Err(CollabError::InvalidRange)),
        "{key} should be refused with InvalidRange for {value:?}, got {built:?}"
    );
}

#[test]
fn every_catalog_key_with_a_valid_value_is_admitted_and_clear_is_admitted_for_each() {
    for key in FLAG_KEYS {
        assert_admitted(key, set(CanonicalValue::Bool(true)));
        assert_admitted(key, MarkValue::Clear);
    }
    for key in ASCII_KEYS {
        assert_admitted(key, set(text("red")));
        assert_admitted(key, MarkValue::Clear);
    }
    assert_admitted(
        "core.link",
        set(link(vec![("url", text("https://a.test"))])),
    );
    assert_admitted(
        "core.link",
        set(link(vec![
            ("url", text("https://a.test")),
            ("target", text("_blank")),
        ])),
    );
    assert_admitted("core.link", MarkValue::Clear);
}

#[test]
fn every_catalog_key_with_a_wrong_value_type_is_refused() {
    for key in FLAG_KEYS {
        assert_refused(key, set(CanonicalValue::Bool(false)));
        assert_refused(key, set(CanonicalValue::Int(1)));
        assert_refused(key, set(text("true")));
        assert_refused(key, set(CanonicalValue::Null));
    }
    for key in ASCII_KEYS {
        assert_refused(key, set(CanonicalValue::Bool(true)));
        assert_refused(key, set(CanonicalValue::Int(5)));
        assert_refused(key, set(text("")));
        assert_refused(key, set(text("caf\u{e9}")));
        assert_refused(key, set(text("a\u{7f}")));
    }
    assert_refused("core.link", set(text("https://a.test")));
    assert_refused("core.link", set(link(vec![])));
    assert_refused("core.link", set(link(vec![("target", text("_blank"))])));
    assert_refused(
        "core.link",
        set(link(vec![
            ("url", text("https://a.test")),
            ("rel", text("nofollow")),
        ])),
    );
}

#[test]
fn keys_outside_the_catalog_are_refused_and_the_old_empty_key_class_is_kept() {
    // The bare key that the tests and connectors used before ADR-0024 decision 3.
    assert_refused("bold", set(CanonicalValue::Bool(true)));
    assert_refused("bold", MarkValue::Clear);
    // An empty key keeps the class it always had.
    assert_refused("", MarkValue::Clear);
    assert_refused("core.x", set(CanonicalValue::Bool(true)));
    // 128 bytes pass the length rule and are refused by the catalog; 129 bytes fail the length.
    assert_refused(
        &format!("core.{}", "a".repeat(124)),
        set(CanonicalValue::Bool(true)),
    );
}

#[test]
fn both_suggestion_families_are_refused_until_rm48_admits_them() {
    let hex = "0123456789abcdef0123456789abcdef";
    assert_refused(
        &format!("core.suggestion:{hex}"),
        set(CanonicalValue::Int(0)),
    );
    assert_refused(&format!("core.suggestion:{hex}"), MarkValue::Clear);
    assert_refused(
        &format!("core.suggestion-format:{hex}"),
        set(CanonicalValue::Array(vec![
            text("core.bold"),
            CanonicalValue::Bool(true),
        ])),
    );
}

#[test]
fn a_value_over_the_canonical_size_limit_is_refused_and_the_limit_itself_is_admitted() {
    // core.font-family bounds its own text at 256 bytes, so the end-to-end size case is a refusal
    // by either rule; the size function itself is tested in collab-types with a synthetic value.
    assert_refused("core.font-family", set(text(&"a".repeat(16 * 1024 + 1))));
    assert_admitted("core.font-family", set(text(&"a".repeat(256))));
}

#[test]
fn one_invalid_mark_refuses_the_whole_change() {
    let insert = Operation::TextInsertRun(
        TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "hello").unwrap(),
    );
    let valid = mark("core.bold", set(CanonicalValue::Bool(true)));
    assert!(body(vec![insert.clone(), valid.clone()]).is_ok());
    let invalid = mark("bold", set(CanonicalValue::Bool(true)));
    assert!(matches!(
        body(vec![insert.clone(), valid.clone(), invalid.clone()]),
        Err(CollabError::InvalidRange)
    ));
    assert!(matches!(
        body(vec![invalid, insert, valid]),
        Err(CollabError::InvalidRange)
    ));
}

/// Canonical bytes of a valid change with one mark, edited in place without changing any length so
/// that the bytes stay canonical CBOR: the decoder, not the constructor, must refuse them.
fn decode_with_edit(
    key: &str,
    value: MarkValue,
    from: &[u8],
    to: &[u8],
) -> Result<ChangeRecord, CollabError> {
    assert_eq!(from.len(), to.len());
    let mut bytes = body(vec![mark(key, value)])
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
fn a_decoded_change_with_a_key_or_value_outside_the_catalog_is_refused() {
    let set_true = set(CanonicalValue::Bool(true));
    // A key of the same length that is not in the catalog.
    for replacement in [&b"core.bolt"[..], b"core.BOLD", b"xxxx.bold", b"bold.core"] {
        let decoded = decode_with_edit("core.bold", set_true.clone(), b"core.bold", replacement);
        assert!(
            matches!(decoded, Err(CollabError::InvalidRange)),
            "{replacement:?}: {decoded:?}"
        );
    }
    // The value true (82 01 f5) turned into false (82 01 f4).
    let decoded = decode_with_edit(
        "core.bold",
        set_true.clone(),
        &[0x82, 0x01, 0xf5],
        &[0x82, 0x01, 0xf4],
    );
    assert!(
        matches!(decoded, Err(CollabError::InvalidRange)),
        "{decoded:?}"
    );
    // A color text with a DEL byte: "red" -> "r\x7fd".
    let decoded = decode_with_edit(
        "core.color",
        set(text("red")),
        &[0x63, b'r', b'e', b'd'],
        &[0x63, b'r', 0x7f, b'd'],
    );
    assert!(
        matches!(decoded, Err(CollabError::InvalidRange)),
        "{decoded:?}"
    );
    // The unedited controls decode.
    for (key, value) in [
        ("core.bold", set_true),
        ("core.color", set(text("red"))),
        (
            "core.link",
            set(link(vec![("url", text("https://a.test"))])),
        ),
    ] {
        let bytes = body(vec![mark(key, value)])
            .unwrap()
            .canonical_bytes()
            .unwrap();
        assert!(ChangeRecord::decode(&bytes).is_ok(), "{key}");
    }
}
