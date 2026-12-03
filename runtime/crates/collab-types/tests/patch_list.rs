//! RM4.5 R3 (ADR-0022 decision 9, patch-list version 1): every patch is `[kind, payload]`, the kind
//! table is 0 to 11, and a consumer tolerates a kind it does not know (rule P-U). The literal byte
//! strings were produced by the independent Python CBOR encoder of `tools/oracle/cbor.py`, not by
//! the code under test. RM4.7 T2 types the kind 4 (`InlineChanged`, ADR-0024 decision 1).

use collab_codec::{encode, CborValue};
use collab_types::{
    CollabError, CommentId, ComponentId, Patch, PatchTarget, PlacementTarget, RemovedState, TextId,
    Utf16Range,
};

fn hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|index| u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap())
        .collect()
}

fn list_of(item: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x81];
    bytes.extend_from_slice(item);
    bytes
}

fn component(byte: u8) -> ComponentId {
    ComponentId::from_bytes([byte; 16])
}

fn slot(parent: u8, name: &str) -> PlacementTarget {
    PlacementTarget::ComponentSlot {
        parent: component(parent),
        slot: name.to_owned(),
    }
}

fn literal_patches() -> Vec<(&'static str, Patch, &'static str)> {
    vec![
        (
            "TextInserted",
            Patch::TextInserted {
                text_id: TextId::from_bytes([1; 16]),
                range: Utf16Range::new(2, 5),
                text: "alpha".into(),
            },
            "8200845001010101010101010101010101010101020565616c706861",
        ),
        (
            "TextDeleted",
            Patch::TextDeleted {
                text_id: TextId::from_bytes([2; 16]),
                range: Utf16Range::new(0, 4),
            },
            "82018350020202020202020202020202020202020004",
        ),
        (
            "MarksChanged",
            Patch::MarksChanged {
                text_id: TextId::from_bytes([3; 16]),
                range: Utf16Range::new(1, 3),
            },
            "82028350030303030303030303030303030303030103",
        ),
        (
            "CommentChanged",
            Patch::CommentChanged {
                comment_id: CommentId::from_bytes([4; 16]),
            },
            "8203815004040404040404040404040404040404",
        ),
        (
            "InlineChanged",
            Patch::InlineChanged {
                text_id: TextId::from_bytes([0x0e; 16]),
                range: Utf16Range::new(3, 1),
            },
            "820483500e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0301",
        ),
        (
            "ComponentInserted at the scope root",
            Patch::ComponentInserted {
                component_id: component(5),
                parent: PlacementTarget::ScopeRoot,
                index: 3,
            },
            "8205835005050505050505050505050505050505810003",
        ),
        (
            "ComponentInserted in a slot",
            Patch::ComponentInserted {
                component_id: component(5),
                parent: slot(6, "children"),
                index: 0,
            },
            "820583500505050505050505050505050505050583015006060606060606060606060606060606686368696c6472656e00",
        ),
        (
            "ComponentRemoved from a slot",
            Patch::ComponentRemoved {
                component_id: component(7),
                old_target: Some(slot(6, "children")),
                old_index: Some(2),
                new_state: RemovedState::Tombstoned,
            },
            "820684500707070707070707070707070707070783015006060606060606060606060606060606686368696c6472656e0202",
        ),
        (
            "ComponentRemoved from detached",
            Patch::ComponentRemoved {
                component_id: component(7),
                old_target: None,
                old_index: None,
                new_state: RemovedState::Detached,
            },
            "8206845007070707070707070707070707070707f6f601",
        ),
        (
            "ComponentMoved",
            Patch::ComponentMoved {
                component_id: component(8),
                old_target: PlacementTarget::ScopeRoot,
                old_index: 1,
                new_target: slot(6, "aside"),
                new_index: 0,
            },
            "82078550080808080808080808080808080808088100018301500606060606060606060606060606060665617369646500",
        ),
        (
            "ComponentChanged",
            Patch::ComponentChanged {
                component_id: component(9),
                field_paths: vec![("title".into(), None), ("cells".into(), Some("ab".into()))],
            },
            "82088250090909090909090909090909090909098282657469746c65f6826563656c6c73626162",
        ),
        (
            "DerivedChanged",
            Patch::DerivedChanged {
                component_id: component(10),
            },
            "820981500a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a",
        ),
        (
            "RegistryChanged",
            Patch::RegistryChanged {
                definition_hashes: vec![[0x11; 32], [0x22; 32]],
            },
            "820b81825820111111111111111111111111111111111111111111111111111111111111111158202222222222222222222222222222222222222222222222222222222222222222",
        ),
    ]
}

