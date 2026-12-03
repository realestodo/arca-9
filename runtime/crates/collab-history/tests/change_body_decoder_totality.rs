//! Decoder-totality proof suite for the change-body ingress path.
//!
//! `ChangeBody::decode` historically re-encoded every decoded body and
//! compared bytes to prove canonicality. That check was retired when the
//! canonical decoder started enforcing the complete supported profile
//! (shortest integer/length arguments, definite lengths, sorted unique map
//! keys, frozen simple values) during decoding. This suite is the standing
//! proof the retirement rests on, at the change-record level the relay,
//! runtime, and providers consume:
//!
//! 1. Round-trip identity: for every accepted input, re-encoding the decoded
//!    body reproduces the received bytes exactly, and the `ChangeId` is the
//!    hash of exactly the received bytes.
//! 2. Rejection totality: every non-canonical mutation the byte-compare used
//!    to catch (non-minimal integers, indefinite lengths, unsorted or
//!    duplicate map keys, trailing bytes, truncation) is rejected by the
//!    decoder itself.

use collab_history::{change_id_for_bytes, ChangeBody, ChangeBodyInit, ChangeRecord};
use collab_types::{
    ActorId, AtomRef, ChangeId, ChangeMetadata, CollabError, DocumentId, Operation, ScopeId,
    TextId, TextInsertRun, TransactionId,
};

fn sample_metadata() -> ChangeMetadata {
    ChangeMetadata {
        origin: Some("a".into()),
        intent_label: Some("b".into()),
        ..ChangeMetadata::default()
    }
}

fn sample_change(
    metadata: ChangeMetadata,
    actor_sequence: u64,
    dependencies: Vec<ChangeId>,
) -> Vec<u8> {
    let insert = TextInsertRun::new(
        TextId::from_bytes([3; 16]),
        AtomRef::Start,
        AtomRef::End,
        "x",
    )
    .unwrap();
    ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::from_bytes([1; 16]),
        scope_id: ScopeId::from_bytes([2; 16]),
        actor_id: ActorId::from_bytes([4; 16]),
        actor_sequence,
        dependencies,
        transaction_id: TransactionId::from_bytes([9; 16]),
        metadata,
        operations: vec![Operation::TextInsertRun(insert)],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap()
}

fn corpus() -> Vec<Vec<u8>> {
    let first = sample_change(ChangeMetadata::default(), 1, Vec::new());
    let first_id = change_id_for_bytes(&first).unwrap();
    vec![
        first,
        sample_change(sample_metadata(), 1, Vec::new()),
        sample_change(sample_metadata(), 3, vec![first_id]),
    ]
}

#[test]
fn accepted_inputs_round_trip_byte_identically_and_pin_the_change_id() {
    for bytes in corpus() {
        let record = ChangeRecord::decode(&bytes).expect("canonical corpus input must decode");
        assert_eq!(
            record.body().canonical_bytes().unwrap(),
            bytes,
            "decode-then-encode must reproduce the received bytes exactly"
        );
        assert_eq!(record.canonical_bytes(), bytes.as_slice());
        assert_eq!(record.id(), change_id_for_bytes(&bytes).unwrap());
    }
}

#[test]
fn rejects_non_minimal_integer_encoding() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    // The change body is array(9) with format_version = 2 first: 0x89 0x02.
    assert_eq!(&bytes[..2], &[0x89, 0x02]);
    let mut mutated = Vec::with_capacity(bytes.len() + 1);
    mutated.extend_from_slice(&[0x89, 0x18, 0x02]);
    mutated.extend_from_slice(&bytes[2..]);
    let error = ChangeRecord::decode(&mutated).unwrap_err();
    assert!(
        matches!(&error, CollabError::Codec(message) if message.contains("non-shortest")),
        "non-minimal integer must be rejected by the decoder: {error:?}"
    );
}

#[test]
fn rejects_indefinite_length_array() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    assert_eq!(bytes[0], 0x89);
    let mut mutated = bytes.clone();
    mutated[0] = 0x9f;
    mutated.push(0xff);
    let error = ChangeRecord::decode(&mutated).unwrap_err();
    assert!(
        matches!(&error, CollabError::Codec(message) if message.contains("indefinite")),
        "indefinite-length array must be rejected by the decoder: {error:?}"
    );
}

#[test]
fn rejects_indefinite_length_byte_string() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    // document_id follows the version integer: bytes(16) header 0x50.
    assert_eq!(bytes[2], 0x50);
    let mut mutated = Vec::with_capacity(bytes.len() + 2);
    mutated.extend_from_slice(&bytes[..2]);
    mutated.push(0x5f); // indefinite byte string
    mutated.push(0x50); // one definite 16-byte chunk
    mutated.extend_from_slice(&bytes[3..3 + 16]);
    mutated.push(0xff); // break
    mutated.extend_from_slice(&bytes[3 + 16..]);
    let error = ChangeRecord::decode(&mutated).unwrap_err();
    assert!(
        matches!(&error, CollabError::Codec(message) if message.contains("indefinite")),
        "indefinite-length byte string must be rejected by the decoder: {error:?}"
    );
}

/// The canonical metadata map for `sample_metadata()`: origin at integer key
/// 1, intent_label at integer key 4.
const CANONICAL_METADATA: [u8; 7] = [0xa2, 0x01, 0x61, b'a', 0x04, 0x61, b'b'];

