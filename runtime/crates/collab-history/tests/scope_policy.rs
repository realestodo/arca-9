//! Wave 1 (ADR-0027): strict canonical wire encoding/decoding for operation 132
//! (`Operation::ScopePolicySet`), host command tag 19 (`Command::SetScopePolicy`),
//! read query tag 9 (`ReadQuery::ScopePolicy`), and `scope-policy-view` (`scope-policy-state / null`).

use std::collections::{BTreeMap, BTreeSet};

use collab_codec::{canonical_map, decode_canonical, encode, CborValue};
use collab_history::{
    decode_host_command, decode_read_query, decode_scope_policy_view,
    decode_successor_reapply_plan, encode_host_command, encode_read_query,
    encode_scope_policy_view, scope_policy_v1_from_cbor, scope_policy_v1_to_cbor, ChangeBody,
    ChangeBodyInit, ChangeRecord, HostCommand, ReadQuery,
};
use collab_types::{
    ActorId, CanonicalValue, ChangeMetadata, CollabError, Command, DefinitionKey, DocumentId,
    Operation, OperationId, ProtectedAction, ProtectedDefinitionRule, ScopeId, ScopePolicyEntry,
    ScopePolicyState, ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry, ScopeRootPolicy,
    TextPolicyOverride, TransactionId, CHANGE_BODY_OPERATION_TAGS,
};

fn def(type_id: &str) -> DefinitionKey {
    DefinitionKey {
        type_id: type_id.into(),
        schema_version: 1,
    }
}

fn full_policy() -> ScopePolicyV1 {
    ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![def("com.irrumpe.section")],
            allowed_capabilities: vec!["com.irrumpe.section-root".into()],
            max: Some(16),
            leading: Some(ScopeRootLeading {
                max: 2,
                entries: vec![
                    ScopeRootLeadingEntry {
                        definition: def("core.heading"),
                        field_equals: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                        empty_texts: BTreeSet::new(),
                    },
                    ScopeRootLeadingEntry {
                        definition: def("core.paragraph"),
                        field_equals: BTreeMap::new(),
                        empty_texts: BTreeSet::from(["content".into()]),
                    },
                ],
            }),
        }),
        protected_definitions: vec![
            ProtectedDefinitionRule {
                definition: def("com.irrumpe.section"),
                // Deliberately exercises all lifecycle actions to verify wire encoding sorts by
                // wire string ("attach" < "create" < "detach" < "move" < "restore" < "tombstone")
                // rather than Rust enum declaration order.
                protected_actions: BTreeSet::from([
                    ProtectedAction::Create,
                    ProtectedAction::Attach,
                    ProtectedAction::Move,
                    ProtectedAction::Detach,
                    ProtectedAction::Tombstone,
                    ProtectedAction::Restore,
                ]),
                protected_fields: BTreeSet::from(["title".into(), "section_key".into()]),
            },
            ProtectedDefinitionRule {
                definition: def("com.irrumpe.meta"),
                protected_actions: BTreeSet::from([ProtectedAction::SetField]),
                protected_fields: BTreeSet::new(),
            },
        ],
        text_policy_overrides: vec![TextPolicyOverride {
            definition: def("core.paragraph"),
            field: "content".into(),
            allowed_marks: Some(BTreeSet::from(["core.italic".into(), "core.bold".into()])),
            allowed_inlines: Some(BTreeSet::from(["core.date".into(), "core.mention".into()])),
        }],
    }
}

fn wrap_op_132(payload: CborValue) -> Vec<u8> {
    encode(&CborValue::Array(vec![
        CborValue::Int(2),
        CborValue::Bytes(vec![1; 16]),
        CborValue::Bytes(vec![2; 16]),
        CborValue::Bytes(vec![3; 16]),
        CborValue::Int(1),
        CborValue::Array(Vec::new()),
        CborValue::Bytes(vec![8; 16]),
        CborValue::Map(Vec::new()),
        CborValue::Array(vec![CborValue::Array(vec![CborValue::Int(132), payload])]),
    ]))
    .unwrap()
}

