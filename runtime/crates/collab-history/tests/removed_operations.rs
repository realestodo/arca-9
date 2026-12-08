//! RM4.5 R3 (ADR-0022 decision 1): operations 96, 112, 113, 114, and 115 are removed without a
//! reader. A change that carries one of those tags must fail as an unknown operation tag, whatever
//! the payload that the retired reader used to accept. The fourteen supported codes (operation 36,
//! the root text creation of RT1, joined the nine of RM4.5; operation 35, the inline atom of
//! ADR-0024 decision 1, joined them in RM4.7 T2; and operation 132, the scope policy setter of
//! ADR-0027, joined them in Wave 1) are the whole operation set of change-body 2.

use collab_codec::{decode_canonical, encode, CborValue};
use collab_history::ChangeBody;
use collab_types::{CollabError, CHANGE_BODY_OPERATION_TAGS};

const SUPPORTED: [u64; 14] = [0, 32, 33, 34, 35, 36, 80, 81, 82, 128, 129, 130, 131, 132];

fn bytes16(byte: u8) -> CborValue {
    CborValue::Bytes(vec![byte; 16])
}

fn text(value: &str) -> CborValue {
    CborValue::Text(value.into())
}

fn int(value: i128) -> CborValue {
    CborValue::Int(value)
}

/// The old payload shape of each removed operation, as the retired reader accepted it.
fn removed_operations() -> Vec<(u64, CborValue)> {
    vec![
        (
            96,
            CborValue::Array(vec![
                bytes16(1),
                bytes16(2),
                CborValue::Array(vec![int(0)]),
                CborValue::Array(vec![int(0)]),
                CborValue::Array(vec![int(1)]),
            ]),
        ),
        (
            112,
            CborValue::Array(vec![
                bytes16(1),
                CborValue::Array(vec![CborValue::Array(vec![
                    text("score"),
                    CborValue::Array(vec![int(1)]),
                ])]),
            ]),
        ),
        (
            113,
            CborValue::Array(vec![
                bytes16(1),
                text("row-1"),
                text("score"),
                CborValue::Array(vec![int(1), int(7)]),
            ]),
        ),
        (114, CborValue::Array(vec![bytes16(1), bytes16(2)])),
        (
            115,
            CborValue::Array(vec![bytes16(1), bytes16(2), text("label"), text("value")]),
        ),
    ]
}

/// A canonical change body (format 2) whose only operation is `operation`.
fn change_with(operation: CborValue) -> Vec<u8> {
    encode(&CborValue::Array(vec![
        int(2),
        bytes16(1),
        bytes16(2),
        bytes16(3),
        int(1),
        CborValue::Array(Vec::new()),
        bytes16(8),
        CborValue::Map(Vec::new()),
        CborValue::Array(vec![operation]),
    ]))
    .unwrap()
}

fn unknown_opcode(result: Result<ChangeBody, CollabError>) -> bool {
    matches!(result, Err(CollabError::Structural(message)) if message == "unknown operation opcode")
}

#[test]
fn removed_operation_tags_decode_as_unknown_opcode() {
    for (tag, payload) in removed_operations() {
        let bytes = change_with(CborValue::Array(vec![int(i128::from(tag)), payload]));
        decode_canonical(&bytes).expect("the bytes are canonical CBOR");
        assert!(
            unknown_opcode(ChangeBody::decode_canonical(&bytes)),
            "operation {tag} must be refused as an unknown operation tag"
        );
    }
}

#[test]
fn every_unsupported_tag_is_an_unknown_opcode() {
    for tag in 0u64..=255 {
        if SUPPORTED.contains(&tag) {
            continue;
        }
        let bytes = change_with(CborValue::Array(vec![
            int(i128::from(tag)),
            CborValue::Null,
        ]));
        assert!(
            unknown_opcode(ChangeBody::decode_canonical(&bytes)),
            "tag {tag} is not an operation of change-body 2"
        );
    }
}

#[test]
fn operation_tag_table_lists_the_thirteen_supported_codes() {
    assert_eq!(CHANGE_BODY_OPERATION_TAGS, SUPPORTED.as_slice());
}
