//! Host commands (RM4.5 R4, ADR-0022 decision 5): the closed grammar of the generic write commands
//! that the native C ABI and the WASM binding accept as canonical CBOR, and the created-identities
//! list that every commit and step result carries.
//!
//! Failure list items T2 to T5 of the R4 entry of the remediation brief.

use collab_codec::{canonical_map, decode_canonical, encode, CborValue};
use collab_history::{
    decode_created_identities, decode_host_command, decode_host_step, encode_created_identities,
    encode_host_command, encode_host_step, encode_host_transaction, HostCommand,
    HOST_COMMAND_STEP_TAGS, HOST_COMMAND_TRANSACTION_TAG,
};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    BlockRef, CanonicalValue, CollabError, Command, CommentId, CommentStatus, ComponentId,
    ComponentReference, CreatedIdentity, DefinitionKey, MarkBoundaryMode, MarkValue, MetadataValue,
    PinnedDefinitionKey, PlacementTarget, ScopeId, ScopePolicyV1, ScopeRootPolicy, TextId,
};
use std::collections::BTreeMap;

fn text(byte: u8) -> TextId {
    TextId::from_bytes([byte; 16])
}

fn component(byte: u8) -> ComponentId {
    ComponentId::from_bytes([byte; 16])
}

fn pinned() -> PinnedDefinitionKey {
    PinnedDefinitionKey {
        type_id: "com.example.card".into(),
        schema_version: 3,
        definition_hash: [7; 32],
    }
}

fn slot_target() -> PlacementTarget {
    PlacementTarget::ComponentSlot {
        parent: component(0x20),
        slot: "children".into(),
    }
}

/// One command of every step kind, in tag order.
fn every_step_command() -> Vec<Command> {
    vec![
        Command::InsertText {
            text_id: text(1),
            scalar_index: 3,
            text: "hello \u{1f30d}".into(),
        },
        Command::DeleteText {
            text_id: text(1),
            start_scalar: 1,
            end_scalar: 4,
        },
        Command::SetMark {
            text_id: text(1),
            start_scalar: 0,
            end_scalar: 5,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Expanding,
        },
        Command::ClearMark {
            text_id: text(1),
            start_scalar: 0,
            end_scalar: 5,
            key: "core.bold".into(),
            boundary_mode: MarkBoundaryMode::Fixed,
        },
        Command::CreateTextComment {
            text_id: text(1),
            start_scalar: 2,
            end_scalar: 6,
            body: "check".into(),
            created_by: MetadataValue::Text("reviewer".into()),
            quoted_context: Some("quoted".into()),
        },
        Command::CreateComponent {
            definition: pinned(),
            initial_fields: BTreeMap::from([
                ("level".to_owned(), CanonicalValue::Int(2)),
                ("title".to_owned(), CanonicalValue::Text("t".into())),
            ]),
            references: BTreeMap::from([(
                "source".to_owned(),
                ComponentReference {
                    target_scope: ScopeId::from_bytes([9; 16]),
                    target_component: component(0x30),
                },
            )]),
        },
        Command::SetField {
            component_id: component(0x40),
            field: "cells".into(),
            key: Some("row-1:name".into()),
            value: MarkValue::Set(CanonicalValue::Text("Ada".into())),
        },
        Command::AppendRegistryDefinitions {
            definitions: vec![CanonicalValue::Map(vec![(
                CanonicalValue::Text("manifest_format".into()),
                CanonicalValue::Int(1),
            )])],
        },
        Command::AttachComponent {
            component_id: component(0x41),
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::Component(component(0x42)),
        },
        Command::MoveComponent {
            component_id: component(0x41),
            target: slot_target(),
            before: BlockRef::Component(component(0x43)),
            after: BlockRef::End,
        },
        Command::DetachComponent {
            component_id: component(0x44),
        },
        Command::TombstoneComponent {
            component_id: component(0x45),
        },
        Command::RestoreComponent {
            component_id: component(0x46),
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        },
        // Tag 15 (ADR-0022 decision 2.3): tag 14 stays the transaction tag.
        Command::CreateRootText,
        // Tag 16 (ADR-0024 decision 1): one inline atom at a visible gap.
        Command::InsertInline {
            text_id: text(1),
            scalar_index: 2,
            kind: InlineKind::Mention,
            value: mention_value("user:1", Some("Ada")),
        },
        // Tag 17 (RM4.8, ADR-0024 rule K2): a reply to a comment thread.
        Command::AppendComment {
            comment_id: CommentId::from_bytes([7; 16]),
            body: "reply".into(),
            author: MetadataValue::Text("ana".into()),
        },
        // Tag 18 (RM4.8, ADR-0024 rule K3): the status of a comment thread.
        Command::SetCommentStatus {
            comment_id: CommentId::from_bytes([7; 16]),
            status: CommentStatus::Resolved,
        },
        // Tag 19 (ADR-0027): genesis document scope policy.
        Command::SetScopePolicy(ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![DefinitionKey::new("core.paragraph", 1)],
                allowed_capabilities: vec![],
                max: Some(64),
                leading: None,
            }),
            protected_definitions: vec![],
            text_policy_overrides: vec![],
        }),
    ]
}

/// The value of a mention: `ref` and an optional `label`, in the canonical order of the keys.
fn mention_value(reference: &str, label: Option<&str>) -> CanonicalValue {
    let mut entries = vec![(
        CanonicalValue::Text("ref".into()),
        CanonicalValue::Text(reference.into()),
    )];
    if let Some(label) = label {
        entries.push((
            CanonicalValue::Text("label".into()),
            CanonicalValue::Text(label.into()),
        ));
    }
    CanonicalValue::Map(entries)
}