fn cbor_map(entries: Vec<(&str, CborValue)>) -> CborValue {
    canonical_map(
        entries
            .into_iter()
            .map(|(k, v)| (CborValue::Text(k.into()), v)),
    )
    .unwrap()
}

fn def_cbor(type_id: &str, version: u32) -> CborValue {
    cbor_map(vec![
        ("type_id", CborValue::Text(type_id.into())),
        ("schema_version", CborValue::Int(i128::from(version))),
    ])
}

#[test]
fn operation_132_round_trips_canonically_and_sorts_protected_actions_by_wire_string() {
    assert!(CHANGE_BODY_OPERATION_TAGS.contains(&132));
    let policy = full_policy();
    let expected = policy.clone().normalized().unwrap();

    // Un-normalized `protected_definitions` (section before meta) is strictly refused by ChangeBody::new.
    assert!(ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::from_bytes([1; 16]),
        scope_id: ScopeId::from_bytes([2; 16]),
        actor_id: ActorId::from_bytes([3; 16]),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::from_bytes([4; 16]),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::ScopePolicySet(policy)],
    })
    .is_err());

    let body = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::from_bytes([1; 16]),
        scope_id: ScopeId::from_bytes([2; 16]),
        actor_id: ActorId::from_bytes([3; 16]),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::from_bytes([4; 16]),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::ScopePolicySet(expected.clone())],
    })
    .unwrap();
    let bytes = body.canonical_bytes().unwrap();
    let decoded = ChangeRecord::decode(&bytes).unwrap();
    assert_eq!(
        decoded.body().operations(),
        &[Operation::ScopePolicySet(expected.clone())]
    );

    // Verify wire representation sorts protected_actions alphabetically by wire string
    // ("attach" < "create" < "detach" < "move" < "restore" < "tombstone") and omits empty
    // optional fields such as empty protected_fields.
    let encoded_policy = scope_policy_v1_to_cbor(&expected).unwrap();
    let CborValue::Map(top) = &encoded_policy else {
        panic!("policy must encode as CBOR map");
    };
    let protected = top
        .iter()
        .find(|(k, _)| k == &CborValue::Text("protected_definitions".into()))
        .unwrap()
        .1
        .clone();
    let CborValue::Array(rules) = protected else {
        panic!("protected_definitions must be an array");
    };
    // Sorted by definition key: com.irrumpe.meta < com.irrumpe.section
    let CborValue::Map(meta_rule) = &rules[0] else {
        panic!("rule must be map");
    };
    assert!(
        meta_rule
            .iter()
            .all(|(k, _)| k != &CborValue::Text("protected_fields".into())),
        "empty protected_fields must be omitted"
    );
    let CborValue::Map(section_rule) = &rules[1] else {
        panic!("rule must be map");
    };
    let actions = section_rule
        .iter()
        .find(|(k, _)| k == &CborValue::Text("protected_actions".into()))
        .unwrap()
        .1
        .clone();
    assert_eq!(
        actions,
        CborValue::Array(vec![
            CborValue::Text("attach".into()),
            CborValue::Text("create".into()),
            CborValue::Text("detach".into()),
            CborValue::Text("move".into()),
            CborValue::Text("restore".into()),
            CborValue::Text("tombstone".into()),
        ])
    );

    // Re-encoding decoded value is byte-identical.
    let round_tripped = scope_policy_v1_from_cbor(encoded_policy).unwrap();
    assert_eq!(round_tripped, expected);
    assert_eq!(
        encode(&scope_policy_v1_to_cbor(&round_tripped).unwrap()).unwrap(),
        encode(&scope_policy_v1_to_cbor(&expected).unwrap()).unwrap()
    );
}

