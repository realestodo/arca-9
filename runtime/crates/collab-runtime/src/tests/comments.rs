//! Runtime tests: comments (RM4.2 item 1 split).

use super::*;
use crate::document::DocumentRuntime;
use collab_history::{ChangeBody, ChangeBodyInit};
use collab_types::Operation;

#[test]
fn text_comment_moves_with_fixed_anchor_after_edit_before_range() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "abcd");

    let created = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateTextComment {
                text_id,
                start_scalar: 1,
                end_scalar: 3,
                body: "Review this range".into(),
                created_by: MetadataValue::Text("alice".into()),
                quoted_context: Some("bc".into()),
            }],
        )
        .unwrap();
    let comment_id = created_comment(&created);

    assert_eq!(created.patches, vec![Patch::CommentChanged { comment_id }]);
    assert_eq!(runtime.resolve_comment_range(comment_id).unwrap(), (1, 3));
    let thread = runtime.comment(comment_id).unwrap();
    assert_eq!(thread.status(), CommentStatus::Open);
    assert_eq!(thread.quoted_context(), Some("bc"));
    assert_eq!(thread.messages()[0].1.body, "Review this range");

    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "X".into(),
            }],
        )
        .unwrap();

    assert_eq!(runtime.visible_text(text_id), "Xabcd");
    assert_eq!(runtime.resolve_comment_range(comment_id).unwrap(), (2, 4));

    let snapshot =
        Snapshot::decode_canonical(&runtime.current_snapshot().snapshot_blob_bytes().unwrap())
            .unwrap();
    assert_eq!(
        snapshot
            .comments()
            .get(&comment_id)
            .unwrap()
            .quoted_context(),
        Some("bc")
    );
    let restored =
        DocumentRuntime::from_snapshot(snapshot, actor("00000000000000000000000000000002"))
            .unwrap();
    assert_eq!(restored.visible_text(text_id), "Xabcd");
    assert_eq!(restored.resolve_comment_range(comment_id).unwrap(), (2, 4));
    assert_eq!(
        restored.state_hash().unwrap(),
        runtime.state_hash().unwrap()
    );
}

#[test]
fn remote_apply_materializes_text_comment_and_patch() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let mut source = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000a"),
    );
    let seed = source.seed_root_text("abcd").unwrap();
    let text_id = created_root_text_of(&seed);
    let created = source
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateTextComment {
                text_id,
                start_scalar: 1,
                end_scalar: 3,
                body: "Replicated note".into(),
                created_by: MetadataValue::Text("bob".into()),
                quoted_context: Some("bc".into()),
            }],
        )
        .unwrap();
    let comment_id = created_comment(&created);

    let mut target = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000b"),
    );
    target.apply_change(&seed.outbound_change).unwrap();
    let applied = target.apply_change(&created.outbound_change).unwrap();

    assert_eq!(applied.accepted_changes, 1);
    assert_eq!(applied.patches, vec![Patch::CommentChanged { comment_id }]);
    assert_eq!(target.resolve_comment_range(comment_id).unwrap(), (1, 3));
    assert_eq!(
        target.comment(comment_id).unwrap().messages()[0].1.body,
        "Replicated note"
    );
    assert_eq!(target.state_hash().unwrap(), source.state_hash().unwrap());
}

#[test]
fn typing_into_a_collapsed_fixed_comment_keeps_it_addressable() {
    // SPEC-005 13.1 maps Fixed boundaries to start=AfterConcurrent and
    // end=BeforeConcurrent, so text typed into a collapsed range's gap
    // resolves the start after it and the end before it. SPEC-005 11 and
    // SPEC-010 keep that thread addressable as a collapsed range.
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "abc");
    let comment_id = created_comment(
        &runtime
            .transact(
                TransactionMetadata::default(),
                &[collapsed_comment(text_id, 3)],
            )
            .unwrap(),
    );
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "!!!".into(),
            }],
        )
        .unwrap();
    assert_eq!(runtime.visible_text(text_id), "abc!!!");
    assert_eq!(runtime.resolve_comment_range(comment_id).unwrap(), (3, 3));
    let bytes = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let restored = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&bytes).unwrap(),
        actor("00000000000000000000000000000002"),
    )
    .unwrap();
    assert_eq!(
        restored.state_hash().unwrap(),
        runtime.state_hash().unwrap()
    );
    assert_eq!(restored.resolve_comment_range(comment_id).unwrap(), (3, 3));
}