fn array(items: Vec<CborValue>) -> CborValue {
    CborValue::Array(items)
}

fn uint(value: i128) -> CborValue {
    CborValue::Int(value)
}

fn id16(byte: u8) -> CborValue {
    CborValue::Bytes(vec![byte; 16])
}

/// A well-formed InsertText command value, the base of the refusal tests.
fn insert_text_value() -> CborValue {
    array(vec![
        uint(1),
        array(vec![id16(1), uint(0), CborValue::Text("x".into())]),
    ])
}

fn refused(value: CborValue) -> CollabError {
    let bytes = encode(&value).unwrap();
    decode_host_command(&bytes).expect_err("the grammar must refuse this command")
}

fn is_structural(error: &CollabError) -> bool {
    matches!(error, CollabError::Structural(_))
}

#[test]
fn every_step_command_round_trips_and_is_canonical() {
    let commands = every_step_command();
    assert_eq!(commands.len(), HOST_COMMAND_STEP_TAGS.len());
    for (index, command) in commands.iter().enumerate() {
        let bytes = encode_host_step(command)
            .unwrap_or_else(|error| panic!("command {index} must encode: {error:?}"));
        // The first element of the encoding is the command tag, in tag order.
        let value = decode_canonical(&bytes).unwrap();
        let CborValue::Array(items) = &value else {
            panic!("a host command is an array")
        };
        assert_eq!(
            items[0],
            CborValue::Int(i128::from(HOST_COMMAND_STEP_TAGS[index])),
            "tag of command {index}"
        );
        assert_eq!(
            encode(&value).unwrap(),
            bytes,
            "encoding of command {index} is canonical"
        );
        assert_eq!(
            decode_host_command(&bytes).unwrap(),
            HostCommand::Step(command.clone()),
            "command {index} round trips"
        );
        assert_eq!(
            decode_host_step(&bytes).unwrap(),
            *command,
            "step decode of command {index}"
        );
        assert_eq!(
            encode_host_command(&HostCommand::Step(command.clone())).unwrap(),
            bytes
        );
    }
}

#[test]
fn a_transaction_round_trips_as_one_batch_tag_14() {
    let commands = every_step_command();
    let bytes = encode_host_transaction(&commands).unwrap();
    let value = decode_canonical(&bytes).unwrap();
    let CborValue::Array(items) = &value else {
        panic!("a host transaction is an array")
    };
    assert_eq!(
        items[0],
        CborValue::Int(i128::from(HOST_COMMAND_TRANSACTION_TAG))
    );
    assert_eq!(HOST_COMMAND_TRANSACTION_TAG, 14);
    assert_eq!(
        decode_host_command(&bytes).unwrap(),
        HostCommand::Transaction(commands.clone())
    );
    assert_eq!(
        encode_host_command(&HostCommand::Transaction(commands)).unwrap(),
        bytes
    );
    // A transaction is never a step.
    assert!(is_structural(&decode_host_step(&bytes).unwrap_err()));
}

#[test]
fn the_step_tags_are_one_to_thirteen_and_fifteen_to_eighteen_in_command_order() {
    // Tag 14 is the transaction tag, so the root text command (RT1) took tag 15 and no existing
    // tag moved, the inline command (ADR-0024 decision 1) took tag 16, comment reply and comment
    // status (RM4.8) took tags 17 and 18, and SetScopePolicy (ADR-0027) took tag 19.
    assert_eq!(
        HOST_COMMAND_STEP_TAGS,
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19]
    );
    assert!(!HOST_COMMAND_STEP_TAGS.contains(&HOST_COMMAND_TRANSACTION_TAG));
}

#[test]
fn anchored_commands_are_the_only_commands_that_are_not_host_commands() {
    // S7: every variant of `Command` has a host form but the anchored text commands, which name
    // atoms of a text and not scalar indices. The typed component commands no longer exist.
    let anchor = collab_types::TextAnchor {
        text_id: TextId::from_bytes([0x11; 16]),
        left: collab_types::AtomRef::Start,
        right: collab_types::AtomRef::End,
        association: collab_types::AnchorAssociation::AfterConcurrent,
    };
    let anchored = Command::AnchoredText(Box::new(collab_types::AnchoredTextCommand::Insert {
        anchor,
        text: "x".into(),
    }));
    assert!(
        is_structural(&encode_host_step(&anchored).unwrap_err()),
        "an anchored command is not a host command"
    );
    assert!(encode_host_transaction(&[anchored]).is_err());
    assert!(encode_host_transaction(&[]).is_err(), "an empty batch");
}

#[test]
fn the_decoder_refuses_non_canonical_and_trailing_bytes() {
    let good = encode(&insert_text_value()).unwrap();
    assert!(decode_host_command(&good).is_ok());

    // Trailing bytes after one complete command.
    let mut trailing = good.clone();
    trailing.push(0);
    assert!(matches!(
        decode_host_command(&trailing),
        Err(CollabError::Codec(_))
    ));

    // A non-shortest tag: 0x18 0x01 instead of 0x01.
    let mut long_tag = good.clone();
    long_tag.splice(1..2, [0x18, 0x01]);
    assert!(matches!(
        decode_host_command(&long_tag),
        Err(CollabError::Codec(_))
    ));

    // An indefinite-length outer array.
    let mut indefinite = good.clone();
    indefinite[0] = 0x9f;
    indefinite.push(0xff);
    assert!(matches!(
        decode_host_command(&indefinite),
        Err(CollabError::Codec(_))
    ));

    // Truncated input and empty input.
    assert!(decode_host_command(&good[..good.len() - 1]).is_err());
    assert!(decode_host_command(&[]).is_err());
}