#[test]
fn operation_132_rejects_empty_unknown_unsorted_duplicate_and_out_of_bound_shapes() {
    let valid_scope_root = cbor_map(vec![(
        "allowed_definitions",
        CborValue::Array(vec![def_cbor("com.irrumpe.section", 1)]),
    )]);

    let invalid_policies: Vec<(&str, CborValue)> = vec![
        ("empty top-level map", cbor_map(vec![])),
        (
            "unknown top-level key",
            cbor_map(vec![
                ("scope_root", valid_scope_root.clone()),
                ("extra", CborValue::Bool(true)),
            ]),
        ),
        (
            "scope_root missing required allowed_definitions",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![("max", CborValue::Int(4))]),
            )]),
        ),
        (
            "empty omitted-when-empty allowed_capabilities",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![
                    (
                        "allowed_definitions",
                        CborValue::Array(vec![def_cbor("com.irrumpe.section", 1)]),
                    ),
                    ("allowed_capabilities", CborValue::Array(vec![])),
                ]),
            )]),
        ),
        (
            "unsorted allowed_definitions",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![(
                    "allowed_definitions",
                    CborValue::Array(vec![
                        def_cbor("com.irrumpe.z", 1),
                        def_cbor("com.irrumpe.a", 1),
                    ]),
                )]),
            )]),
        ),
        (
            "duplicate allowed_definitions",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![(
                    "allowed_definitions",
                    CborValue::Array(vec![
                        def_cbor("com.irrumpe.a", 1),
                        def_cbor("com.irrumpe.a", 1),
                    ]),
                )]),
            )]),
        ),
        (
            "scope_root max exceeds 65536",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![
                    (
                        "allowed_definitions",
                        CborValue::Array(vec![def_cbor("com.irrumpe.section", 1)]),
                    ),
                    ("max", CborValue::Int(65_537)),
                ]),
            )]),
        ),
        (
            "leading max zero",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![
                    (
                        "allowed_definitions",
                        CborValue::Array(vec![def_cbor("com.irrumpe.section", 1)]),
                    ),
                    (
                        "leading",
                        cbor_map(vec![
                            ("max", CborValue::Int(0)),
                            (
                                "entries",
                                CborValue::Array(vec![cbor_map(vec![(
                                    "definition",
                                    def_cbor("core.heading", 1),
                                )])]),
                            ),
                        ]),
                    ),
                ]),
            )]),
        ),
        (
            "leading empty entries",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![
                    (
                        "allowed_definitions",
                        CborValue::Array(vec![def_cbor("com.irrumpe.section", 1)]),
                    ),
                    (
                        "leading",
                        cbor_map(vec![
                            ("max", CborValue::Int(1)),
                            ("entries", CborValue::Array(vec![])),
                        ]),
                    ),
                ]),
            )]),
        ),
        (
            "leading empty field_equals must be omitted",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![
                    (
                        "allowed_definitions",
                        CborValue::Array(vec![def_cbor("com.irrumpe.section", 1)]),
                    ),
                    (
                        "leading",
                        cbor_map(vec![
                            ("max", CborValue::Int(1)),
                            (
                                "entries",
                                CborValue::Array(vec![cbor_map(vec![
                                    ("definition", def_cbor("core.heading", 1)),
                                    ("field_equals", cbor_map(vec![])),
                                ])]),
                            ),
                        ]),
                    ),
                ]),
            )]),
        ),
        (
            "leading empty empty_texts must be omitted",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![
                    (
                        "allowed_definitions",
                        CborValue::Array(vec![def_cbor("com.irrumpe.section", 1)]),
                    ),
                    (
                        "leading",
                        cbor_map(vec![
                            ("max", CborValue::Int(1)),
                            (
                                "entries",
                                CborValue::Array(vec![cbor_map(vec![
                                    ("definition", def_cbor("core.paragraph", 1)),
                                    ("empty_texts", CborValue::Array(vec![])),
                                ])]),
                            ),
                        ]),
                    ),
                ]),
            )]),
        ),
        (
            "empty protected_definitions must be omitted",
            cbor_map(vec![
                ("scope_root", valid_scope_root.clone()),
                ("protected_definitions", CborValue::Array(vec![])),
            ]),
        ),
        (
            "protected_actions in enum order (create before attach) instead of alphabetical",
            cbor_map(vec![(
                "protected_definitions",
                CborValue::Array(vec![cbor_map(vec![
                    ("definition", def_cbor("com.irrumpe.section", 1)),
                    (
                        "protected_actions",
                        CborValue::Array(vec![
                            CborValue::Text("create".into()),
                            CborValue::Text("attach".into()),
                        ]),
                    ),
                ])]),
            )]),
        ),
        (
            "protected_fields empty must be omitted",
            cbor_map(vec![(
                "protected_definitions",
                CborValue::Array(vec![cbor_map(vec![
                    ("definition", def_cbor("com.irrumpe.section", 1)),
                    (
                        "protected_actions",
                        CborValue::Array(vec![CborValue::Text("create".into())]),
                    ),
                    ("protected_fields", CborValue::Array(vec![])),
                ])]),
            )]),
        ),
        (
            "empty text_policy_overrides must be omitted",
            cbor_map(vec![
                ("scope_root", valid_scope_root),
                ("text_policy_overrides", CborValue::Array(vec![])),
            ]),
        ),
        (
            "text_policy_override missing both allowed_marks and allowed_inlines",
            cbor_map(vec![(
                "text_policy_overrides",
                CborValue::Array(vec![cbor_map(vec![
                    ("definition", def_cbor("core.paragraph", 1)),
                    ("field", CborValue::Text("content".into())),
                ])]),
            )]),
        ),
        (
            "text_policy_override suggestion mark rejected",
            cbor_map(vec![(
                "text_policy_overrides",
                CborValue::Array(vec![cbor_map(vec![
                    ("definition", def_cbor("core.paragraph", 1)),
                    ("field", CborValue::Text("content".into())),
                    (
                        "allowed_marks",
                        CborValue::Array(vec![CborValue::Text(
                            "core.suggestion:0123456789abcdef0123456789abcdef".into(),
                        )]),
                    ),
                ])]),
            )]),
        ),
        (
            "invalid capability_id regex",
            cbor_map(vec![(
                "scope_root",
                cbor_map(vec![
                    ("allowed_definitions", CborValue::Array(vec![])),
                    (
                        "allowed_capabilities",
                        CborValue::Array(vec![CborValue::Text("not_a_dotted_cap".into())]),
                    ),
                ]),
            )]),
        ),
    ];

    for (label, bad_policy) in invalid_policies {
        let bytes = wrap_op_132(bad_policy);
        assert!(
            ChangeBody::decode_canonical(&bytes).is_err(),
            "op 132 must reject {label}"
        );
    }
}