fn splice_metadata(bytes: &[u8], replacement: &[u8]) -> Vec<u8> {
    let position = bytes
        .windows(CANONICAL_METADATA.len())
        .position(|window| window == CANONICAL_METADATA)
        .expect("canonical metadata map bytes must appear exactly once");
    assert_eq!(
        bytes
            .windows(CANONICAL_METADATA.len())
            .filter(|window| *window == CANONICAL_METADATA)
            .count(),
        1
    );
    let mut mutated =
        Vec::with_capacity(bytes.len() - CANONICAL_METADATA.len() + replacement.len());
    mutated.extend_from_slice(&bytes[..position]);
    mutated.extend_from_slice(replacement);
    mutated.extend_from_slice(&bytes[position + CANONICAL_METADATA.len()..]);
    mutated
}

#[test]
fn rejects_unsorted_map_keys() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    let mutated = splice_metadata(&bytes, &[0xa2, 0x04, 0x61, b'b', 0x01, 0x61, b'a']);
    let error = ChangeRecord::decode(&mutated).unwrap_err();
    assert!(
        matches!(&error, CollabError::Codec(message) if message.contains("map key")),
        "unsorted map keys must be rejected by the decoder: {error:?}"
    );
}

#[test]
fn rejects_duplicate_map_keys() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    let mutated = splice_metadata(&bytes, &[0xa2, 0x01, 0x61, b'a', 0x01, 0x61, b'a']);
    let error = ChangeRecord::decode(&mutated).unwrap_err();
    assert!(
        matches!(&error, CollabError::Codec(message) if message.contains("map key")),
        "duplicate map keys must be rejected by the decoder: {error:?}"
    );
}

#[test]
fn rejects_trailing_bytes_and_truncation() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    let mut trailing = bytes.clone();
    trailing.push(0x00);
    assert!(ChangeRecord::decode(&trailing).is_err());
    let truncated = &bytes[..bytes.len() - 1];
    assert!(ChangeRecord::decode(truncated).is_err());
}

#[test]
fn rejects_non_minimal_length_arguments() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    // document_id is bytes(16): canonical header 0x50. Re-encode the same
    // length with a one-byte argument (0x58 0x10) and a two-byte argument
    // (0x59 0x00 0x10); both are non-shortest and must be rejected.
    assert_eq!(bytes[2], 0x50);
    for header in [[0x58, 0x10].as_slice(), [0x59, 0x00, 0x10].as_slice()] {
        let mut mutated = Vec::with_capacity(bytes.len() + header.len());
        mutated.extend_from_slice(&bytes[..2]);
        mutated.extend_from_slice(header);
        mutated.extend_from_slice(&bytes[3..]);
        let error = ChangeRecord::decode(&mutated).unwrap_err();
        assert!(
            matches!(&error, CollabError::Codec(message) if message.contains("non-shortest")),
            "non-minimal length argument must be rejected by the decoder: {error:?}"
        );
    }
}

#[test]
fn rejects_tags_and_floating_point_values() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    assert_eq!(&bytes[..2], &[0x89, 0x02]);
    // Tag (major type 6) wrapping the format-version integer.
    let mut tagged = Vec::with_capacity(bytes.len() + 1);
    tagged.extend_from_slice(&[0x89, 0xc0, 0x02]);
    tagged.extend_from_slice(&bytes[2..]);
    assert!(
        ChangeRecord::decode(&tagged).is_err(),
        "tags are outside the canonical profile and must be rejected"
    );
    // Float16 2.0 (major type 7) in place of the format-version integer.
    let mut float = Vec::with_capacity(bytes.len() + 2);
    float.extend_from_slice(&[0x89, 0xf9, 0x40, 0x00]);
    float.extend_from_slice(&bytes[2..]);
    assert!(
        ChangeRecord::decode(&float).is_err(),
        "floating-point values are outside the canonical profile and must be rejected"
    );
}

#[test]
fn rejects_invalid_utf8_in_text_strings() {
    let bytes = sample_change(sample_metadata(), 1, Vec::new());
    // The metadata origin text "a" encodes as 0x61 0x61 inside the canonical
    // metadata map; corrupt its payload byte into invalid UTF-8.
    let mutated = splice_metadata(&bytes, &[0xa2, 0x01, 0x61, 0xff, 0x04, 0x61, b'b']);
    assert!(
        ChangeRecord::decode(&mutated).is_err(),
        "invalid UTF-8 in a text string must be rejected by the decoder"
    );
}

/// Re-encodes `bytes` with its dependency array (field 5) replaced.
fn with_dependencies(bytes: &[u8], dependencies: &[ChangeId]) -> Vec<u8> {
    let collab_codec::CborValue::Array(mut fields) = collab_codec::decode_canonical(bytes).unwrap()
    else {
        panic!("change body must be an array");
    };
    fields[5] = collab_codec::CborValue::Array(
        dependencies
            .iter()
            .map(|id| collab_codec::CborValue::Bytes(id.as_bytes().to_vec()))
            .collect(),
    );
    collab_codec::encode(&collab_codec::CborValue::Array(fields)).unwrap()
}

#[test]
fn rejects_dependency_lists_that_are_not_strictly_ascending() {
    // A dependency list is a set: accepting an unsorted or duplicated list
    // and normalizing it after decode would give one logical change a second
    // ChangeId, because the ChangeId hashes the received bytes.
    let low = ChangeId::from_bytes([1; 32]);
    let high = ChangeId::from_bytes([2; 32]);
    let canonical = sample_change(sample_metadata(), 2, vec![low, high]);
    assert_eq!(with_dependencies(&canonical, &[low, high]), canonical);
    for dependencies in [vec![high, low], vec![low, low], vec![low, high, high]] {
        let bytes = with_dependencies(&canonical, &dependencies);
        assert!(
            matches!(
                ChangeRecord::decode(&bytes),
                Err(CollabError::Structural(_))
            ),
            "{dependencies:?} must be rejected"
        );
    }
}