#[test]
fn the_decoder_refuses_unknown_tags_and_wrong_arities() {
    for tag in [0, 20, 255, 65_536] {
        let error = refused(array(vec![
            uint(tag),
            array(vec![id16(1), uint(0), CborValue::Text("x".into())]),
        ]));
        assert!(is_structural(&error), "tag {tag}: {error:?}");
    }
    // A negative tag and a non-integer tag.
    assert!(matches!(
        refused(array(vec![uint(-1), array(vec![])])),
        CollabError::Structural(_) | CollabError::Codec(_)
    ));
    assert!(is_structural(&refused(array(vec![
        CborValue::Text("InsertText".into()),
        array(vec![])
    ]))));
    // The command is a two element array.
    assert!(is_structural(&refused(array(vec![uint(1)]))));
    assert!(is_structural(&refused(array(vec![
        uint(1),
        array(vec![id16(1), uint(0), CborValue::Text("x".into())]),
        uint(0)
    ]))));
    // The payload arity of every step command.
    let payload_with_one_extra = |tag: i128, payload: Vec<CborValue>| {
        let mut extended = payload;
        extended.push(uint(0));
        array(vec![uint(tag), array(extended)])
    };
    assert!(is_structural(&refused(payload_with_one_extra(
        1,
        vec![id16(1), uint(0), CborValue::Text("x".into())]
    ))));
    assert!(is_structural(&refused(payload_with_one_extra(
        2,
        vec![id16(1), uint(0), uint(1)]
    ))));
    assert!(is_structural(&refused(payload_with_one_extra(
        11,
        vec![id16(1)]
    ))));
    assert!(is_structural(&refused(payload_with_one_extra(
        12,
        vec![id16(1)]
    ))));
    // A payload that is missing an element.
    assert!(is_structural(&refused(array(vec![
        uint(1),
        array(vec![id16(1), uint(0)])
    ]))));
}

#[test]
fn the_decoder_checks_field_values_against_the_grammar() {
    // A scalar index is an unsigned integer.
    let negative = encode(&array(vec![
        uint(1),
        array(vec![id16(1), uint(-1), CborValue::Text("x".into())]),
    ]))
    .unwrap();
    assert!(decode_host_command(&negative).is_err());
    // A text id is exactly 16 bytes.
    let short_id = refused(array(vec![
        uint(1),
        array(vec![
            CborValue::Bytes(vec![1; 15]),
            uint(0),
            CborValue::Text("x".into()),
        ]),
    ]));
    assert!(
        matches!(
            short_id,
            CollabError::InvalidIdLength { .. } | CollabError::Structural(_)
        ),
        "{short_id:?}"
    );
    // A boundary mode is 0, 1, or 2.
    for mode in [3, 255] {
        let error = refused(array(vec![
            uint(3),
            array(vec![
                id16(1),
                uint(0),
                uint(2),
                CborValue::Text("k".into()),
                CborValue::Bool(true),
                uint(mode),
            ]),
        ]));
        assert!(is_structural(&error), "mode {mode}: {error:?}");
    }
    // A comment author is text or bytes; a number is refused.
    assert!(is_structural(&refused(array(vec![
        uint(5),
        array(vec![
            id16(1),
            uint(0),
            uint(1),
            CborValue::Text("body".into()),
            uint(7),
            CborValue::Null,
        ]),
    ]))));
    // A quoted context is text or null.
    assert!(is_structural(&refused(array(vec![
        uint(5),
        array(vec![
            id16(1),
            uint(0),
            uint(1),
            CborValue::Text("body".into()),
            CborValue::Text("author".into()),
            uint(1),
        ]),
    ]))));
}

#[test]
fn the_create_component_grammar_is_closed() {
    let fields = |names: &[&str]| {
        canonical_map(
            names
                .iter()
                .map(|name| (CborValue::Text((*name).into()), uint(1))),
        )
        .unwrap()
    };
    let definition = |hash: CborValue| {
        array(vec![
            CborValue::Text("com.example.card".into()),
            uint(1),
            hash,
        ])
    };
    let create = |definition: CborValue, initial: CborValue, references: CborValue| {
        array(vec![uint(6), array(vec![definition, initial, references])])
    };
    let good_hash = CborValue::Bytes(vec![7; 32]);
    let ok = create(definition(good_hash.clone()), fields(&["a"]), fields(&[]));
    assert!(decode_host_command(&encode(&ok).unwrap()).is_ok());

    // The definition hash is exactly 32 bytes and never null.
    for hash in [
        CborValue::Bytes(vec![7; 31]),
        CborValue::Bytes(vec![7; 33]),
        CborValue::Null,
        CborValue::Text("hash".into()),
    ] {
        assert!(decode_host_command(
            &encode(&create(definition(hash), fields(&[]), fields(&[]))).unwrap()
        )
        .is_err());
    }
    // The schema version is 1 to 4294967295.
    for version in [0, 4_294_967_296] {
        let bad = array(vec![
            CborValue::Text("com.example.card".into()),
            uint(version),
            good_hash.clone(),
        ]);
        assert!(
            decode_host_command(&encode(&create(bad, fields(&[]), fields(&[]))).unwrap()).is_err()
        );
    }
    // A field name is 1 to 64 bytes; the empty name and a 65 byte name are refused.
    for name in ["".to_owned(), "n".repeat(65)] {
        let bad = canonical_map([(CborValue::Text(name), uint(1))]).unwrap();
        assert!(decode_host_command(
            &encode(&create(definition(good_hash.clone()), bad, fields(&[]))).unwrap()
        )
        .is_err());
    }
    // The type id is 1 to 128 bytes.
    let long_type = array(vec![
        CborValue::Text("t".repeat(129)),
        uint(1),
        good_hash.clone(),
    ]);
    assert!(
        decode_host_command(&encode(&create(long_type, fields(&[]), fields(&[]))).unwrap())
            .is_err()
    );
    // A map key that is not text is refused.
    let numeric_key = canonical_map([(uint(1), uint(1))]).unwrap();
    assert!(decode_host_command(
        &encode(&create(
            definition(good_hash.clone()),
            numeric_key,
            fields(&[])
        ))
        .unwrap()
    )
    .is_err());
    // A reference is [scope-id, component-id].
    let bad_reference = canonical_map([(CborValue::Text("source".into()), uint(1))]).unwrap();
    assert!(decode_host_command(
        &encode(&create(definition(good_hash), fields(&[]), bad_reference)).unwrap()
    )
    .is_err());
}