#[test]
fn host_command_19_round_trips_and_reapply_plan_rejects_tag_19() {
    let policy = full_policy();
    let normalized = policy.clone().normalized().unwrap();
    let cmd = HostCommand::Step(Command::SetScopePolicy(policy));
    let bytes = encode_host_command(&cmd).unwrap();
    let wire = decode_canonical(&bytes).unwrap();
    assert_eq!(
        wire,
        CborValue::Array(vec![
            CborValue::Int(19),
            CborValue::Array(vec![scope_policy_v1_to_cbor(&normalized).unwrap()]),
        ])
    );
    assert_eq!(
        decode_host_command(&bytes).unwrap(),
        HostCommand::Step(Command::SetScopePolicy(normalized.clone()))
    );

    // Wrong arity for tag 19 must be refused.
    let bad_arity = encode(&CborValue::Array(vec![
        CborValue::Int(19),
        CborValue::Array(vec![]),
    ]))
    .unwrap();
    assert!(decode_host_command(&bad_arity).is_err());

    // Successor reapply plans explicitly exclude tag 19 (ADR-0027 §5).
    let plan_with_tag_19 = encode(&CborValue::Array(vec![
        CborValue::Int(1),
        CborValue::Bytes(vec![1; 16]),
        CborValue::Bytes(vec![2; 16]),
        CborValue::Bytes(vec![3; 16]),
        CborValue::Bytes(vec![4; 16]),
        CborValue::Bytes(vec![5; 32]),
        CborValue::Array(vec![CborValue::Array(vec![
            CborValue::Int(19),
            CborValue::Array(vec![scope_policy_v1_to_cbor(&normalized).unwrap()]),
        ])]),
        CborValue::Array(vec![]),
    ]))
    .unwrap();
    assert!(
        decode_successor_reapply_plan(&plan_with_tag_19).is_err(),
        "successor-reapply-plan must reject step tag 19"
    );
}