#[test]
fn concurrent_insert_and_collapsed_comment_converge() {
    let mut a = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000a"),
    );
    let seed = a.seed_root_text("abc").unwrap();
    let text_id = created_root_text_of(&seed);
    let mut b = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000b"),
    );
    b.apply_change(&seed.outbound_change).unwrap();
    let insert = a
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "!".into(),
            }],
        )
        .unwrap();
    let comment = b
        .transact(
            TransactionMetadata::default(),
            &[collapsed_comment(text_id, 3)],
        )
        .unwrap();
    let comment_id = created_comment(&comment);
    a.apply_change(&comment.outbound_change).unwrap();
    b.apply_change(&insert.outbound_change).unwrap();
    for replica in [&a, &b] {
        assert_eq!(replica.visible_text(text_id), "abc!");
        assert_eq!(replica.resolve_comment_range(comment_id).unwrap(), (3, 3));
    }
    assert_eq!(a.state_hash().unwrap(), b.state_hash().unwrap());
}

#[test]
fn crossed_comment_endpoints_from_different_gaps_are_rejected() {
    let mut source = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000a"),
    );
    let seed = source.seed_root_text("abc").unwrap();
    let text_id = created_root_text_of(&seed);
    let start = source
        .anchor_at(text_id, 3, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let end = source
        .anchor_at(text_id, 0, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let crossed_comment = collab_types::CommentCreate {
        anchor: TextRange { start, end },
        status: CommentStatus::Open,
        message: CommentMessage {
            author: MetadataValue::Text("mallory".into()),
            body: "crossed".into(),
        },
        quoted_context: None,
        created_by: MetadataValue::Text("mallory".into()),
    };
    let crossed = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: actor("0000000000000000000000000000000c"),
        actor_sequence: 1,
        dependencies: vec![seed.change_id],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::CommentCreate(crossed_comment)],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap();
    let before = source.state_hash().unwrap();
    assert_eq!(
        source.apply_change(&crossed).unwrap_err(),
        CollabError::InvalidRange
    );
    assert_eq!(source.state_hash().unwrap(), before);
}

#[test]
fn failed_comment_transaction_fails_without_mutation() {
    // Migrated from duplicate_comment_in_transaction_fails_without_mutation (RM4.5 R3). A comment
    // identity is derived from the OperationId of its operation (ADR-0022 rule I2), so two
    // commands of one transaction can no longer collide on a host-chosen id; the property that
    // the test pinned, a failed transaction leaves no comment and no mutation and does not burn
    // an actor sequence, is checked with a second command that is refused.
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let text_id = seed_root(&mut runtime, "abcd");
    let command = Command::CreateTextComment {
        text_id,
        start_scalar: 1,
        end_scalar: 3,
        body: "Only once".into(),
        created_by: MetadataValue::Text("alice".into()),
        quoted_context: Some("bc".into()),
    };
    let beyond_the_text = Command::CreateTextComment {
        text_id,
        start_scalar: 1,
        end_scalar: 99,
        body: "Out of range".into(),
        created_by: MetadataValue::Text("alice".into()),
        quoted_context: None,
    };
    let before = runtime.state_hash().unwrap();

    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[command.clone(), beyond_the_text],
        )
        .is_err());
    assert_eq!(runtime.state_hash().unwrap(), before);
    assert_eq!(runtime.visible_text(text_id), "abcd");

    let committed = runtime
        .transact(TransactionMetadata::default(), &[command])
        .unwrap();
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 2);
    assert!(runtime.comment(created_comment(&committed)).is_some());
}

#[test]
fn create_text_comment_reports_the_derived_comment_id() {
    // ADR-0022 decision 2.1: the CommentId is the derivation of the OperationId of the creating
    // operation 80, and the commit and the step result report it.
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let seed = runtime.seed_root_text("abcd").unwrap();
    let text_id = created_root_text_of(&seed);
    let body = ChangeBody::decode_canonical(&seed.outbound_change).unwrap();
    let next_sequence = body.actor_sequence() + 1;

    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let step = runtime
        .execute(handle, collapsed_comment(text_id, 2))
        .unwrap();
    let committed = runtime.commit(handle).unwrap();

    let expected = collab_history::comment_id_for_create(
        OperationId::new(actor_id, next_sequence, 0).unwrap(),
    )
    .unwrap();
    assert_eq!(created_comment(&committed), expected);
    assert_eq!(step.created, vec![CreatedIdentity::Comment(expected)]);
    assert_eq!(committed.created, vec![CreatedIdentity::Comment(expected)]);
    assert_eq!(
        committed.patches,
        vec![Patch::CommentChanged {
            comment_id: expected
        }]
    );
    assert!(runtime.comment(expected).is_some());
    // The single-command path reports the same kind of identity, derived from its own operation.
    let single = runtime
        .transact(
            TransactionMetadata::default(),
            &[collapsed_comment(text_id, 1)],
        )
        .unwrap();
    assert_eq!(
        created_comment(&single),
        collab_history::comment_id_for_create(
            OperationId::new(actor_id, next_sequence + 1, 0).unwrap()
        )
        .unwrap()
    );
}