#[test]
fn the_placement_commands_keep_the_placement_rules() {
    let attach = |before: CborValue, after: CborValue| {
        array(vec![
            uint(9),
            array(vec![id16(1), array(vec![uint(0)]), before, after]),
        ])
    };
    assert!(decode_host_command(
        &encode(&attach(array(vec![uint(0)]), array(vec![uint(1)]))).unwrap()
    )
    .is_ok());
    // The same block on both sides is refused, as it is in operation 128.
    assert!(decode_host_command(
        &encode(&attach(array(vec![uint(0)]), array(vec![uint(0)]))).unwrap()
    )
    .is_err());
    // A block reference is [0], [1], or [2, component-id]; [2] alone is refused.
    assert!(decode_host_command(
        &encode(&attach(array(vec![uint(2)]), array(vec![uint(1)]))).unwrap()
    )
    .is_err());
    // A target is [0] or [1, parent, slot]; [2] is refused.
    let bad_target = array(vec![
        uint(10),
        array(vec![
            id16(1),
            array(vec![uint(2)]),
            array(vec![uint(0)]),
            array(vec![uint(1)]),
        ]),
    ]);
    assert!(decode_host_command(&encode(&bad_target).unwrap()).is_err());
}

#[test]
fn a_transaction_is_a_non_empty_flat_batch_of_steps() {
    let step = insert_text_value();
    // One command and several commands are valid batches.
    for count in [1usize, 2, 5] {
        let batch = array(vec![uint(14), array(vec![step.clone(); count])]);
        match decode_host_command(&encode(&batch).unwrap()).unwrap() {
            HostCommand::Transaction(commands) => assert_eq!(commands.len(), count),
            other => panic!("expected a transaction, got {other:?}"),
        }
    }
    // The batch is not empty.
    assert!(is_structural(&refused(array(vec![
        uint(14),
        array(vec![])
    ]))));
    // A batch does not nest.
    let nested = array(vec![
        uint(14),
        array(vec![array(vec![uint(14), array(vec![step.clone()])])]),
    ]);
    assert!(is_structural(&refused(nested)));
    // The payload of a batch is the array of commands, not a bare command.
    assert!(is_structural(&refused(array(vec![uint(14), step.clone()]))));
    // A bad member refuses the whole batch.
    let bad_member = array(vec![
        uint(14),
        array(vec![step, array(vec![uint(99), array(vec![])])]),
    ]);
    assert!(is_structural(&refused(bad_member)));
}

#[test]
fn the_decoder_applies_the_change_limits_to_its_input() {
    // 1 MiB is the ceiling of the change profile: a text longer than that is a limit error.
    let big = array(vec![
        uint(1),
        array(vec![
            id16(1),
            uint(0),
            CborValue::Text("x".repeat(1024 * 1024 + 1)),
        ]),
    ]);
    let bytes = encode(&big).unwrap();
    assert!(matches!(
        decode_host_command(&bytes),
        Err(CollabError::LimitExceeded { .. })
    ));
}

#[test]
fn created_identities_encode_as_kind_id_pairs_in_creation_order() {
    let created = vec![
        CreatedIdentity::Component(component(1)),
        CreatedIdentity::Text(text(2)),
        CreatedIdentity::Text(text(3)),
        CreatedIdentity::Comment(collab_types::CommentId::from_bytes([4; 16])),
        CreatedIdentity::RootText(text(5)),
    ];
    let bytes = encode_created_identities(&created).unwrap();
    let expected = encode(&array(vec![
        array(vec![uint(0), id16(1)]),
        array(vec![uint(1), id16(2)]),
        array(vec![uint(1), id16(3)]),
        array(vec![uint(2), id16(4)]),
        array(vec![uint(3), id16(5)]),
    ]))
    .unwrap();
    assert_eq!(bytes, expected);
    assert_eq!(decode_created_identities(&bytes).unwrap(), created);

    // An empty list is a definite empty array, one byte.
    assert_eq!(encode_created_identities(&[]).unwrap(), vec![0x80]);
    assert_eq!(decode_created_identities(&[0x80]).unwrap(), Vec::new());
}

#[test]
fn the_created_identities_decoder_is_closed() {
    let decode = |value: CborValue| decode_created_identities(&encode(&value).unwrap());
    assert!(decode(array(vec![array(vec![uint(0), id16(1)])])).is_ok());
    // Kind 3 is the root text (ADR-0022 decision 2.3); kind 4 is unassigned.
    assert!(decode(array(vec![array(vec![uint(3), id16(1)])])).is_ok());
    assert!(decode(array(vec![array(vec![uint(4), id16(1)])])).is_err());
    // An identity is exactly 16 bytes.
    assert!(decode(array(vec![array(vec![
        uint(0),
        CborValue::Bytes(vec![1; 15])
    ])]))
    .is_err());
    // An entry is [kind, id], not a flat list.
    assert!(decode(array(vec![uint(0), id16(1)])).is_err());
    assert!(decode(array(vec![array(vec![uint(0), id16(1), uint(0)])])).is_err());
    // The list itself is an array.
    assert!(decode(array(vec![array(vec![uint(0), id16(1)])]).clone()).is_ok());
    assert!(decode(CborValue::Null).is_err());
    // Trailing bytes and an indefinite array.
    let mut trailing = encode_created_identities(&[]).unwrap();
    trailing.push(0);
    assert!(decode_created_identities(&trailing).is_err());
    assert!(decode_created_identities(&[0x9f, 0xff]).is_err());
}