#[test]
fn patch_list_encodes_every_kind_as_kind_and_payload() {
    for (name, patch, literal) in literal_patches() {
        let item = hex(literal);
        // Every patch is a two-element array whose first element is the kind (all kinds below 24
        // are one byte), whatever the kind, including 0 to 3.
        assert_eq!(item[0], 0x82, "{name} is [kind, payload]");
        assert_eq!(u64::from(item[1]), patch.kind(), "{name} kind");
        let expected = list_of(&item);
        assert_eq!(
            Patch::encode_list_v1(std::slice::from_ref(&patch)).unwrap(),
            expected,
            "{name}"
        );
        assert_eq!(
            Patch::decode_list_v1(&expected).unwrap(),
            vec![patch.clone()],
            "{name}"
        );
    }
    // The kind table of ADR-0022 decision 9: 0 to 9 and 11 are typed here (RM4.7 T2 typed the
    // kind 4 of ADR-0024 decision 1), and the kind 10 (ADR-0024 decision 6, deferred beyond the
    // first release) is carried as an unrecognized reserved kind.
    let mut seen: Vec<u64> = literal_patches()
        .into_iter()
        .map(|(_, patch, _)| patch.kind())
        .collect();
    seen.dedup();
    assert_eq!(seen, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11]);
}

#[test]
fn the_patch_list_is_a_definite_array_of_patches() {
    let patches: Vec<Patch> = literal_patches()
        .into_iter()
        .map(|(_, patch, _)| patch)
        .collect();
    let bytes = Patch::encode_list_v1(&patches).unwrap();
    assert_eq!(bytes[0], 0x80 + patches.len() as u8);
    assert_eq!(Patch::decode_list_v1(&bytes).unwrap(), patches);
    assert_eq!(Patch::decode_list_v1(&[0x80]).unwrap(), Vec::<Patch>::new());
}

fn array(items: Vec<CborValue>) -> CborValue {
    CborValue::Array(items)
}

fn id(byte: u8) -> CborValue {
    CborValue::bytes_inline(&[byte; 16])
}

fn int(value: i128) -> CborValue {
    CborValue::Int(value)
}

fn text(value: &str) -> CborValue {
    CborValue::Text(value.into())
}

fn decode_one(patch: CborValue) -> Result<Vec<Patch>, CollabError> {
    Patch::decode_list_v1(&encode(&array(vec![patch])).unwrap())
}

fn patch_of(kind: i128, payload: Vec<CborValue>) -> CborValue {
    array(vec![int(kind), array(payload)])
}