#[test]
fn read_query_9_and_scope_policy_view_round_trip_and_reject_invalid_states() {
    let query_bytes = encode_read_query(&ReadQuery::ScopePolicy).unwrap();
    assert_eq!(query_bytes, vec![0x81, 0x09]);
    assert_eq!(
        decode_read_query(&query_bytes).unwrap(),
        ReadQuery::ScopePolicy
    );

    // Extra arg on [9, 0] is rejected.
    let bad_query = encode(&CborValue::Array(vec![
        CborValue::Int(9),
        CborValue::Int(0),
    ]))
    .unwrap();
    assert!(decode_read_query(&bad_query).is_err());

    // Absent policy view encodes as CBOR null (0xf6).
    let null_bytes = encode_scope_policy_view(None).unwrap();
    assert_eq!(null_bytes, vec![0xf6]);
    assert_eq!(decode_scope_policy_view(&null_bytes).unwrap(), None);

    // Present policy view with two concurrent entries sorted ascending by OperationId.
    let op_a = OperationId::new(ActorId::from_bytes([1; 16]), 1, 0).unwrap();
    let op_b = OperationId::new(ActorId::from_bytes([2; 16]), 1, 0).unwrap();
    let policy_a = ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![def("com.irrumpe.section")],
            allowed_capabilities: Vec::new(),
            max: Some(8),
            leading: None,
        }),
        protected_definitions: Vec::new(),
        text_policy_overrides: Vec::new(),
    };
    let policy_b = ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![def("core.paragraph")],
            allowed_capabilities: Vec::new(),
            max: None,
            leading: None,
        }),
        protected_definitions: Vec::new(),
        text_policy_overrides: Vec::new(),
    };
    let state = ScopePolicyState::from_sorted_entries(vec![
        ScopePolicyEntry {
            operation_id: op_a,
            policy: policy_a.clone(),
        },
        ScopePolicyEntry {
            operation_id: op_b,
            policy: policy_b.clone(),
        },
    ])
    .unwrap();
    let view_bytes = encode_scope_policy_view(Some(&state)).unwrap();
    assert_eq!(decode_scope_policy_view(&view_bytes).unwrap(), Some(state));

    // Reject empty entries array `[[]]`.
    let empty_entries = encode(&CborValue::Array(vec![CborValue::Array(vec![])])).unwrap();
    assert!(matches!(
        decode_scope_policy_view(&empty_entries),
        Err(CollabError::Codec(_) | CollabError::Structural(_))
    ));

    // Reject unsorted entries (op_b before op_a).
    let op_cbor = |op: OperationId| {
        CborValue::Array(vec![
            CborValue::Bytes(op.actor_id.as_bytes().to_vec()),
            CborValue::Int(i128::from(op.actor_sequence)),
            CborValue::Int(i128::from(op.operation_index)),
        ])
    };
    let unsorted = encode(&CborValue::Array(vec![CborValue::Array(vec![
        CborValue::Array(vec![
            op_cbor(op_b),
            scope_policy_v1_to_cbor(&policy_b).unwrap(),
        ]),
        CborValue::Array(vec![
            op_cbor(op_a),
            scope_policy_v1_to_cbor(&policy_a).unwrap(),
        ]),
    ])]))
    .unwrap();
    assert!(decode_scope_policy_view(&unsorted).is_err());
}