#[test]
fn create_root_text_round_trips_as_tag_15() {
    // ADR-0022 decision 2.3: CreateRootText is the step command [15, []]. It names no identity
    // (the host chooses none) and carries no payload element.
    let bytes = encode_host_step(&Command::CreateRootText).unwrap();
    assert_eq!(bytes, vec![0x82, 0x0f, 0x80]);
    assert_eq!(
        decode_host_command(&bytes).unwrap(),
        HostCommand::Step(Command::CreateRootText)
    );
    assert_eq!(decode_host_step(&bytes).unwrap(), Command::CreateRootText);
    // It is a step like any other: a transaction holds it next to a text command.
    let batch = encode_host_transaction(&[
        Command::CreateRootText,
        Command::InsertText {
            text_id: text(1),
            scalar_index: 0,
            text: "x".into(),
        },
    ])
    .unwrap();
    assert_eq!(
        decode_host_command(&batch).unwrap(),
        HostCommand::Transaction(vec![
            Command::CreateRootText,
            Command::InsertText {
                text_id: text(1),
                scalar_index: 0,
                text: "x".into(),
            },
        ])
    );
    // The payload is the empty array and nothing else.
    for payload in [
        array(vec![uint(0)]),
        array(vec![id16(1)]),
        CborValue::Null,
        CborValue::Map(Vec::new()),
        uint(0),
    ] {
        let error = refused(array(vec![uint(15), payload.clone()]));
        assert!(is_structural(&error), "payload {payload:?}: {error:?}");
    }
    // The command is a two element array.
    assert!(is_structural(&refused(array(vec![uint(15)]))));
}

#[test]
fn created_identities_kind_3_round_trips_and_kind_4_is_refused() {
    let created = vec![CreatedIdentity::RootText(text(9))];
    let bytes = encode_created_identities(&created).unwrap();
    assert_eq!(
        bytes,
        encode(&array(vec![array(vec![uint(3), id16(9)])])).unwrap()
    );
    assert_eq!(decode_created_identities(&bytes).unwrap(), created);
    // A root text and an owned text carry the same 16 bytes under different kinds, and the kind
    // survives the round trip.
    let both = vec![
        CreatedIdentity::Text(text(9)),
        CreatedIdentity::RootText(text(9)),
    ];
    assert_eq!(
        decode_created_identities(&encode_created_identities(&both).unwrap()).unwrap(),
        both
    );
    let refused_kind = encode(&array(vec![array(vec![uint(4), id16(9)])])).unwrap();
    assert!(decode_created_identities(&refused_kind).is_err());
}

#[test]
fn wave_b_item1_created_identities_above_16384_round_trip_cleanly() {
    // 8,250 paragraphs produce 16,500 created identities (> DecodeLimits::change 16,384 cap).
    let mut created = Vec::with_capacity(16_500);
    for i in 0u32..8_250 {
        let mut comp_bytes = [0u8; 16];
        comp_bytes[0] = 0x10;
        comp_bytes[12..16].copy_from_slice(&i.to_be_bytes());
        let mut text_bytes = [0u8; 16];
        text_bytes[0] = 0x20;
        text_bytes[12..16].copy_from_slice(&i.to_be_bytes());
        created.push(CreatedIdentity::Component(ComponentId::from_bytes(
            comp_bytes,
        )));
        created.push(CreatedIdentity::Text(TextId::from_bytes(text_bytes)));
    }
    let bytes = encode_created_identities(&created).unwrap();
    let decoded = decode_created_identities(&bytes).unwrap();
    assert_eq!(decoded.len(), 16_500);
    assert_eq!(decoded, created);
}

#[test]
fn insert_inline_round_trips_as_tag_16_with_the_position_fields_of_insert_text() {
    // ADR-0024 decision 1: `[16, [text-id, scalar-index, inline-kind, value]]`, the payload of
    // InsertText with the text replaced by the kind and the value.
    let command = Command::InsertInline {
        text_id: text(1),
        scalar_index: 3,
        kind: InlineKind::Date,
        value: CanonicalValue::Map(vec![(
            CanonicalValue::Text("value".into()),
            CanonicalValue::Text("2026-11-13".into()),
        )]),
    };
    let bytes = encode_host_step(&command).unwrap();
    let expected = encode(&array(vec![
        uint(16),
        array(vec![
            id16(1),
            uint(3),
            CborValue::Text("core.date".into()),
            CborValue::Map(vec![(
                CborValue::Text("value".into()),
                CborValue::Text("2026-11-13".into()),
            )]),
        ]),
    ]))
    .unwrap();
    assert_eq!(bytes, expected);
    assert_eq!(
        decode_host_command(&bytes).unwrap(),
        HostCommand::Step(command.clone())
    );
    assert_eq!(decode_host_step(&bytes).unwrap(), command);
    // Every kind round trips.
    for (kind, value) in [
        (InlineKind::Mention, mention_value("u1", None)),
        (InlineKind::Mention, mention_value("u1", Some(""))),
        (
            InlineKind::InlineEquation,
            CanonicalValue::Map(vec![(
                CanonicalValue::Text("tex".into()),
                CanonicalValue::Text("".into()),
            )]),
        ),
        (
            InlineKind::FootnoteReference,
            CanonicalValue::Map(vec![(
                CanonicalValue::Text("identifier".into()),
                CanonicalValue::Text("fn-1".into()),
            )]),
        ),
    ] {
        let command = Command::InsertInline {
            text_id: text(2),
            scalar_index: 0,
            kind,
            value,
        };
        assert_eq!(
            decode_host_step(&encode_host_step(&command).unwrap()).unwrap(),
            command
        );
    }
    // It is a step like any other: a transaction holds it next to a text command.
    let batch = vec![
        Command::InsertText {
            text_id: text(1),
            scalar_index: 0,
            text: "ab".into(),
        },
        command,
    ];
    let bytes = encode_host_transaction(&batch).unwrap();
    assert_eq!(
        decode_host_command(&bytes).unwrap(),
        HostCommand::Transaction(batch)
    );
}

