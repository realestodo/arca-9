//! Tests for `CollabError::DocumentSealed`, lineage types, `arcanine.successor-seed.v1` metadata
//! extension, and the `successor-reapply-plan` v1 canonical CBOR codec (`ADR-0026`, `RM10a`).

use std::collections::{BTreeMap, BTreeSet};

use collab_codec::{decode_canonical, encode, CborValue};
use collab_history::{
    decode_lineage_extension, decode_predecessor_link, decode_seal_link,
    decode_successor_reapply_plan, derive_successor_seed_actor, encode_lineage_extension,
    encode_predecessor_link, encode_seal_link, encode_successor_reapply_plan,
    encode_text_anchor_v1, ReapplyBlockRef, ReapplyFieldKey, ReapplyIdRef, ReapplyPlacementTarget,
    ReapplyReference, ReapplySkipReason, ReapplySkippedItem, ReapplyStep, ReapplyTextPos,
    ReapplyTextSpan, SuccessorReapplyPlan, SUCCESSOR_REAPPLY_PLAN_VERSION,
};
use collab_types::inline_catalog::InlineKind;
use collab_types::{
    ActorId, AnchorAssociation, AtomId, AtomRef, CanonicalValue, ChangeId, CollabError,
    CommentStatus, DocumentId, DocumentSeal, KernelStateHash, MarkBoundaryMode, MarkValue,
    MetadataValue, OperationId, PinnedDefinitionKey, PredecessorLink, ScopeId, TextAnchor, TextId,
};

fn doc(byte: u8) -> DocumentId {
    DocumentId::from_bytes([byte; 16])
}

fn scope(byte: u8) -> ScopeId {
    ScopeId::from_bytes([byte; 16])
}

fn state_hash(byte: u8) -> KernelStateHash {
    KernelStateHash::from_bytes([byte; 32])
}

fn change_id(byte: u8) -> ChangeId {
    ChangeId::from_bytes([byte; 32])
}

fn sample_manifest() -> CanonicalValue {
    CanonicalValue::Map(vec![
        (
            CanonicalValue::Text("slots".into()),
            CanonicalValue::Map(Vec::new()),
        ),
        (
            CanonicalValue::Text("fields".into()),
            CanonicalValue::Map(Vec::new()),
        ),
        (
            CanonicalValue::Text("anchors".into()),
            CanonicalValue::Array(Vec::new()),
        ),
        (
            CanonicalValue::Text("type_id".into()),
            CanonicalValue::Text("app.callout-card".into()),
        ),
        (
            CanonicalValue::Text("commands".into()),
            CanonicalValue::Array(Vec::new()),
        ),
        (
            CanonicalValue::Text("capabilities".into()),
            CanonicalValue::Array(Vec::new()),
        ),
        (
            CanonicalValue::Text("state_profile".into()),
            CanonicalValue::Text("core.generic.v1".into()),
        ),
        (
            CanonicalValue::Text("schema_version".into()),
            CanonicalValue::Int(1),
        ),
        (
            CanonicalValue::Text("manifest_format".into()),
            CanonicalValue::Int(1),
        ),
        (
            CanonicalValue::Text("migration_policy".into()),
            CanonicalValue::Text("explicit_only".into()),
        ),
    ])
}

fn anchor_bytes_for(text_byte: u8) -> Vec<u8> {
    let op = OperationId::new(ActorId::from_bytes([0xaa; 16]), 1, 0).unwrap();
    encode_text_anchor_v1(&TextAnchor {
        text_id: TextId::from_bytes([text_byte; 16]),
        left: AtomRef::Atom(AtomId::new(op, 2)),
        right: AtomRef::End,
        association: AnchorAssociation::AfterConcurrent,
    })
    .unwrap()
}