#[test]
fn patch_decoder_refuses_the_flat_encoding_and_malformed_payloads() {
    // The flat encoding of ADR-0011 section 2 (kind, then the fields) is gone, for every kind.
    for flat in [
        array(vec![int(0), id(1), int(2), int(5), text("alpha")]),
        array(vec![int(1), id(1), int(0), int(4)]),
        array(vec![int(2), id(1), int(1), int(3)]),
        array(vec![int(3), id(1)]),
    ] {
        assert!(
            matches!(decode_one(flat), Err(CollabError::Codec(_))),
            "the flat encoding is refused"
        );
    }
    let malformed: Vec<(&str, CborValue)> = vec![
        ("an item of one element", array(vec![int(3)])),
        (
            "an item of three elements",
            array(vec![int(3), array(vec![id(1)]), int(0)]),
        ),
        (
            "a text kind",
            array(vec![text("TextInserted"), array(vec![])]),
        ),
        ("a payload that is not an array", array(vec![int(3), id(1)])),
        (
            "TextInserted without its text",
            patch_of(0, vec![id(1), int(0), int(1)]),
        ),
        (
            "TextInserted with a trailing element",
            patch_of(0, vec![id(1), int(0), int(1), text("a"), int(9)]),
        ),
        (
            "TextDeleted with a text start",
            patch_of(1, vec![id(1), text("0"), int(1)]),
        ),
        (
            "MarksChanged with two elements",
            patch_of(2, vec![id(1), int(1)]),
        ),
        (
            "CommentChanged with two elements",
            patch_of(3, vec![id(1), int(1)]),
        ),
        (
            "ComponentInserted with an index above u32",
            patch_of(5, vec![id(1), array(vec![int(0)]), int(4_294_967_296)]),
        ),
        (
            "ComponentRemoved with a target and no index",
            patch_of(6, vec![id(1), array(vec![int(0)]), CborValue::Null, int(1)]),
        ),
        (
            "ComponentRemoved with an index and no target",
            patch_of(6, vec![id(1), CborValue::Null, int(0), int(1)]),
        ),
        (
            "ComponentRemoved with the state 3",
            patch_of(6, vec![id(1), CborValue::Null, CborValue::Null, int(3)]),
        ),
        (
            "ComponentRemoved with the state 0",
            patch_of(6, vec![id(1), CborValue::Null, CborValue::Null, int(0)]),
        ),
        (
            "ComponentChanged with no field path",
            patch_of(8, vec![id(1), array(vec![])]),
        ),
        (
            "ComponentChanged with an empty field name",
            patch_of(
                8,
                vec![id(1), array(vec![array(vec![text(""), CborValue::Null])])],
            ),
        ),
        (
            "ComponentChanged with a 65 byte field name",
            patch_of(
                8,
                vec![
                    id(1),
                    array(vec![array(vec![text(&"f".repeat(65)), CborValue::Null])]),
                ],
            ),
        ),
        (
            "ComponentChanged with an integer key",
            patch_of(8, vec![id(1), array(vec![array(vec![text("a"), int(1)])])]),
        ),
        (
            "DerivedChanged with two elements",
            patch_of(9, vec![id(1), int(1)]),
        ),
        (
            "RegistryChanged with no hash",
            patch_of(11, vec![array(vec![])]),
        ),
        (
            "RegistryChanged with a 31 byte hash",
            patch_of(11, vec![array(vec![CborValue::Bytes(vec![1; 31])])]),
        ),
        (
            "RegistryChanged with a bare hash list",
            patch_of(11, vec![CborValue::Bytes(vec![1; 32])]),
        ),
    ];
    for (name, patch) in malformed {
        assert!(
            matches!(decode_one(patch), Err(CollabError::Codec(_))),
            "{name} must be refused as a codec error"
        );
    }
    // A placement target keeps the class of the shared placement-target decoder (a structural
    // refusal), which is not a patch-specific shape.
    for (name, patch) in [
        (
            "ComponentInserted with a malformed target",
            patch_of(5, vec![id(1), array(vec![int(2)]), int(0)]),
        ),
        (
            "ComponentInserted with an empty slot name",
            patch_of(5, vec![id(1), array(vec![int(1), id(2), text("")]), int(0)]),
        ),
        (
            "ComponentMoved with a null target",
            patch_of(
                7,
                vec![id(1), CborValue::Null, int(0), array(vec![int(0)]), int(1)],
            ),
        ),
    ] {
        assert!(decode_one(patch).is_err(), "{name} must be refused");
    }
    // A wrong identifier width keeps its own class.
    assert!(matches!(
        decode_one(patch_of(3, vec![CborValue::bytes_inline(&[1; 8])])),
        Err(CollabError::InvalidIdLength { .. })
    ));
    assert!(matches!(
        decode_one(patch_of(9, vec![CborValue::bytes_inline(&[1; 17])])),
        Err(CollabError::InvalidIdLength { .. })
    ));
    // A trailing byte after the list is a canonical-decoding error.
    let mut trailing = Patch::encode_list_v1(&[Patch::DerivedChanged {
        component_id: component(1),
    }])
    .unwrap();
    trailing.push(0);
    assert!(matches!(
        Patch::decode_list_v1(&trailing),
        Err(CollabError::Codec(_))
    ));
    // The list itself must be an array.
    assert!(matches!(
        Patch::decode_list_v1(&encode(&int(0)).unwrap()),
        Err(CollabError::Codec(_))
    ));
}