#[test]
fn the_insert_inline_grammar_is_closed_and_its_catalog_failures_have_one_class() {
    let valid_value = || {
        CborValue::Map(vec![(
            CborValue::Text("ref".into()),
            CborValue::Text("u1".into()),
        )])
    };
    let step = |payload: Vec<CborValue>| array(vec![uint(16), array(payload)]);
    let base = || {
        vec![
            id16(1),
            uint(0),
            CborValue::Text("core.mention".into()),
            valid_value(),
        ]
    };
    assert!(decode_host_command(&encode(&step(base())).unwrap()).is_ok());
    // The arity and the shapes of the grammar are structural failures.
    let mut short = base();
    short.pop();
    assert!(is_structural(&refused(step(short))));
    let mut long = base();
    long.push(uint(0));
    assert!(is_structural(&refused(step(long))));
    assert!(is_structural(&refused(array(vec![uint(16)]))));
    assert!(is_structural(&refused(array(vec![
        uint(16),
        CborValue::Null
    ]))));
    let mut short_id = base();
    short_id[0] = CborValue::Bytes(vec![1; 15]);
    assert!(matches!(
        refused(step(short_id)),
        CollabError::InvalidIdLength { .. }
    ));
    let mut negative_index = base();
    negative_index[1] = uint(-1);
    assert!(is_structural(&refused(step(negative_index))));
    let mut kind_not_text = base();
    kind_not_text[2] = uint(0);
    assert!(is_structural(&refused(step(kind_not_text))));
    // An unknown kind and an invalid value are refused with the class of the text catalogs, as an
    // invalid mark is.
    for kind in ["core.link", "mention", "", "core.Mention", "core.mention "] {
        let mut payload = base();
        payload[2] = CborValue::Text(kind.into());
        assert_eq!(
            refused(step(payload)),
            CollabError::InvalidRange,
            "kind {kind:?}"
        );
    }
    for value in [
        CborValue::Map(Vec::new()),
        CborValue::Null,
        uint(1),
        CborValue::Text("u1".into()),
        CborValue::Map(vec![(
            CborValue::Text("ref".into()),
            CborValue::Text(String::new()),
        )]),
        CborValue::Map(vec![
            (CborValue::Text("ref".into()), CborValue::Text("u1".into())),
            (CborValue::Text("x".into()), CborValue::Null),
        ]),
    ] {
        let mut payload = base();
        payload[3] = value.clone();
        assert_eq!(
            refused(step(payload)),
            CollabError::InvalidRange,
            "value {value:?}"
        );
    }
    // The encoder refuses nothing that the decoder admits, and an anchored command stays refused.
    assert!(encode_host_step(&Command::InsertInline {
        text_id: text(1),
        scalar_index: 0,
        kind: InlineKind::Mention,
        value: mention_value("u1", None),
    })
    .is_ok());
}

#[test]
fn comment_reply_and_status_steps_round_trip_as_tags_17_and_18() {
    // RM4.8 (ADR-0024 rules K2 and K3): `[17, [comment-id, body, author]]` and
    // `[18, [comment-id, comment-status]]`, the status as 0 (Open) or 1 (Resolved).
    let comment_id = CommentId::from_bytes([7; 16]);
    let reply = Command::AppendComment {
        comment_id,
        body: "reply".into(),
        author: MetadataValue::Text("ana".into()),
    };
    let status = Command::SetCommentStatus {
        comment_id,
        status: CommentStatus::Resolved,
    };
    let reply_bytes = encode_host_step(&reply).unwrap();
    assert_eq!(
        reply_bytes,
        encode(&array(vec![
            uint(17),
            array(vec![
                id16(7),
                CborValue::Text("reply".into()),
                CborValue::Text("ana".into()),
            ]),
        ]))
        .unwrap()
    );
    let status_bytes = encode_host_step(&status).unwrap();
    assert_eq!(
        status_bytes,
        encode(&array(vec![uint(18), array(vec![id16(7), uint(1)])])).unwrap()
    );
    for (tag, command, bytes) in [(17, reply, reply_bytes), (18, status, status_bytes)] {
        let value = decode_canonical(&bytes).unwrap();
        let CborValue::Array(items) = &value else {
            panic!("a host command is an array")
        };
        assert_eq!(items[0], CborValue::Int(tag), "tag {tag}");
        assert_eq!(
            decode_host_command(&bytes).unwrap(),
            HostCommand::Step(command.clone())
        );
        assert_eq!(decode_host_step(&bytes).unwrap(), command);
    }
}