#[test]
fn a_created_thread_records_its_creating_operation() {
    // ADR-0024 rule K1: the operation 80 identifies the initial message and is the initial status
    // candidate, and the comment identity is its derivation.
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let seed = runtime.seed_root_text("abcd").unwrap();
    let text_id = created_root_text_of(&seed);
    let committed = runtime
        .transact(
            TransactionMetadata::default(),
            &[collapsed_comment(text_id, 2)],
        )
        .unwrap();
    let comment_id = created_comment(&committed);
    let thread = runtime.comment(comment_id).unwrap();
    assert_eq!(thread.messages().len(), 1);
    let creating = thread.messages()[0].0;
    assert_eq!(
        collab_history::comment_id_for_create(creating).unwrap(),
        comment_id
    );
    assert_eq!(thread.status_register().candidate_count(), 1);
    assert_eq!(thread.status_register().visible_operation_id(), creating);
    assert_eq!(thread.operation_ids(), vec![creating]);

    // The thread survives a snapshot round trip with the same identified message, restored the
    // way `runtime_from_snapshot_accepts_tail_after_compacted_actor_prefix` restores a runtime.
    let snapshot =
        Snapshot::decode_canonical(&runtime.current_snapshot().snapshot_blob_bytes().unwrap())
            .unwrap();
    let restored = DocumentRuntime::from_snapshot(snapshot, actor_id).unwrap();
    assert_eq!(restored.comment(comment_id), runtime.comment(comment_id));
}

#[test]
fn derived_comment_id_is_equal_on_a_remote_replica() {
    let mut source = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000a"),
    );
    let seed = source.seed_root_text("abc").unwrap();
    let text_id = created_root_text_of(&seed);
    let created = source
        .transact(
            TransactionMetadata::default(),
            &[collapsed_comment(text_id, 1)],
        )
        .unwrap();
    let comment_id = created_comment(&created);
    let mut replica = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000b"),
    );
    replica.apply_change(&seed.outbound_change).unwrap();
    let applied = replica.apply_change(&created.outbound_change).unwrap();
    assert_eq!(applied.patches, vec![Patch::CommentChanged { comment_id }]);
    assert_eq!(replica.comment(comment_id), source.comment(comment_id));
    assert!(replica.comment(comment_id).is_some());
    assert_eq!(replica.state_hash().unwrap(), source.state_hash().unwrap());
}

#[test]
fn two_comments_in_one_change_have_distinct_ids() {
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let text_id = seed_root(&mut runtime, "abcd");
    let committed = runtime
        .transact(
            TransactionMetadata::default(),
            &[collapsed_comment(text_id, 2), collapsed_comment(text_id, 2)],
        )
        .unwrap();
    let ids: Vec<CommentId> = committed
        .created
        .iter()
        .filter_map(|identity| match identity {
            CreatedIdentity::Comment(id) => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    for (index, id) in ids.iter().enumerate() {
        let operation = OperationId::new(actor_id, body.actor_sequence(), index as u32).unwrap();
        assert_eq!(
            *id,
            collab_history::comment_id_for_create(operation).unwrap()
        );
        assert!(runtime.comment(*id).is_some());
    }
}

/// Two replicas that hold the root text "abcd" and one comment thread on its scalars 1 to 3.
struct ThreadFixture {
    source: DocumentRuntime,
    target: DocumentRuntime,
    comment_id: CommentId,
    seed_bytes: Vec<u8>,
    seed: ChangeId,
    created: ChangeId,
}

fn thread_fixture() -> ThreadFixture {
    let mut source = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000a"),
    );
    let seed = source.seed_root_text("abcd").unwrap();
    let text_id = created_root_text_of(&seed);
    let created = source
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateTextComment {
                text_id,
                start_scalar: 1,
                end_scalar: 3,
                body: "first".into(),
                created_by: MetadataValue::Text("ana".into()),
                quoted_context: None,
            }],
        )
        .unwrap();
    let comment_id = created_comment(&created);
    let mut target = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000b"),
    );
    target.apply_change(&seed.outbound_change).unwrap();
    target.apply_change(&created.outbound_change).unwrap();
    ThreadFixture {
        source,
        target,
        comment_id,
        seed_bytes: seed.outbound_change.clone(),
        seed: seed.change_id,
        created: created.change_id,
    }
}