#[test]
fn unknown_patch_kind_is_tolerated_with_raw_bytes_and_target() {
    // Rule P-U. A kind above 11 keeps its raw canonical bytes and never fails the list. The
    // target is the 16-byte identifier named by payload[0], and the whole document otherwise.
    let raw_with_identifier = hex("820c82500d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d01");
    let raw_without_identifier = hex("8218c8816178");
    let mut bytes = vec![0x84];
    bytes.extend_from_slice(&hex(literal_patches()[3].2));
    bytes.extend_from_slice(&raw_with_identifier);
    bytes.extend_from_slice(&raw_without_identifier);
    bytes.extend_from_slice(&hex(literal_patches()[11].2));
    let decoded = Patch::decode_list_v1(&bytes).expect("unknown kinds never fail the list");
    assert_eq!(decoded.len(), 4);
    assert_eq!(
        decoded[0],
        Patch::CommentChanged {
            comment_id: CommentId::from_bytes([4; 16])
        }
    );
    assert_eq!(
        decoded[1],
        Patch::Unrecognized {
            kind: 12,
            raw: raw_with_identifier.clone(),
            target: PatchTarget::Identifier([0x0d; 16]),
        }
    );
    assert_eq!(
        decoded[2],
        Patch::Unrecognized {
            kind: 200,
            raw: raw_without_identifier.clone(),
            target: PatchTarget::Document,
        }
    );
    assert_eq!(
        decoded[3],
        Patch::DerivedChanged {
            component_id: component(10)
        }
    );
    // The list re-encodes to the received bytes, so a relay keeps what it does not understand.
    assert_eq!(Patch::encode_list_v1(&decoded).unwrap(), bytes);
    assert_eq!(decoded[1].kind(), 12);
    assert_eq!(decoded[2].kind(), 200);

    // A payload that is not an array, an empty payload, a 15-byte or a 17-byte first element, and
    // a text first element target the whole document.
    for payload in [
        CborValue::Null,
        array(vec![]),
        array(vec![CborValue::bytes_inline(&[1; 15])]),
        array(vec![CborValue::Bytes(vec![1; 17])]),
        array(vec![text("0123456789abcdef")]),
        array(vec![int(7)]),
    ] {
        let item = array(vec![int(13), payload]);
        let patches = decode_one(item.clone()).unwrap();
        let [Patch::Unrecognized { kind, raw, target }] = patches.as_slice() else {
            panic!("an unknown kind is carried as unrecognized");
        };
        assert_eq!(*kind, 13);
        assert_eq!(raw, &encode(&item).unwrap());
        assert_eq!(*target, PatchTarget::Document);
    }
    // The kind is an unsigned integer of any width.
    let huge = array(vec![int(i128::from(u64::MAX)), array(vec![id(2)])]);
    let patches = decode_one(huge).unwrap();
    assert!(matches!(
        patches.as_slice(),
        [Patch::Unrecognized { kind, target: PatchTarget::Identifier(bytes), .. }]
            if *kind == u64::MAX && *bytes == [2; 16]
    ));
}

#[test]
fn the_reserved_patch_kind_10_is_carried_as_unrecognized() {
    // The kind 10 (SuggestionChanged) belongs to ADR-0024 decision 6, which is deferred beyond the
    // first release. It is a reserved kind and is carried with the rule P-U semantics: so a peer
    // that already emits it does not break a consumer of this build. The kind 4 is typed since
    // RM4.7 T2 (see the test below).
    let suggestion = hex("820a81500f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f");
    let decoded = Patch::decode_list_v1(&list_of(&suggestion)).unwrap();
    assert_eq!(
        decoded,
        vec![Patch::Unrecognized {
            kind: 10,
            raw: suggestion.clone(),
            target: PatchTarget::Identifier([0x0f; 16]),
        }]
    );
    assert_eq!(
        Patch::encode_list_v1(&decoded).unwrap(),
        list_of(&suggestion)
    );
}

#[test]
fn the_patch_kind_4_is_typed_as_inline_changed() {
    // ADR-0024 decision 1: `[4, [text-id, start, len]]`, the payload of kinds 1 and 2. A peer that
    // emitted the kind before it was typed (an atom of length 2) still decodes, because the length
    // is a payload value and not a rule of the codec.
    let raw = hex("820483500e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0002");
    let decoded = Patch::decode_list_v1(&list_of(&raw)).unwrap();
    let expected = Patch::InlineChanged {
        text_id: TextId::from_bytes([0x0e; 16]),
        range: Utf16Range::new(0, 2),
    };
    assert_eq!(decoded, vec![expected.clone()]);
    assert_eq!(expected.kind(), 4);
    assert_eq!(
        expected.target(),
        PatchTarget::Identifier([0x0e; 16]),
        "a consumer resynchronizes the text that the patch names"
    );
    assert_eq!(Patch::encode_list_v1(&decoded).unwrap(), list_of(&raw));
    // A payload of the wrong arity is a codec failure, as for the kinds 1 and 2.
    let id = "500e0e0e0e0e0e0e0e0e0e0e0e0e0e0e0e";
    for bad in [
        format!("820481{id}"),
        format!("820482{id}00"),
        format!("820484{id}000101"),
    ] {
        assert!(
            matches!(
                Patch::decode_list_v1(&list_of(&hex(&bad))),
                Err(CollabError::Codec(_))
            ),
            "{bad}"
        );
    }
}