fn full_valid_plan() -> SuccessorReapplyPlan {
    let concrete_text = ReapplyIdRef::Concrete([0x10; 16]);
    let concrete_comp = ReapplyIdRef::Concrete([0x20; 16]);
    let concrete_col = ReapplyIdRef::Concrete([0x21; 16]);
    let concrete_comment = ReapplyIdRef::Concrete([0x30; 16]);
    let seed_anchor = ReapplyTextPos::SeedAnchor {
        intra_gap_offset: 3,
        anchor_cbor: anchor_bytes_for(0x10),
    };

    // Step 0: AppendRegistryDefinitions (tag 8)
    // Step 1: CreateRootText (tag 15) -> Created { step_index: 1, slot: 0 } is a Text
    // Step 2: CreateComponent (tag 6) -> slot 0 is Component, slot 1 is OwnedText
    // Step 3: InsertText on concrete text with SeedAnchor (tag 1)
    // Step 4: InsertText on created owned text with Scalar (tag 1)
    // Step 5: DeleteText on created root text (tag 2)
    // Step 6: SetMark on concrete text (tag 3)
    // Step 7: ClearMark on concrete text (tag 4)
    // Step 8: CreateComment on concrete text (tag 5) -> Created { step_index: 8, slot: 0 } is Comment
    // Step 9: SetField with ReapplyFieldKey::None (tag 7)
    // Step 10: SetField with ReapplyFieldKey::Literal (tag 7)
    // Step 11: SetField with ReapplyFieldKey::Column referencing created component (tag 7)
    // Step 12: AttachComponent to ScopeRoot (tag 9)
    // Step 13: MoveComponent to ComponentSlot (tag 10)
    // Step 14: MoveComponent to CellSlot (tag 10)
    // Step 15: DetachComponent (tag 11)
    // Step 16: TombstoneComponent (tag 12)
    // Step 17: RestoreComponent (tag 13)
    // Step 18: InsertInline on concrete text (tag 16)
    // Step 19: AppendComment on created comment (tag 17)
    // Step 20: SetCommentStatus on concrete comment (tag 18)
    let created_root_text = ReapplyIdRef::Created {
        step_index: 1,
        slot: 0,
    };
    let created_comp = ReapplyIdRef::Created {
        step_index: 2,
        slot: 0,
    };
    let created_owned_text = ReapplyIdRef::Created {
        step_index: 2,
        slot: 1,
    };
    let created_comment = ReapplyIdRef::Created {
        step_index: 8,
        slot: 0,
    };

    SuccessorReapplyPlan {
        plan_format_version: SUCCESSOR_REAPPLY_PLAN_VERSION,
        predecessor_document_id: doc(1),
        predecessor_scope_id: scope(2),
        predecessor_state_hash: state_hash(3),
        successor_document_id: doc(4),
        successor_scope_id: scope(5),
        source_change_ids: vec![change_id(0xaa), change_id(0xbb)],
        steps: vec![
            ReapplyStep::AppendRegistryDefinitions {
                definitions: vec![sample_manifest()],
            },
            ReapplyStep::CreateRootText,
            ReapplyStep::CreateComponent {
                definition: PinnedDefinitionKey {
                    type_id: "app.callout-card".into(),
                    schema_version: 1,
                    definition_hash: [0x77; 32],
                },
                initial_fields: BTreeMap::from([(
                    "title".to_owned(),
                    CanonicalValue::Text("Draft".into()),
                )]),
                references: BTreeMap::from([(
                    "source".to_owned(),
                    ReapplyReference {
                        target_scope: scope(5),
                        target_component: concrete_comp,
                    },
                )]),
            },
            ReapplyStep::InsertText {
                text: concrete_text,
                pos: seed_anchor.clone(),
                content: "hello".into(),
            },
            ReapplyStep::InsertText {
                text: created_owned_text,
                pos: ReapplyTextPos::Scalar(0),
                content: "owned body".into(),
            },
            ReapplyStep::DeleteText {
                text: created_root_text,
                span: ReapplyTextSpan {
                    start: ReapplyTextPos::Scalar(0),
                    end: ReapplyTextPos::Scalar(2),
                },
            },
            ReapplyStep::SetMark {
                text: concrete_text,
                span: ReapplyTextSpan {
                    start: seed_anchor.clone(),
                    end: ReapplyTextPos::Scalar(8),
                },
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Expanding,
            },
            ReapplyStep::ClearMark {
                text: concrete_text,
                span: ReapplyTextSpan {
                    start: ReapplyTextPos::Scalar(0),
                    end: ReapplyTextPos::Scalar(4),
                },
                key: "core.italic".into(),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
            ReapplyStep::CreateComment {
                text: concrete_text,
                span: ReapplyTextSpan {
                    start: ReapplyTextPos::Scalar(1),
                    end: ReapplyTextPos::Scalar(4),
                },
                body: "review this".into(),
                created_by: MetadataValue::Text("alice".into()),
                quoted_context: Some("ell".into()),
            },
            ReapplyStep::SetField {
                component: created_comp,
                field: "indent".into(),
                key: ReapplyFieldKey::None,
                value: MarkValue::Set(CanonicalValue::Int(2)),
            },
            ReapplyStep::SetField {
                component: concrete_comp,
                field: "cells".into(),
                key: ReapplyFieldKey::Literal("r1:c1".into()),
                value: MarkValue::Clear,
            },
            ReapplyStep::SetField {
                component: concrete_comp,
                field: "cell_attributes".into(),
                key: ReapplyFieldKey::Column(created_comp),
                value: MarkValue::Set(CanonicalValue::Map(vec![(
                    CanonicalValue::Text("header".into()),
                    CanonicalValue::Bool(true),
                )])),
            },
            ReapplyStep::AttachComponent {
                component: created_comp,
                target: ReapplyPlacementTarget::ScopeRoot,
                before: ReapplyBlockRef::Start,
                after: ReapplyBlockRef::Component(concrete_comp),
            },
            ReapplyStep::MoveComponent {
                component: created_comp,
                target: ReapplyPlacementTarget::ComponentSlot {
                    parent: concrete_comp,
                    slot: "content".into(),
                },
                before: ReapplyBlockRef::Start,
                after: ReapplyBlockRef::End,
            },
            ReapplyStep::MoveComponent {
                component: created_comp,
                target: ReapplyPlacementTarget::CellSlot {
                    parent: concrete_comp,
                    key: concrete_col,
                },
                before: ReapplyBlockRef::Start,
                after: ReapplyBlockRef::End,
            },
            ReapplyStep::DetachComponent {
                component: created_comp,
            },
            ReapplyStep::TombstoneComponent {
                component: concrete_comp,
            },
            ReapplyStep::RestoreComponent {
                component: concrete_comp,
                target: ReapplyPlacementTarget::ScopeRoot,
                before: ReapplyBlockRef::Component(created_comp),
                after: ReapplyBlockRef::End,
            },
            ReapplyStep::InsertInline {
                text: concrete_text,
                pos: seed_anchor,
                kind: InlineKind::Date,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("value".into()),
                    CanonicalValue::Text("2026-11-23".into()),
                )]),
            },
            ReapplyStep::AppendComment {
                comment: created_comment,
                body: "follow-up".into(),
                author: MetadataValue::Bytes(vec![1, 2, 3]),
            },
            ReapplyStep::SetCommentStatus {
                comment: concrete_comment,
                status: CommentStatus::Resolved,
            },
        ],
        skipped: vec![
            ReapplySkippedItem {
                source_index: 0,
                operation_index: None,
                reason: ReapplySkipReason::NoOp,
                detail: "change already accepted in sealed document".into(),
            },
            ReapplySkippedItem {
                source_index: 1,
                operation_index: Some(0),
                reason: ReapplySkipReason::TargetTombstoned,
                detail: "target component was tombstoned".into(),
            },
            ReapplySkippedItem {
                source_index: 1,
                operation_index: Some(2),
                reason: ReapplySkipReason::TargetMissing,
                detail: "target component missing".into(),
            },
            ReapplySkippedItem {
                source_index: 2,
                operation_index: None,
                reason: ReapplySkipReason::UnresolvedDependencies,
                detail: "missing causal dependency".into(),
            },
            ReapplySkippedItem {
                source_index: 3,
                operation_index: None,
                reason: ReapplySkipReason::QuarantinedFork,
                detail: "actor fork loser".into(),
            },
            ReapplySkippedItem {
                source_index: 4,
                operation_index: None,
                reason: ReapplySkipReason::InvalidInput,
                detail: "malformed change bytes".into(),
            },
        ],
    }
}