/// The first change of `author`, depending on `dependencies` and carrying `operations`.
fn raw_change(
    author: &str,
    mut dependencies: Vec<ChangeId>,
    operations: Vec<Operation>,
) -> (ChangeId, Vec<u8>) {
    dependencies.sort();
    let body = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: actor(author),
        actor_sequence: 1,
        dependencies,
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations,
    })
    .unwrap();
    (body.change_id().unwrap(), body.canonical_bytes().unwrap())
}

fn reply(comment_id: CommentId, body: &str) -> Operation {
    Operation::CommentAppendMessage(collab_types::CommentAppendMessage {
        comment_id,
        message: CommentMessage {
            author: MetadataValue::Text("carol".into()),
            body: body.into(),
        },
    })
}

fn status(comment_id: CommentId, status: CommentStatus) -> Operation {
    Operation::CommentSetStatus(collab_types::CommentSetStatus { comment_id, status })
}

#[test]
fn a_reply_and_a_status_write_reach_every_replica() {
    // ADR-0024 rules K2 and K3: one change replies and resolves; both replicas hold the same thread.
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    let (_, change) = raw_change(
        "0000000000000000000000000000000c",
        vec![fixture.created],
        vec![
            reply(comment_id, "reply"),
            status(comment_id, CommentStatus::Resolved),
        ],
    );
    for replica in [&mut fixture.source, &mut fixture.target] {
        let applied = replica.apply_change(&change).unwrap();
        assert_eq!(applied.accepted_changes, 1);
        assert_eq!(applied.patches, vec![Patch::CommentChanged { comment_id }]);
        let thread = replica.comment(comment_id).unwrap();
        assert_eq!(thread.messages().len(), 2);
        assert!(thread
            .messages()
            .iter()
            .any(|(_, message)| message.body == "reply"));
        assert_eq!(thread.status(), CommentStatus::Resolved);
        assert_eq!(thread.status_register().candidate_count(), 1);
        assert_eq!(replica.resolve_comment_range(comment_id).unwrap(), (1, 3));
    }
    assert_eq!(
        fixture.source.state_hash().unwrap(),
        fixture.target.state_hash().unwrap()
    );
}

#[test]
fn a_comment_operation_outside_the_causal_past_of_its_thread_is_refused() {
    // ADR-0024 rule K5 (rule O4): the change depends on the seed only, so the operation 80 of the
    // thread is not in its causal past, whether or not the receiver holds the thread.
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    let mut bare = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000f"),
    );
    bare.apply_change(&fixture.seed_bytes).unwrap();
    let forged = [
        (
            "0000000000000000000000000000000c",
            reply(comment_id, "forged"),
        ),
        (
            "0000000000000000000000000000000d",
            status(comment_id, CommentStatus::Resolved),
        ),
    ];
    for (author, operation) in forged {
        let (_, change) = raw_change(author, vec![fixture.seed], vec![operation]);
        for replica in [&mut fixture.source, &mut bare] {
            let before = replica.state_hash().unwrap();
            assert!(matches!(
                replica.apply_change(&change),
                Err(CollabError::Structural(_))
            ));
            assert_eq!(replica.state_hash().unwrap(), before);
        }
    }
    assert_eq!(
        fixture.source.comment(comment_id).unwrap().messages().len(),
        1
    );
}

