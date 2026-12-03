//! Runtime tests: undo (RM4.2 item 1 split).

use super::*;
use crate::document::DocumentRuntime;
use collab_history::ChangeBody;
use collab_types::{ActorId, Operation};

#[test]
fn selective_undo_deletes_only_inserted_atoms_and_preserves_later_work() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let human = actor("00000000000000000000000000000001");
    let ai_actor = actor("00000000000000000000000000000002");
    let remote_actor = actor("00000000000000000000000000000003");
    let mut runtime = DocumentRuntime::new(document_id, scope_id, human);
    let text_id = seed_root(&mut runtime, "Hello ");

    runtime.set_actor(ai_actor);
    let ai_edit = runtime
        .transact(
            TransactionMetadata {
                origin: "ai".into(),
                agent_run_id: Some("run-1".into()),
                intent_label: Some("draft block".into()),
                ..TransactionMetadata::default()
            },
            &[Command::InsertText {
                text_id,
                scalar_index: 6,
                text: "AI".into(),
            }],
        )
        .unwrap();

    runtime.set_actor(remote_actor);
    runtime
        .transact(
            TransactionMetadata {
                origin: "remote".into(),
                ..TransactionMetadata::default()
            },
            &[Command::InsertText {
                text_id,
                scalar_index: 8,
                text: "!".into(),
            }],
        )
        .unwrap();
    assert_eq!(runtime.visible_text(text_id), "Hello AI!");

    runtime.set_actor(human);
    let undo = runtime
        .undo_change(
            ai_edit.change_id,
            TransactionMetadata {
                origin: "undo".into(),
                undoable: false,
                intent_label: Some("undo AI edit".into()),
                ..TransactionMetadata::default()
            },
        )
        .unwrap();

    assert_eq!(runtime.visible_text(text_id), "Hello !");
    assert_eq!(
        undo.patches,
        vec![Patch::TextDeleted {
            text_id,
            range: Utf16Range::new(6, 2),
        }]
    );
    let undo_body = ChangeBody::decode_canonical(&undo.outbound_change).unwrap();
    assert_eq!(undo_body.actor_id(), human);
    assert_eq!(undo_body.actor_sequence(), 2);
    assert_eq!(undo_body.operations().len(), 1);
    let Operation::TextDeleteAtoms(delete) = &undo_body.operations()[0] else {
        panic!("undo must emit delete atoms");
    };
    assert_eq!(delete.text_id, text_id);
    assert_eq!(delete.intervals.len(), 1);
    assert_eq!(
        delete.intervals[0].run_id,
        OperationId::new(ai_actor, 1, 0).unwrap()
    );
    assert_eq!(delete.intervals[0].start_scalar, 0);
    assert_eq!(delete.intervals[0].scalar_count, 2);
}

#[test]
fn selective_undo_converges_with_concurrent_remote_insert_inside_target_run() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let human = actor("00000000000000000000000000000001");
    let ai_actor = actor("00000000000000000000000000000002");
    let remote_actor = actor("00000000000000000000000000000003");
    let observer = actor("00000000000000000000000000000004");
    let mut source = DocumentRuntime::new(document_id, scope_id, human);
    let seed = source.seed_root_text("[]").unwrap();
    let text_id = created_root_text_of(&seed);
    source.set_actor(ai_actor);
    let ai_edit = source
        .transact(
            TransactionMetadata {
                origin: "ai".into(),
                agent_run_id: Some("run-1".into()),
                ..TransactionMetadata::default()
            },
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "AI".into(),
            }],
        )
        .unwrap();

    let mut undo_author = DocumentRuntime::new(document_id, scope_id, human);
    undo_author.apply_change(&seed.outbound_change).unwrap();
    undo_author.apply_change(&ai_edit.outbound_change).unwrap();
    let undo = undo_author
        .undo_change(
            ai_edit.change_id,
            TransactionMetadata {
                origin: "undo".into(),
                undoable: false,
                ..TransactionMetadata::default()
            },
        )
        .unwrap();

    let mut remote_author = DocumentRuntime::new(document_id, scope_id, remote_actor);
    remote_author.apply_change(&seed.outbound_change).unwrap();
    remote_author
        .apply_change(&ai_edit.outbound_change)
        .unwrap();
    let remote = remote_author
        .transact(
            TransactionMetadata {
                origin: "remote".into(),
                ..TransactionMetadata::default()
            },
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "!".into(),
            }],
        )
        .unwrap();
    assert_eq!(remote_author.visible_text(text_id), "[A!I]");

    let mut undo_then_remote = DocumentRuntime::new(document_id, scope_id, observer);
    undo_then_remote
        .apply_change(&seed.outbound_change)
        .unwrap();
    undo_then_remote
        .apply_change(&ai_edit.outbound_change)
        .unwrap();
    undo_then_remote
        .apply_change(&undo.outbound_change)
        .unwrap();
    undo_then_remote
        .apply_change(&remote.outbound_change)
        .unwrap();

    let mut remote_then_undo = DocumentRuntime::new(document_id, scope_id, observer);
    remote_then_undo
        .apply_change(&seed.outbound_change)
        .unwrap();
    remote_then_undo
        .apply_change(&ai_edit.outbound_change)
        .unwrap();
    remote_then_undo
        .apply_change(&remote.outbound_change)
        .unwrap();
    remote_then_undo
        .apply_change(&undo.outbound_change)
        .unwrap();

    assert_eq!(undo_then_remote.visible_text(text_id), "[!]");
    assert_eq!(remote_then_undo.visible_text(text_id), "[!]");
    assert_eq!(
        undo_then_remote.state_hash().unwrap(),
        remote_then_undo.state_hash().unwrap()
    );
}

#[test]
fn unsupported_undo_target_is_rejected_without_mutation() {
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let text_id = seed_root(&mut runtime, "ab");
    let deletion = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 1,
            }],
        )
        .unwrap();
    assert_eq!(runtime.visible_text(text_id), "b");

    let error = runtime
        .undo_change(deletion.change_id, TransactionMetadata::default())
        .unwrap_err();
    assert!(matches!(error, CollabError::UnsupportedUndo(_)));
    assert_eq!(runtime.visible_text(text_id), "b");

    let next = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "c".into(),
            }],
        )
        .unwrap();
    let body = ChangeBody::decode_canonical(&next.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 3);
    assert_eq!(runtime.visible_text(text_id), "bc");
}

#[test]
fn undo_of_a_compacted_change_fails_typed() {
    let document_id = DocumentId::from_bytes([117; 16]);
    let scope_id = ScopeId::from_bytes([118; 16]);
    let mut runtime = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([120; 16]));
    let commit = runtime.seed_root_text("gone").unwrap();
    runtime.compact_proven_history().unwrap();
    let error = runtime
        .undo_change(commit.change_id, TransactionMetadata::default())
        .unwrap_err();
    assert_eq!(error, CollabError::UnknownChange);
}