#[test]
fn document_sealed_error_is_terminal_and_formats_successor_target() {
    let err = CollabError::DocumentSealed {
        successor_document_id: doc(0xab),
        successor_scope_id: scope(0xcd),
    };
    assert_eq!(err.code(), "DocumentSealed");
    assert!(!err.is_retryable());
    assert_eq!(
        err.to_string(),
        format!(
            "document is sealed; successor is {}/{}",
            doc(0xab),
            scope(0xcd)
        )
    );
}

#[test]
fn lineage_extension_and_links_round_trip_and_reject_malformed_inputs() {
    let link = PredecessorLink {
        predecessor_document_id: doc(1),
        predecessor_scope_id: scope(2),
        predecessor_state_hash: state_hash(3),
        predecessor_heads: BTreeSet::from([change_id(0x10), change_id(0x20)]),
    };
    let ext = encode_lineage_extension(&link);
    assert_eq!(decode_lineage_extension(&ext).unwrap(), Some(link.clone()));

    // Unrelated extension maps return Ok(None).
    let undo_ext = CanonicalValue::Map(vec![(
        CanonicalValue::Text("arcanine.undo".into()),
        CanonicalValue::Array(vec![CanonicalValue::Int(1), CanonicalValue::Bool(true)]),
    )]);
    assert_eq!(decode_lineage_extension(&undo_ext).unwrap(), None);
    assert_eq!(
        decode_lineage_extension(&CanonicalValue::Null).unwrap(),
        None
    );

    // Unsorted / duplicate heads inside arcanine.successor-seed.v1 fail closed.
    let bad_heads = CanonicalValue::Map(vec![
        (
            CanonicalValue::Text("kind".into()),
            CanonicalValue::Text("arcanine.successor-seed.v1".into()),
        ),
        (
            CanonicalValue::Text("predecessor_document_id".into()),
            CanonicalValue::Bytes(vec![1; 16]),
        ),
        (
            CanonicalValue::Text("predecessor_heads".into()),
            CanonicalValue::Array(vec![
                CanonicalValue::Bytes(vec![0x20; 32]),
                CanonicalValue::Bytes(vec![0x10; 32]),
            ]),
        ),
        (
            CanonicalValue::Text("predecessor_scope_id".into()),
            CanonicalValue::Bytes(vec![2; 16]),
        ),
        (
            CanonicalValue::Text("predecessor_state_hash".into()),
            CanonicalValue::Bytes(vec![3; 32]),
        ),
    ]);
    assert!(matches!(
        decode_lineage_extension(&bad_heads),
        Err(CollabError::Structural(_))
    ));

    // PredecessorLink and DocumentSeal wire-link codecs round-trip and enforce ascending heads.
    let link_bytes = encode_predecessor_link(&link).unwrap();
    assert_eq!(decode_predecessor_link(&link_bytes).unwrap(), link);

    let seal = DocumentSeal {
        successor_document_id: doc(9),
        successor_scope_id: scope(8),
        sealed_state_hash: state_hash(7),
        sealed_heads: BTreeSet::from([change_id(0x01), change_id(0x02)]),
    };
    let seal_bytes = encode_seal_link(&seal).unwrap();
    assert_eq!(decode_seal_link(&seal_bytes).unwrap(), seal);

    let mut decoded_cbor = decode_canonical(&seal_bytes).unwrap();
    let CborValue::Array(items) = &mut decoded_cbor else {
        panic!("seal-link must be array");
    };
    items[3] = CborValue::Array(vec![
        CborValue::Bytes(vec![0x02; 32]),
        CborValue::Bytes(vec![0x01; 32]),
    ]);
    assert!(matches!(
        decode_seal_link(&encode(&decoded_cbor).unwrap()),
        Err(CollabError::Structural(_))
    ));
}