#[test]
fn concurrent_resolve_and_reopen_converge_by_the_status_register() {
    // ADR-0024 rule K3: concurrent status writes are both candidates, and the one with the
    // greatest OperationId is visible on every replica, in either delivery order.
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    let (resolve_id, resolve) = raw_change(
        "0000000000000000000000000000000c",
        vec![fixture.created],
        vec![status(comment_id, CommentStatus::Resolved)],
    );
    let (reopen_id, reopen) = raw_change(
        "0000000000000000000000000000000d",
        vec![fixture.created],
        vec![status(comment_id, CommentStatus::Open)],
    );
    fixture.source.apply_change(&resolve).unwrap();
    fixture.source.apply_change(&reopen).unwrap();
    fixture.target.apply_change(&reopen).unwrap();
    fixture.target.apply_change(&resolve).unwrap();
    for replica in [&fixture.source, &fixture.target] {
        let thread = replica.comment(comment_id).unwrap();
        assert_eq!(thread.status_register().candidate_count(), 2);
        // The actor …0d is greater than the actor …0c, so its write (Open) is visible.
        assert_eq!(thread.status(), CommentStatus::Open);
    }
    assert_eq!(
        fixture.source.state_hash().unwrap(),
        fixture.target.state_hash().unwrap()
    );
    // A status write that follows both replaces them.
    let (_, settle) = raw_change(
        "0000000000000000000000000000000e",
        vec![resolve_id, reopen_id],
        vec![status(comment_id, CommentStatus::Resolved)],
    );
    for replica in [&mut fixture.source, &mut fixture.target] {
        replica.apply_change(&settle).unwrap();
        let thread = replica.comment(comment_id).unwrap();
        assert_eq!(thread.status_register().candidate_count(), 1);
        assert_eq!(thread.status(), CommentStatus::Resolved);
    }
    assert_eq!(
        fixture.source.state_hash().unwrap(),
        fixture.target.state_hash().unwrap()
    );
}

#[test]
fn replies_and_status_survive_a_snapshot_round_trip() {
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    let (_, change) = raw_change(
        "0000000000000000000000000000000c",
        vec![fixture.created],
        vec![
            reply(comment_id, "reply"),
            status(comment_id, CommentStatus::Resolved),
        ],
    );
    fixture.source.apply_change(&change).unwrap();
    let snapshot = Snapshot::decode_canonical(
        &fixture
            .source
            .current_snapshot()
            .snapshot_blob_bytes()
            .unwrap(),
    )
    .unwrap();
    let restored =
        DocumentRuntime::from_snapshot(snapshot, actor("00000000000000000000000000000002"))
            .unwrap();
    assert_eq!(
        restored.comment(comment_id),
        fixture.source.comment(comment_id)
    );
    assert_eq!(
        restored.comment(comment_id).unwrap().creating_operation(),
        fixture
            .source
            .comment(comment_id)
            .unwrap()
            .creating_operation()
    );
    assert_eq!(
        restored.state_hash().unwrap(),
        fixture.source.state_hash().unwrap()
    );
}

#[test]
fn a_reply_and_a_resolve_through_commands_reach_the_other_replica() {
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    let replied = fixture
        .source
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendComment {
                comment_id,
                body: "second".into(),
                author: MetadataValue::Text("bob".into()),
            }],
        )
        .unwrap();
    assert_eq!(replied.patches, vec![Patch::CommentChanged { comment_id }]);
    assert!(replied.created.is_empty());
    let resolved = fixture
        .source
        .transact(
            TransactionMetadata::default(),
            &[Command::SetCommentStatus {
                comment_id,
                status: CommentStatus::Resolved,
            }],
        )
        .unwrap();
    assert_eq!(resolved.patches, vec![Patch::CommentChanged { comment_id }]);
    assert_eq!(
        fixture.source.comment_status(comment_id),
        Ok(CommentStatus::Resolved)
    );
    assert_eq!(
        fixture.source.comment(comment_id).unwrap().messages().len(),
        2
    );

    for change in [&replied.outbound_change, &resolved.outbound_change] {
        let applied = fixture.target.apply_change(change).unwrap();
        assert_eq!(applied.patches, vec![Patch::CommentChanged { comment_id }]);
    }
    assert_eq!(
        fixture.target.comment_status(comment_id),
        Ok(CommentStatus::Resolved)
    );
    assert_eq!(
        fixture.target.comment_messages(comment_id),
        fixture.source.comment_messages(comment_id)
    );
    assert_eq!(
        fixture.source.state_hash().unwrap(),
        fixture.target.state_hash().unwrap()
    );
}