#[test]
fn comment_reply_and_status_steps_refuse_malformed_payloads() {
    let author = || CborValue::Text("ana".into());
    // Tag 17 takes exactly [comment-id, body, author].
    assert!(decode_host_command(
        &encode(&array(vec![uint(17), array(vec![id16(7), author()])])).unwrap()
    )
    .is_err());
    // A reply is non-empty: an empty body has the class of an empty initial message.
    assert_eq!(
        refused(array(vec![
            uint(17),
            array(vec![id16(7), CborValue::Text(String::new()), author()]),
        ])),
        CollabError::InvalidRange
    );
    // A comment id is exactly 16 bytes.
    assert!(decode_host_command(
        &encode(&array(vec![
            uint(17),
            array(vec![
                CborValue::Bytes(vec![7; 15]),
                CborValue::Text("reply".into()),
                author(),
            ]),
        ]))
        .unwrap()
    )
    .is_err());
    // Tag 18 takes exactly [comment-id, comment-status].
    assert!(
        decode_host_command(&encode(&array(vec![uint(18), array(vec![id16(7)])])).unwrap())
            .is_err()
    );
    // A status is 0 or 1 and an integer.
    assert!(decode_host_command(
        &encode(&array(vec![uint(18), array(vec![id16(7), uint(2)])])).unwrap()
    )
    .is_err());
    assert!(decode_host_command(
        &encode(&array(vec![
            uint(18),
            array(vec![id16(7), CborValue::Text("resolved".into())]),
        ]))
        .unwrap()
    )
    .is_err());
}

#[test]
fn conditional_transaction_tag_20_and_all_8_host_preconditions_round_trip_and_validate() {
    use collab_history::{
        decode_host_precondition, encode_host_conditional_transaction, encode_host_precondition,
        HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG, MAX_HOST_PRECONDITIONS,
    };
    use collab_types::{
        ChangeId, ComponentLifecycleKind, KernelStateHash, TransactionPrecondition,
    };
    use std::collections::BTreeSet;

    assert_eq!(HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG, 20);
    let preconditions = vec![
        TransactionPrecondition::FrontierEquals(BTreeSet::from([
            ChangeId::from_bytes([0x11; 32]),
            ChangeId::from_bytes([0x22; 32]),
        ])),
        TransactionPrecondition::StateHashEquals(KernelStateHash::from_bytes([0x33; 32])),
        TransactionPrecondition::TextEquals {
            text_id: text(4),
            expected: "hello".into(),
        },
        TransactionPrecondition::TextHashEquals {
            text_id: text(5),
            expected_sha256: [0x55; 32],
        },
        TransactionPrecondition::ComponentLifecycleKind {
            component_id: component(6),
            expected: ComponentLifecycleKind::Attached,
        },
        TransactionPrecondition::FieldValueEquals {
            component_id: component(7),
            field: "title".into(),
            key: Some("en".into()),
            expected: MarkValue::Set(CanonicalValue::Text("Doc".into())),
        },
        TransactionPrecondition::SlotChildrenEquals {
            target: PlacementTarget::ScopeRoot,
            expected_children: vec![component(8), component(9)],
        },
        TransactionPrecondition::SubtreeHashEquals {
            component_id: component(10),
            include_texts: true,
            include_comments: false,
            max_depth: Some(2),
            expected_subtree_sha256: [0xaa; 32],
        },
    ];
    for p in &preconditions {
        let encoded = encode_host_precondition(p).unwrap();
        let decoded = decode_host_precondition(&encoded).unwrap();
        assert_eq!(&decoded, p);
    }

    let commands = vec![Command::InsertText {
        text_id: text(1),
        scalar_index: 0,
        text: "ok".into(),
    }];
    let encoded_cmd = encode_host_conditional_transaction(&preconditions, &commands).unwrap();
    let decoded = decode_host_command(&encoded_cmd).unwrap();
    assert_eq!(
        decoded,
        HostCommand::ConditionalTransaction {
            preconditions: preconditions.clone(),
            commands: commands.clone(),
        }
    );
    assert_eq!(decoded.step_commands(), commands.as_slice());
    assert_eq!(decoded.preconditions(), preconditions.as_slice());
    assert!(
        decode_host_step(&encoded_cmd).is_err(),
        "decode_host_step must reject tag 20 conditional transactions"
    );

    // Reject empty preconditions, >64 preconditions, empty commands, and nested tag 14/20.
    let empty_pre = encode(&array(vec![
        uint(20),
        array(vec![
            array(vec![]),
            array(vec![decode_canonical(
                &encode_host_step(&commands[0]).unwrap(),
            )
            .unwrap()]),
        ]),
    ]))
    .unwrap();
    assert!(decode_host_command(&empty_pre).is_err());

    let too_many_pre =
        vec![
            TransactionPrecondition::StateHashEquals(KernelStateHash::from_bytes([1; 32]));
            MAX_HOST_PRECONDITIONS + 1
        ];
    assert!(encode_host_conditional_transaction(&too_many_pre, &commands).is_err());

    let empty_cmds = encode(&array(vec![
        uint(20),
        array(vec![
            array(vec![decode_canonical(
                &encode_host_precondition(&preconditions[1]).unwrap(),
            )
            .unwrap()]),
            array(vec![]),
        ]),
    ]))
    .unwrap();
    assert!(decode_host_command(&empty_cmds).is_err());

    let nested_tx = encode(&array(vec![
        uint(20),
        array(vec![
            array(vec![decode_canonical(
                &encode_host_precondition(&preconditions[1]).unwrap(),
            )
            .unwrap()]),
            array(vec![decode_canonical(
                &encode_host_transaction(&commands).unwrap(),
            )
            .unwrap()]),
        ]),
    ]))
    .unwrap();
    assert!(decode_host_command(&nested_tx).is_err());

    let nested_cond = encode(&array(vec![
        uint(20),
        array(vec![
            array(vec![decode_canonical(
                &encode_host_precondition(&preconditions[1]).unwrap(),
            )
            .unwrap()]),
            array(vec![decode_canonical(&encoded_cmd).unwrap()]),
        ]),
    ]))
    .unwrap();
    assert!(decode_host_command(&nested_cond).is_err());
}