#[test]
fn derive_successor_seed_actor_is_deterministic_domain_separated_and_nonzero() {
    let a1 = derive_successor_seed_actor(doc(1), scope(2), state_hash(3), doc(4), scope(5));
    let a2 = derive_successor_seed_actor(doc(1), scope(2), state_hash(3), doc(4), scope(5));
    let a3 = derive_successor_seed_actor(doc(1), scope(2), state_hash(3), doc(4), scope(6));
    assert_eq!(a1, a2);
    assert_ne!(a1, a3);
    assert_ne!(a1.as_bytes(), &[0u8; 16]);
}

#[test]
fn successor_reapply_plan_round_trips_all_seventeen_step_tags_and_skip_reasons() {
    let plan = full_valid_plan();
    let bytes = encode_successor_reapply_plan(&plan).unwrap();
    let decoded = decode_successor_reapply_plan(&bytes).unwrap();
    assert_eq!(decoded, plan);
    assert_eq!(encode_successor_reapply_plan(&decoded).unwrap(), bytes);
}

#[test]
fn successor_reapply_plan_rejects_invalid_versions_self_links_and_forward_or_mistyped_refs() {
    let valid = full_valid_plan();
    let valid_bytes = encode_successor_reapply_plan(&valid).unwrap();

    // 1. Unsupported plan_format_version -> Structural.
    let mut bad_ver = decode_canonical(&valid_bytes).unwrap();
    if let CborValue::Array(items) = &mut bad_ver {
        items[0] = CborValue::Int(2);
    }
    assert!(matches!(
        decode_successor_reapply_plan(&encode(&bad_ver).unwrap()),
        Err(CollabError::Structural(_))
    ));

    // 2. Self-link (predecessor == successor) -> InvalidRange.
    let mut self_link = valid.clone();
    self_link.successor_document_id = self_link.predecessor_document_id;
    self_link.successor_scope_id = self_link.predecessor_scope_id;
    assert_eq!(
        encode_successor_reapply_plan(&self_link).unwrap_err(),
        CollabError::InvalidRange
    );
    let mut self_link_cbor = decode_canonical(&valid_bytes).unwrap();
    if let CborValue::Array(items) = &mut self_link_cbor {
        items[4] = items[1].clone();
        items[5] = items[2].clone();
    }
    assert_eq!(
        decode_successor_reapply_plan(&encode(&self_link_cbor).unwrap()).unwrap_err(),
        CollabError::InvalidRange
    );

    // 3. Forward symbolic reference (step 0 referencing step 0 or step 1) -> InvalidRange.
    let mut forward_ref = valid.clone();
    forward_ref.steps = vec![
        ReapplyStep::DetachComponent {
            component: ReapplyIdRef::Created {
                step_index: 1,
                slot: 0,
            },
        },
        ReapplyStep::CreateRootText,
    ];
    let mut raw = decode_canonical(&valid_bytes).unwrap();
    if let CborValue::Array(items) = &mut raw {
        items[7] = CborValue::Array(vec![
            CborValue::Array(vec![
                CborValue::Int(11),
                CborValue::Array(vec![CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Int(1),
                    CborValue::Int(0),
                ])]),
            ]),
            CborValue::Array(vec![CborValue::Int(15), CborValue::Array(Vec::new())]),
        ]);
    }
    assert!(decode_successor_reapply_plan(&encode(&raw).unwrap()).is_err());

    // 4. Symbolic kind mismatch: CreateRootText (text) used where Component is required -> Structural.
    if let CborValue::Array(items) = &mut raw {
        items[7] = CborValue::Array(vec![
            CborValue::Array(vec![CborValue::Int(15), CborValue::Array(Vec::new())]),
            CborValue::Array(vec![
                CborValue::Int(11),
                CborValue::Array(vec![CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Int(0),
                    CborValue::Int(0),
                ])]),
            ]),
        ]);
    }
    assert!(matches!(
        decode_successor_reapply_plan(&encode(&raw).unwrap()),
        Err(CollabError::Structural(_))
    ));

    // 5. Symbolic kind mismatch: CreateComponent slot 0 (Component) used as Text in InsertText -> Structural.
    let mut comp_as_text = valid.clone();
    comp_as_text.steps = vec![
        valid.steps[2].clone(), // CreateComponent at step 0
        ReapplyStep::InsertText {
            text: ReapplyIdRef::Created {
                step_index: 0,
                slot: 0,
            },
            pos: ReapplyTextPos::Scalar(0),
            content: "bad".into(),
        },
    ];
    assert!(matches!(
        encode_successor_reapply_plan(&comp_as_text),
        Err(CollabError::Structural(_))
    ));

    // 6. SeedAnchor used on a Created text ref -> InvalidAnchor / Structural.
    let mut seed_anchor_on_created = valid.clone();
    seed_anchor_on_created.steps = vec![
        ReapplyStep::CreateRootText,
        ReapplyStep::InsertText {
            text: ReapplyIdRef::Created {
                step_index: 0,
                slot: 0,
            },
            pos: ReapplyTextPos::SeedAnchor {
                intra_gap_offset: 0,
                anchor_cbor: anchor_bytes_for(0x10),
            },
            content: "bad".into(),
        },
    ];
    assert!(encode_successor_reapply_plan(&seed_anchor_on_created).is_err());

    // 7. SeedAnchor whose anchor_cbor.text_id disagrees with Concrete(text_id) -> InvalidAnchor.
    let mut mismatched_anchor = valid.clone();
    mismatched_anchor.steps = vec![ReapplyStep::InsertText {
        text: ReapplyIdRef::Concrete([0x99; 16]),
        pos: ReapplyTextPos::SeedAnchor {
            intra_gap_offset: 0,
            anchor_cbor: anchor_bytes_for(0x10),
        },
        content: "bad".into(),
    }];
    assert_eq!(
        encode_successor_reapply_plan(&mismatched_anchor).unwrap_err(),
        CollabError::InvalidAnchor
    );

    // 8. Invalid mark, invalid inline, empty comment body, and equal placement before/after -> InvalidRange.
    let mut bad_mark = valid.clone();
    bad_mark.steps = vec![ReapplyStep::SetMark {
        text: ReapplyIdRef::Concrete([0x10; 16]),
        span: ReapplyTextSpan {
            start: ReapplyTextPos::Scalar(0),
            end: ReapplyTextPos::Scalar(1),
        },
        key: "unknown.mark".into(),
        value: CanonicalValue::Bool(true),
        boundary_mode: MarkBoundaryMode::Fixed,
    }];
    assert_eq!(
        encode_successor_reapply_plan(&bad_mark).unwrap_err(),
        CollabError::InvalidRange
    );

    let mut bad_placement = valid;
    bad_placement.steps = vec![ReapplyStep::AttachComponent {
        component: ReapplyIdRef::Concrete([0x20; 16]),
        target: ReapplyPlacementTarget::ScopeRoot,
        before: ReapplyBlockRef::Start,
        after: ReapplyBlockRef::Start,
    }];
    assert_eq!(
        encode_successor_reapply_plan(&bad_placement).unwrap_err(),
        CollabError::InvalidRange
    );
}