#[test]
fn comment_commands_refuse_an_unknown_thread_and_an_empty_reply_without_mutation() {
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    let unknown = CommentId::from_bytes([0x5a; 16]);
    let refused = [
        Command::AppendComment {
            comment_id: unknown,
            body: "x".into(),
            author: MetadataValue::Text("bob".into()),
        },
        Command::AppendComment {
            comment_id,
            body: String::new(),
            author: MetadataValue::Text("bob".into()),
        },
        Command::SetCommentStatus {
            comment_id: unknown,
            status: CommentStatus::Resolved,
        },
    ];
    for command in refused {
        let before = fixture.source.state_hash().unwrap();
        assert_eq!(
            fixture
                .source
                .transact(TransactionMetadata::default(), &[command])
                .unwrap_err(),
            CollabError::InvalidRange
        );
        assert_eq!(fixture.source.state_hash().unwrap(), before);
    }
    assert_eq!(
        fixture.source.comment_status(unknown),
        Err(CollabError::InvalidRange)
    );
    assert_eq!(
        fixture.source.comment_messages(unknown),
        Err(CollabError::InvalidRange)
    );
    // The refusals burned no actor sequence: the next command commits.
    fixture
        .source
        .transact(
            TransactionMetadata::default(),
            &[Command::SetCommentStatus {
                comment_id,
                status: CommentStatus::Resolved,
            }],
        )
        .unwrap();
}

#[test]
fn a_thread_can_be_created_replied_to_and_resolved_in_one_transaction() {
    let mut fixture = thread_fixture();
    let text_id = fixture
        .source
        .comment(fixture.comment_id)
        .unwrap()
        .anchor()
        .start
        .text_id;
    let handle = fixture
        .source
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let step = fixture
        .source
        .execute(handle, collapsed_comment(text_id, 2))
        .unwrap();
    let CreatedIdentity::Comment(comment_id) = &step.created[0] else {
        panic!("the step creates a comment")
    };
    let comment_id = *comment_id;
    fixture
        .source
        .execute(
            handle,
            Command::AppendComment {
                comment_id,
                body: "same change".into(),
                author: MetadataValue::Text("bob".into()),
            },
        )
        .unwrap();
    fixture
        .source
        .execute(
            handle,
            Command::SetCommentStatus {
                comment_id,
                status: CommentStatus::Resolved,
            },
        )
        .unwrap();
    let committed = fixture.source.commit(handle).unwrap();
    assert_eq!(
        committed.created,
        vec![CreatedIdentity::Comment(comment_id)]
    );
    assert!(!committed.patches.is_empty());
    assert!(committed
        .patches
        .iter()
        .all(|patch| *patch == Patch::CommentChanged { comment_id }));
    let thread = fixture.source.comment(comment_id).unwrap();
    assert_eq!(thread.messages().len(), 2);
    assert_eq!(thread.status(), CommentStatus::Resolved);
    assert_eq!(thread.status_register().candidate_count(), 1);

    let applied = fixture
        .target
        .apply_change(&committed.outbound_change)
        .unwrap();
    assert_eq!(applied.patches, vec![Patch::CommentChanged { comment_id }]);
    assert_eq!(
        fixture.source.state_hash().unwrap(),
        fixture.target.state_hash().unwrap()
    );
}

#[test]
fn messages_are_displayed_in_a_causal_order_with_operation_id_ties() {
    // ADR-0024 rule K6. Canonical order is by OperationId; display order is Kahn's algorithm
    // with the least OperationId first among the ready messages.
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    // Reply F (actor …0f) follows the thread. Reply C (actor …0c) follows F, although its
    // OperationId is smaller. Replies D and E follow the thread and are concurrent with F and C.
    let (f_id, f) = raw_change(
        "0000000000000000000000000000000f",
        vec![fixture.created],
        vec![reply(comment_id, "f")],
    );
    let (_, c) = raw_change(
        "0000000000000000000000000000000c",
        vec![f_id],
        vec![reply(comment_id, "c")],
    );
    let (_, d) = raw_change(
        "0000000000000000000000000000000d",
        vec![fixture.created],
        vec![reply(comment_id, "d")],
    );
    let (_, e) = raw_change(
        "0000000000000000000000000000000e",
        vec![fixture.created],
        vec![reply(comment_id, "e")],
    );
    for change in [&f, &c, &d, &e] {
        fixture.source.apply_change(change).unwrap();
    }
    for change in [&e, &d, &f, &c] {
        fixture.target.apply_change(change).unwrap();
    }
    let bodies = |runtime: &DocumentRuntime| -> Vec<String> {
        runtime
            .comment_messages(comment_id)
            .unwrap()
            .into_iter()
            .map(|(_, message)| message.body)
            .collect()
    };
    // After the first message, the ready replies are D, E, and F; C becomes ready after F.
    assert_eq!(bodies(&fixture.source), vec!["first", "d", "e", "f", "c"]);
    assert_eq!(bodies(&fixture.target), bodies(&fixture.source));
    // The canonical thread keeps the messages by OperationId: the actors …0a, …0c, …0d, …0e, …0f.
    let canonical: Vec<String> = fixture
        .source
        .comment(comment_id)
        .unwrap()
        .messages()
        .iter()
        .map(|(_, message)| message.body.clone())
        .collect();
    assert_eq!(canonical, vec!["first", "c", "d", "e", "f"]);
}