#[test]
fn wave3_read_queries_10_to_13_and_views_round_trip_and_reject_invalid() {
    use collab_history::{
        decode_budget_report_view, decode_document_view, decode_placement_diagnostics_view,
        decode_read_batch_view, decode_read_query, decode_subtree_view, encode_budget_report_view,
        encode_document_view, encode_placement_diagnostics_view, encode_read_batch_view,
        encode_read_query, encode_subtree_view, BudgetDimensionView, BudgetReportView, BudgetTier,
        DocumentView, PlacementDiagnosticView, PlacementDiagnosticsView, ReadBatchView, ReadQuery,
        SubtreeView, MAX_READ_BATCH_QUERIES, READ_QUERY_TAGS,
    };
    use collab_types::{ActorId, OperationId, PlacementConflictReason};

    assert_eq!(
        READ_QUERY_TAGS,
        [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
    );

    let queries = vec![
        ReadQuery::SubtreeRead {
            component_id: component(1),
            include_texts: true,
            include_comments: true,
            max_depth: Some(3),
        },
        ReadQuery::SubtreeRead {
            component_id: component(2),
            include_texts: false,
            include_comments: false,
            max_depth: None,
        },
        ReadQuery::DocumentRead {
            include_texts: true,
            include_comments: false,
            include_detached: true,
            include_registry: true,
        },
        ReadQuery::PlacementDiagnostics,
        ReadQuery::AnchorAt {
            text_id: text(4),
            scalar_index: 0,
            association: collab_types::AnchorAssociation::AfterConcurrent,
        },
        ReadQuery::ResolveAnchor(collab_types::TextAnchor {
            text_id: text(4),
            left: collab_types::AtomRef::Start,
            right: collab_types::AtomRef::End,
            association: collab_types::AnchorAssociation::AfterConcurrent,
        }),
    ];
    for q in &queries {
        let bytes = encode_read_query(q).unwrap();
        assert_eq!(&decode_read_query(&bytes).unwrap(), q);
    }

    let batch = ReadQuery::ReadBatch {
        queries: queries.clone(),
    };
    let batch_bytes = encode_read_query(&batch).unwrap();
    assert_eq!(decode_read_query(&batch_bytes).unwrap(), batch);

    // Reject empty ReadBatch, >256 ReadBatch, and nested tag 12 ReadBatch.
    assert!(encode_read_query(&ReadQuery::ReadBatch { queries: vec![] }).is_err());
    let raw_empty_batch = encode(&array(vec![uint(12), array(vec![])])).unwrap();
    assert!(decode_read_query(&raw_empty_batch).is_err());

    let too_many = ReadQuery::ReadBatch {
        queries: vec![ReadQuery::PlacementDiagnostics; MAX_READ_BATCH_QUERIES + 1],
    };
    assert!(encode_read_query(&too_many).is_err());

    let nested = ReadQuery::ReadBatch {
        queries: vec![ReadQuery::ReadBatch {
            queries: vec![ReadQuery::PlacementDiagnostics],
        }],
    };
    assert!(encode_read_query(&nested).is_err());
    let raw_nested = encode(&array(vec![
        uint(12),
        array(vec![decode_canonical(&batch_bytes).unwrap()]),
    ]))
    .unwrap();
    assert!(decode_read_query(&raw_nested).is_err());

    // Views round-trip.
    let subtree = SubtreeView {
        root: component(1),
        components: vec![],
        texts: vec![],
        comments: vec![],
    };
    assert_eq!(
        decode_subtree_view(&encode_subtree_view(&subtree).unwrap()).unwrap(),
        subtree
    );

    let doc_view = DocumentView {
        root_children: vec![component(1)],
        root_texts: vec![text(2)],
        components: vec![],
        texts: vec![],
        comments: vec![],
        registry: Some(vec![]),
    };
    assert_eq!(
        decode_document_view(&encode_document_view(&doc_view).unwrap()).unwrap(),
        doc_view
    );

    let batch_view = ReadBatchView(vec![vec![1, 2, 3], vec![4, 5]]);
    assert_eq!(
        decode_read_batch_view(&encode_read_batch_view(&batch_view).unwrap()).unwrap(),
        batch_view
    );

    let diag_view = PlacementDiagnosticsView(vec![PlacementDiagnosticView {
        operation_id: OperationId::new(ActorId::from_bytes([1; 16]), 2, 0).unwrap(),
        component_id: component(9),
        reason: PlacementConflictReason::DuplicateSiblingKey,
        target: Some(PlacementTarget::ScopeRoot),
    }]);
    assert_eq!(
        decode_placement_diagnostics_view(&encode_placement_diagnostics_view(&diag_view).unwrap())
            .unwrap(),
        diag_view
    );

    let budget = BudgetReportView {
        version: 1,
        highest_tier: BudgetTier::SoftWarning70,
        dimensions: vec![BudgetDimensionView {
            name: "snapshot_bytes".into(),
            used: 700,
            hard_limit: 1000,
            reserve_limit: 900,
            tier: BudgetTier::SoftWarning70,
        }],
    };
    let budget_bytes = encode_budget_report_view(&budget).unwrap();
    assert_eq!(decode_budget_report_view(&budget_bytes).unwrap(), budget);
    // Reject empty dimensions and wrong version.
    assert!(encode_budget_report_view(&BudgetReportView {
        version: 1,
        highest_tier: BudgetTier::Ok,
        dimensions: vec![],
    })
    .is_err());
    let wrong_ver = encode(&array(vec![uint(2), uint(0), array(vec![])])).unwrap();
    assert!(decode_budget_report_view(&wrong_ver).is_err());
}