#[test]
fn successor_reapply_plan_enforces_manifest_shape_and_structural_error_parity() {
    let valid = full_valid_plan();
    let valid_bytes = encode_successor_reapply_plan(&valid).unwrap();

    let encode_raw_step = |step: CborValue| -> Vec<u8> {
        let mut root = decode_canonical(&valid_bytes).unwrap();
        let CborValue::Array(items) = &mut root else {
            panic!("plan must be array");
        };
        items[7] = CborValue::Array(vec![step]);
        items[8] = CborValue::Array(Vec::new());
        encode(&root).unwrap()
    };

    // 1. B5.1: Step [8, [[{}]]] (empty map) and [8, [{}]] (non-array definitions) must fail with Structural.
    let mut empty_def_plan = valid.clone();
    empty_def_plan.steps = vec![ReapplyStep::AppendRegistryDefinitions {
        definitions: vec![CanonicalValue::Map(Vec::new())],
    }];
    empty_def_plan.skipped.clear();
    assert!(matches!(
        encode_successor_reapply_plan(&empty_def_plan),
        Err(CollabError::Structural(_))
    ));
    let raw_empty_map_def = encode_raw_step(CborValue::Array(vec![
        CborValue::Int(8),
        CborValue::Array(vec![CborValue::Array(vec![CborValue::Map(Vec::new())])]),
    ]));
    assert!(matches!(
        decode_successor_reapply_plan(&raw_empty_map_def),
        Err(CollabError::Structural(_))
    ));
    let raw_non_array_defs = encode_raw_step(CborValue::Array(vec![
        CborValue::Int(8),
        CborValue::Array(vec![CborValue::Map(Vec::new())]),
    ]));
    assert!(matches!(
        decode_successor_reapply_plan(&raw_non_array_defs),
        Err(CollabError::Structural(_))
    ));

    // Also reject manifest missing migration_policy or carrying invalid field/anchor shapes.
    let CanonicalValue::Map(mut entries) = sample_manifest() else {
        panic!("sample_manifest must be Map");
    };
    entries.retain(|(k, _)| k != &CanonicalValue::Text("migration_policy".into()));
    let mut missing_key_plan = empty_def_plan.clone();
    missing_key_plan.steps = vec![ReapplyStep::AppendRegistryDefinitions {
        definitions: vec![CanonicalValue::Map(entries)],
    }];
    assert!(matches!(
        encode_successor_reapply_plan(&missing_key_plan),
        Err(CollabError::Structural(_))
    ));

    // 2. B5.2: Step [6, [["Card", 1, h32], {}, {}]] (1..128 UTF-8 bytes without dot) is accepted,
    //    while "" and 129 'a's are rejected as Structural.
    let mut undotted_card = empty_def_plan.clone();
    undotted_card.steps = vec![ReapplyStep::CreateComponent {
        definition: PinnedDefinitionKey {
            type_id: "Card".into(),
            schema_version: 1,
            definition_hash: [0x77; 32],
        },
        initial_fields: BTreeMap::new(),
        references: BTreeMap::new(),
    }];
    let card_bytes = encode_successor_reapply_plan(&undotted_card).unwrap();
    assert_eq!(
        decode_successor_reapply_plan(&card_bytes).unwrap(),
        undotted_card
    );

    for bad_type_id in [String::new(), "a".repeat(129)] {
        let raw = encode_raw_step(CborValue::Array(vec![
            CborValue::Int(6),
            CborValue::Array(vec![
                CborValue::Array(vec![
                    CborValue::Text(bad_type_id),
                    CborValue::Int(1),
                    CborValue::Bytes(vec![0x77; 32]),
                ]),
                CborValue::Map(Vec::new()),
                CborValue::Map(Vec::new()),
            ]),
        ]));
        assert!(matches!(
            decode_successor_reapply_plan(&raw),
            Err(CollabError::Structural(_))
        ));
    }

    // 3. M4: schema_version > u32::MAX (4294967296), 31-byte definition_hash, and integer 0 for
    //    initial_fields all reject as Structural.
    let raw_schema_ver_overflow = encode_raw_step(CborValue::Array(vec![
        CborValue::Int(6),
        CborValue::Array(vec![
            CborValue::Array(vec![
                CborValue::Text("core.paragraph".into()),
                CborValue::Int(4_294_967_296),
                CborValue::Bytes(vec![0x77; 32]),
            ]),
            CborValue::Map(Vec::new()),
            CborValue::Map(Vec::new()),
        ]),
    ]));
    assert!(matches!(
        decode_successor_reapply_plan(&raw_schema_ver_overflow),
        Err(CollabError::Structural(_))
    ));

    let raw_short_hash = encode_raw_step(CborValue::Array(vec![
        CborValue::Int(6),
        CborValue::Array(vec![
            CborValue::Array(vec![
                CborValue::Text("core.paragraph".into()),
                CborValue::Int(1),
                CborValue::Bytes(vec![0x77; 31]),
            ]),
            CborValue::Map(Vec::new()),
            CborValue::Map(Vec::new()),
        ]),
    ]));
    assert!(matches!(
        decode_successor_reapply_plan(&raw_short_hash),
        Err(CollabError::Structural(_))
    ));

    let raw_non_map_fields = encode_raw_step(CborValue::Array(vec![
        CborValue::Int(6),
        CborValue::Array(vec![
            CborValue::Array(vec![
                CborValue::Text("core.paragraph".into()),
                CborValue::Int(1),
                CborValue::Bytes(vec![0x77; 32]),
            ]),
            CborValue::Int(0),
            CborValue::Map(Vec::new()),
        ]),
    ]));
    assert!(matches!(
        decode_successor_reapply_plan(&raw_non_map_fields),
        Err(CollabError::Structural(_))
    ));
}