fn naive_comment_messages(
    runtime: &DocumentRuntime,
    comment_id: CommentId,
) -> Vec<(OperationId, CommentMessage)> {
    let thread = runtime.comment(comment_id).unwrap();
    let causal = crate::causal::GraphCausalContext::new(runtime.graph());
    let messages = thread.messages();
    let order = crate::queries::kahn_least_first(messages.len(), |earlier, later| {
        causal.operation_happens_before(messages[earlier].0, messages[later].0)
    });
    order.into_iter().map(|idx| messages[idx].clone()).collect()
}

#[test]
fn comment_messages_on_800_multi_actor_replies_is_subquadratic_and_under_50ms() {
    let mut fixture = thread_fixture();
    let comment_id = fixture.comment_id;
    let actors = [
        "0000000000000000000000000000000a",
        "00000000000000000000000000000011",
        "00000000000000000000000000000022",
        "00000000000000000000000000000033",
    ];
    let mut actor_seq = [2_u64, 0, 0, 0];
    let mut actor_prev: [Option<ChangeId>; 4] = [Some(fixture.created), None, None, None];
    let mut frontier = vec![fixture.created];

    // Build 800 replies across 4 actors mixing alternating causal chains and concurrent 4-way
    // branches that periodically merge.
    let mut round = 0_usize;
    let mut total_replies = 0_usize;
    while total_replies < 800 {
        if round % 3 == 1 && total_replies + 4 <= 800 {
            let base_deps = frontier.clone();
            let mut branch_heads = Vec::with_capacity(4);
            for slot in 0..4 {
                actor_seq[slot] += 1;
                let mut deps = base_deps.clone();
                if let Some(prev) = actor_prev[slot] {
                    if !deps.contains(&prev) {
                        deps.push(prev);
                    }
                }
                deps.sort();
                deps.dedup();
                let body = ChangeBody::new(ChangeBodyInit {
                    document_id: DocumentId::default(),
                    scope_id: ScopeId::default(),
                    actor_id: actor(actors[slot]),
                    actor_sequence: actor_seq[slot],
                    dependencies: deps,
                    transaction_id: TransactionId::from_bytes([round as u8; 16]),
                    metadata: ChangeMetadata::default(),
                    operations: vec![reply(comment_id, &format!("r-{total_replies}"))],
                })
                .unwrap();
                let cid = body.change_id().unwrap();
                let bytes = body.canonical_bytes().unwrap();
                fixture
                    .source
                    .apply_change_silent_deferred_hash(&bytes)
                    .unwrap();
                actor_prev[slot] = Some(cid);
                branch_heads.push(cid);
                total_replies += 1;
            }
            frontier = branch_heads;
        } else {
            let slot = total_replies % 4;
            actor_seq[slot] += 1;
            let mut deps = frontier.clone();
            if let Some(prev) = actor_prev[slot] {
                if !deps.contains(&prev) {
                    deps.push(prev);
                }
            }
            deps.sort();
            deps.dedup();
            let body = ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor(actors[slot]),
                actor_sequence: actor_seq[slot],
                dependencies: deps,
                transaction_id: TransactionId::from_bytes([slot as u8; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![reply(comment_id, &format!("r-{total_replies}"))],
            })
            .unwrap();
            let cid = body.change_id().unwrap();
            let bytes = body.canonical_bytes().unwrap();
            fixture
                .source
                .apply_change_silent_deferred_hash(&bytes)
                .unwrap();
            actor_prev[slot] = Some(cid);
            frontier = vec![cid];
            total_replies += 1;
        }
        round += 1;
    }

    assert_eq!(
        fixture.source.comment(comment_id).unwrap().messages().len(),
        801
    );

    let started = std::time::Instant::now();
    let actual = fixture.source.comment_messages(comment_id).unwrap();
    let elapsed = started.elapsed();
    let dag_work = crate::queries::last_comment_message_dag_work();

    assert!(
        dag_work <= 800 * 4,
        "expected sparse DAG edge count <= 3200 on 800-reply 4-actor thread, got {dag_work}"
    );
    assert!(
        elapsed < std::time::Duration::from_millis(50),
        "expected comment_messages on 800 replies to complete in < 50ms in debug mode, took {elapsed:?}"
    );
    let expected = naive_comment_messages(&fixture.source, comment_id);
    assert_eq!(actual, expected);
}

