//! Runtime tests: text (RM4.2 item 1 split).

use super::*;
use crate::document::DocumentRuntime;
use collab_history::{ChangeBody, ChangeBodyInit};
use collab_types::{AtomInterval, CanonicalValue, Operation, TextDeleteAtoms};

#[test]
fn fixed_mark_excludes_boundary_inserts() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "ab");
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id,
                start_scalar: 0,
                end_scalar: 2,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();
    runtime
        .transact(
            TransactionMetadata::default(),
            &[
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "L".into(),
                },
                Command::InsertText {
                    text_id,
                    scalar_index: 3,
                    text: "R".into(),
                },
            ],
        )
        .unwrap();
    let ranges = runtime.projected_mark_ranges(text_id, "core.bold").unwrap();
    assert_eq!(runtime.visible_text(text_id), "LabR");
    assert_eq!(ranges, vec![(1, 3, CanonicalValue::Bool(true))]);
}

#[test]
fn delete_of_unobserved_concurrent_insert_is_rejected_atomically() {
    let mut base = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut base, "ab");

    let mut inserter = base.clone();
    let insert_actor = actor("0000000000000000000000000000000a");
    inserter.set_actor(insert_actor);
    let insert = inserter
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "X".into(),
            }],
        )
        .unwrap();
    let inserted_run = OperationId::new(insert_actor, 1, 0).unwrap();
    let delete_actor = actor("0000000000000000000000000000000b");
    let malicious = ChangeBody::new(ChangeBodyInit {
        document_id: base.document_id(),
        scope_id: base.scope_id(),
        actor_id: delete_actor,
        actor_sequence: 1,
        dependencies: base.graph().version().heads.into_iter().collect(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: inserted_run,
                start_scalar: 0,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let malicious_bytes = malicious.canonical_bytes().unwrap();

    let mut replica = base.clone();
    replica.apply_change(&insert.outbound_change).unwrap();
    assert_eq!(replica.visible_text(text_id), "aXb");
    assert!(replica.apply_change(&malicious_bytes).is_err());
    assert_eq!(replica.visible_text(text_id), "aXb");
    assert_eq!(replica.graph().accepted().len(), 2);
}

/// Text-state clones per transaction (RM4.2 item 4, replaced by RM4.6 P3, BK5). RM4.2 pinned the
/// numbers it measured: an unowned text paid one clone on its first touch and none after it
/// ([1, 0, 0, 0, 0]), and a block-owned text paid one clone on the first command and three on every
/// later command, because the overlay copied the whole document's text states (component_state ->
/// to_cow_map -> base.clone()); that pin said RM4.6 owns the copy. The copy is gone: lowering reads
/// the lifecycle of the owner from the maintained reducer, so no whole state is derived and no base
/// map is cloned. The bound is now one clone per touched text per transaction, for root and
/// block-owned texts alike, so a block-owned text pays [1, 0, 0] and not [1, 3, 3]. The test fails on
/// any other count.
#[test]
fn text_state_clone_counts_are_bounded_by_one_per_touched_text() {
    use collab_text::{reset_text_state_clones, text_state_clones};
    let document = DocumentId::default();
    let scope = ScopeId::default();
    let insert = |text_id, text: &str| Command::InsertText {
        text_id,
        scalar_index: 0,
        text: text.into(),
    };

    let mut unowned =
        DocumentRuntime::new(document, scope, actor("0000000000000000000000000000000a"));
    let a = seed_root(&mut unowned, "base");
    let b = seed_root(&mut unowned, "other");
    let handle = unowned
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let mut on_a = Vec::new();
    for _ in 0..5 {
        reset_text_state_clones();
        unowned.execute(handle, insert(a, "x")).unwrap();
        on_a.push(text_state_clones());
    }
    reset_text_state_clones();
    unowned.execute(handle, insert(b, "y")).unwrap();
    assert_eq!(
        on_a,
        vec![1, 0, 0, 0, 0],
        "unowned text A: one clone on first touch, none after"
    );
    assert_eq!(
        text_state_clones(),
        1,
        "untouched unowned text B: one clone on its first touch"
    );
    unowned.abort(handle).unwrap();

    let mut owned =
        DocumentRuntime::new(document, scope, actor("0000000000000000000000000000000a"));
    // The paragraph's owned text is derived by the runtime (ADR-0022 decision 2.1), so the block is
    // committed first and its text identity is read from the commit result.
    let created = owned.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let block_text = match created.created.as_slice() {
        [CreatedIdentity::Component(_), CreatedIdentity::Text(text)] => *text,
        other => panic!("a text block creation reports component and text, got {other:?}"),
    };
    owned
        .transact(
            TransactionMetadata::default(),
            &[insert(block_text, "base")],
        )
        .unwrap();
    seed_root(&mut owned, "other");
    let handle = owned
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let mut block_owned = Vec::new();
    for _ in 0..3 {
        reset_text_state_clones();
        owned.execute(handle, insert(block_text, "x")).unwrap();
        block_owned.push(text_state_clones());
    }
    assert_eq!(
        block_owned,
        vec![1, 0, 0],
        "block-owned text A: one clone on the first command and none after it (RM4.6 P3)"
    );
    // The commit installs the overlay that the commands built, so the whole transaction clones the
    // touched text once.
    reset_text_state_clones();
    owned.commit_deferred_hash(handle).unwrap();
    assert_eq!(
        text_state_clones(),
        0,
        "the commit installs the transaction overlay and clones nothing"
    );
}

/// Failure detected (RM4.2 failure 4.4): a remote text operation against a text the replica
/// does not hold is refused, but materialization inserted an empty entry for that text before
/// validating the operation, so the refusal left the entry behind. The test fails if a refused
/// operation adds a text entry or changes the state hash, through `apply_change` and through
/// the silent record batch.
#[test]
fn refused_delete_of_unknown_text_leaves_no_entry_through_apply_and_silent_batch() {
    let document = DocumentId::default();
    let scope = ScopeId::default();
    let unknown = TextId::from_bytes([77; 16]);
    let writer = actor("0000000000000000000000000000000c");
    let body = ChangeBody::new(ChangeBodyInit {
        document_id: document,
        scope_id: scope,
        actor_id: writer,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id: unknown,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(writer, 1, 0).unwrap(),
                start_scalar: 0,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let bytes = body.canonical_bytes().unwrap();

    let mut runtime =
        DocumentRuntime::new(document, scope, actor("0000000000000000000000000000000a"));
    let hash_before = runtime.state_hash().unwrap();
    assert!(runtime.apply_change(&bytes).is_err());
    assert!(
        !runtime.texts.as_map().contains_key(&unknown),
        "a refused delete must not leave an empty entry for the unknown text (apply_change)"
    );
    assert_eq!(runtime.state_hash().unwrap(), hash_before);

    let record = std::sync::Arc::new(collab_history::ChangeRecord::from_body(body).unwrap());
    let mut batch = runtime.begin_silent_record_batch();
    assert!(batch.apply(record).is_err());
    drop(batch);
    assert!(
        !runtime.texts.as_map().contains_key(&unknown),
        "a refused delete must not leave an empty entry for the unknown text (silent batch)"
    );
    assert_eq!(runtime.state_hash().unwrap(), hash_before);
}

/// Failure detected (RM4.2 items 4 and 14): a change whose insert carries invalid UTF-8 is
/// refused with the InvalidUtf8 class when the change is built, before any replica state is
/// touched. The apply-time check in collab-text is a second line of defense that the public
/// change path cannot reach. The test fails if the class changes.
#[test]
fn invalid_utf8_insert_is_refused_with_its_class_at_construction() {
    let text_id = TextId::from_bytes([78; 16]);
    let writer = actor("0000000000000000000000000000000d");
    let anchor = collab_text::ProductionTextState::new(text_id)
        .anchor_at(0, collab_types::AnchorAssociation::AfterConcurrent)
        .unwrap();
    let error = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: writer,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::TextInsertRun(collab_types::TextInsertRun {
            text_id,
            left_origin: anchor.left,
            right_origin: anchor.right,
            utf8: vec![0xff, 0xfe],
        })],
    })
    .unwrap_err();
    assert!(
        matches!(error, CollabError::InvalidUtf8),
        "invalid UTF-8 must be refused as InvalidUtf8, got {error:?}"
    );
}

/// Failure detected (RM4.2 failure 4.4): an insert whose left origin names an atom of a run
/// the unknown text never held is refused when it is applied. Materialization inserted an
/// empty entry for the text before the refusal, so the entry stayed behind. The test fails if
/// the refused insert adds a text entry or changes the state hash.
#[test]
fn refused_insert_into_unknown_text_leaves_no_entry() {
    let document = DocumentId::default();
    let scope = ScopeId::default();
    let text_id = TextId::from_bytes([79; 16]);
    let writer = actor("0000000000000000000000000000000e");
    let missing_run = OperationId::new(writer, 9, 0).unwrap();
    let body = ChangeBody::new(ChangeBodyInit {
        document_id: document,
        scope_id: scope,
        actor_id: writer,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::TextInsertRun(collab_types::TextInsertRun {
            text_id,
            left_origin: collab_types::AtomRef::Atom(collab_types::AtomId {
                run_id: missing_run,
                scalar_offset: 0,
            }),
            right_origin: collab_types::AtomRef::End,
            utf8: b"x".to_vec(),
        })],
    })
    .unwrap();
    let bytes = body.canonical_bytes().unwrap();
    let mut runtime =
        DocumentRuntime::new(document, scope, actor("0000000000000000000000000000000a"));
    let hash_before = runtime.state_hash().unwrap();
    assert!(runtime.apply_change(&bytes).is_err());
    assert!(
        !runtime.texts.as_map().contains_key(&text_id),
        "a refused insert must not leave an empty entry for the unknown text"
    );
    assert_eq!(runtime.state_hash().unwrap(), hash_before);
}