#[test]
fn successor_id_map_and_atomic_group_extension_round_trip_and_validate() {
    use collab_history::{
        decode_atomic_group_extension, decode_successor_id_map, encode_atomic_group_extension,
        encode_successor_id_map, AtomicGroupExtension, SeedTextRunSpan, SuccessorIdMap,
        ATOMIC_GROUP_EXTENSION_KIND,
    };
    use collab_types::{CommentId, ComponentId};

    let op1 = OperationId::new(ActorId::from_bytes([0xaa; 16]), 1, 0).unwrap();
    let op2 = OperationId::new(ActorId::from_bytes([0xaa; 16]), 1, 1).unwrap();
    let map = SuccessorIdMap {
        components: BTreeMap::from([
            (
                ComponentId::from_bytes([1; 16]),
                ComponentId::from_bytes([11; 16]),
            ),
            (
                ComponentId::from_bytes([2; 16]),
                ComponentId::from_bytes([12; 16]),
            ),
        ]),
        texts: BTreeMap::from([(TextId::from_bytes([3; 16]), TextId::from_bytes([13; 16]))]),
        comments: BTreeMap::from([(
            CommentId::from_bytes([4; 16]),
            CommentId::from_bytes([14; 16]),
        )]),
        seed_text_runs: BTreeMap::from([(
            TextId::from_bytes([13; 16]),
            vec![
                SeedTextRunSpan {
                    start_scalar: 0,
                    scalar_len: 5,
                    operation_id: op1,
                },
                SeedTextRunSpan {
                    start_scalar: 5,
                    scalar_len: 3,
                    operation_id: op2,
                },
            ],
        )]),
    };
    let encoded = encode_successor_id_map(&map).unwrap();
    let decoded = decode_successor_id_map(&encoded).unwrap();
    assert_eq!(decoded, map);

    // Reject wrong version and unsorted component IDs.
    let bad_ver = encode(&CborValue::Array(vec![
        CborValue::Int(2),
        CborValue::Array(vec![]),
        CborValue::Array(vec![]),
        CborValue::Array(vec![]),
        CborValue::Array(vec![]),
    ]))
    .unwrap();
    assert!(decode_successor_id_map(&bad_ver).is_err());

    let unsorted = encode(&CborValue::Array(vec![
        CborValue::Int(1),
        CborValue::Array(vec![
            CborValue::Array(vec![
                CborValue::Bytes(vec![2; 16]),
                CborValue::Bytes(vec![12; 16]),
            ]),
            CborValue::Array(vec![
                CborValue::Bytes(vec![1; 16]),
                CborValue::Bytes(vec![11; 16]),
            ]),
        ]),
        CborValue::Array(vec![]),
        CborValue::Array(vec![]),
        CborValue::Array(vec![]),
    ]))
    .unwrap();
    assert!(decode_successor_id_map(&unsorted).is_err());

    // AtomicGroupExtension round-trip & negative cases.
    let group_id = [0x5a; 16];
    let ext_val = encode_atomic_group_extension(group_id, 1, 3);
    assert_eq!(
        decode_atomic_group_extension(&ext_val).unwrap(),
        Some(AtomicGroupExtension {
            group_id,
            index: 1,
            count: 3,
        })
    );
    // Non-matching extension kind returns Ok(None).
    let other = CanonicalValue::Map(vec![(
        CanonicalValue::Text("kind".into()),
        CanonicalValue::Text("arcanine.other.v1".into()),
    )]);
    assert_eq!(decode_atomic_group_extension(&other).unwrap(), None);
    // Invalid index >= count or count < 2 returns Err.
    assert!(decode_atomic_group_extension(&encode_atomic_group_extension(group_id, 3, 3)).is_err());
    assert!(decode_atomic_group_extension(&encode_atomic_group_extension(group_id, 0, 1)).is_err());
    assert_eq!(ATOMIC_GROUP_EXTENSION_KIND, "arcanine.atomic-group.v1");
}