#[test]
fn comment_messages_matches_naive_pairwise_specification_across_100_random_histories() {
    fn next_u64(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    let actor_pool = [
        "00000000000000000000000000000011",
        "00000000000000000000000000000019",
        "00000000000000000000000000000023",
        "00000000000000000000000000000037",
        "0000000000000000000000000000004b",
        "0000000000000000000000000000005d",
    ];

    for seed_idx in 0..100_u64 {
        let mut rng = 0x9e37_79b9_7f4a_7c15_u64 ^ seed_idx.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mut fixture = thread_fixture();
        let comment_id = fixture.comment_id;
        let actor_count = 2 + (next_u64(&mut rng) as usize % 5); // 2..=6 actors
        let change_count = 12 + (next_u64(&mut rng) as usize % 20); // 12..=31 changes
        let mut actor_seq = vec![0_u64; actor_count];
        let mut actor_prev: Vec<Option<ChangeId>> = vec![None; actor_count];
        let mut known_changes = vec![fixture.created];
        let mut change_blobs = Vec::with_capacity(change_count);

        for step in 0..change_count {
            let slot = (next_u64(&mut rng) as usize) % actor_count;
            actor_seq[slot] += 1;
            let mut deps = vec![fixture.created];
            if let Some(prev) = actor_prev[slot] {
                deps.push(prev);
            }
            let extra_deps = (next_u64(&mut rng) as usize) % 3;
            for _ in 0..extra_deps {
                let pick = (next_u64(&mut rng) as usize) % known_changes.len();
                deps.push(known_changes[pick]);
            }
            deps.sort();
            deps.dedup();

            // Include 1..=3 AppendComment operations inside the same change to exercise
            // intra-change multi-op ordering as well as cross-actor causality.
            let op_count = 1 + ((next_u64(&mut rng) as usize) % 3);
            let mut ops = Vec::with_capacity(op_count);
            for sub in 0..op_count {
                ops.push(reply(comment_id, &format!("s{seed_idx}-c{step}-o{sub}")));
            }

            let body = ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor(actor_pool[slot]),
                actor_sequence: actor_seq[slot],
                dependencies: deps,
                transaction_id: TransactionId::from_bytes([(step & 0xff) as u8; 16]),
                metadata: ChangeMetadata::default(),
                operations: ops,
            })
            .unwrap();
            let cid = body.change_id().unwrap();
            let bytes = body.canonical_bytes().unwrap();
            fixture
                .source
                .apply_change_silent_deferred_hash(&bytes)
                .unwrap();
            actor_prev[slot] = Some(cid);
            known_changes.push(cid);
            change_blobs.push(bytes);
        }

        // Deliver in a deterministic pseudo-random permutation (out-of-order) to target.
        let mut order: Vec<usize> = (0..change_blobs.len()).collect();
        for i in (1..order.len()).rev() {
            let j = (next_u64(&mut rng) as usize) % (i + 1);
            order.swap(i, j);
        }
        for idx in order {
            fixture
                .target
                .apply_change_silent_deferred_hash(&change_blobs[idx])
                .unwrap();
        }

        let expected = naive_comment_messages(&fixture.source, comment_id);
        let actual_source = fixture.source.comment_messages(comment_id).unwrap();
        let actual_target = fixture.target.comment_messages(comment_id).unwrap();
        assert_eq!(actual_source, expected, "seed {seed_idx} source mismatch");
        assert_eq!(actual_target, expected, "seed {seed_idx} target mismatch");

        if seed_idx % 10 == 0 {
            let snap_bytes = fixture
                .source
                .current_snapshot()
                .snapshot_blob_bytes()
                .unwrap();
            let restored = DocumentRuntime::from_snapshot(
                Snapshot::decode_canonical(&snap_bytes).unwrap(),
                actor("00000000000000000000000000000099"),
            )
            .unwrap();
            assert_eq!(
                restored.comment_messages(comment_id).unwrap(),
                expected,
                "seed {seed_idx} snapshot-restored mismatch"
            );
        }
    }
}
