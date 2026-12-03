//! RM4.6 P1 (RT1, ADR-0022 decision 2.3): explicit root text creation by operation 36, and the
//! causal text-creator rule for operations 32 to 35.
//!
//! A text operation requires the creator of its text (the operation 36 of a root text, or the 129
//! that owns it) in its causal past, or earlier in the same change. A creator that the change
//! declares is pending until it arrives (SPEC-002 section 5); a creator that the change does not
//! have in its past, or a text that no creator made, is a structural refusal on every receiver in
//! every delivery order. No text operation creates its text.

use super::*;
use collab_history::root_text_id_for_create;
use collab_snapshot::kernel::{ResourceIdentity, ResourceOwner};
use collab_snapshot::Snapshot;
use collab_types::{
    AnchorAssociation, AtomInterval, AtomRef, CollabError, MarkBoundaryMode, TextAnchor,
    TextDeleteAtoms, TextId, TextInsertRun, TextMarkSpan,
};

fn deliver(receiver: &mut DocumentRuntime, bytes: &[u8]) -> collab_types::Result<usize> {
    receiver
        .apply_change_deferred_hash(bytes)
        .map(|result| result.accepted_changes)
}

fn accepted_set(runtime: &DocumentRuntime) -> Vec<ChangeId> {
    runtime.graph().accepted().keys().copied().collect()
}

fn change_bytes(runtime: &DocumentRuntime, change: ChangeId) -> Vec<u8> {
    runtime
        .graph()
        .record(&change)
        .unwrap()
        .canonical_bytes()
        .to_vec()
}

/// The root text that a commit created.
fn created_root_text(result: &CommitResult) -> TextId {
    match result.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports exactly one root text, got {other:?}"),
    }
}

fn insert_op(text_id: TextId, text: &str) -> Operation {
    Operation::TextInsertRun(
        TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, text).unwrap(),
    )
}

fn delete_op(text_id: TextId, run_id: OperationId, count: u32) -> Operation {
    Operation::TextDeleteAtoms(TextDeleteAtoms {
        text_id,
        intervals: vec![AtomInterval {
            run_id,
            start_scalar: 0,
            scalar_count: count,
        }],
    })
}

fn mark_op(text_id: TextId) -> Operation {
    let anchor = |association| TextAnchor {
        text_id,
        left: AtomRef::Start,
        right: AtomRef::End,
        association,
    };
    Operation::TextMarkSpan(TextMarkSpan {
        text_id,
        start: anchor(AnchorAssociation::AfterConcurrent),
        end: anchor(AnchorAssociation::BeforeConcurrent),
        key: "core.bold".into(),
        value: MarkValue::Set(b(true)),
        boundary_mode: MarkBoundaryMode::Fixed,
        explicit_start_association: None,
        explicit_end_association: None,
    })
}

/// The three forged text operations of the reviewer attack, each on `text_id`.
fn forged_operations(text_id: TextId, run_id: OperationId) -> Vec<(&'static str, Operation)> {
    vec![
        ("InsertRun", insert_op(text_id, "forged")),
        ("DeleteAtoms", delete_op(text_id, run_id, 5)),
        ("MarkSpan", mark_op(text_id)),
    ]
}

fn is_structural(result: &collab_types::Result<usize>) -> bool {
    matches!(result, Err(CollabError::Structural(_)))
}

#[test]
fn create_root_text_creates_one_fresh_rich_root_text_with_a_derived_identity() {
    let mut runtime = runtime(0x11);
    let author = runtime.actor_id();
    let result = runtime
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let text_id = created_root_text(&result);
    let creating = OperationId::new(author, 1, 0).unwrap();
    assert_eq!(text_id, root_text_id_for_create(creating).unwrap());

    // One fresh RText, empty, root-owned, whose creator is the operation 36.
    assert_eq!(runtime.text(text_id).unwrap().visible_text(), "");
    let state = runtime.component_state().unwrap();
    assert_eq!(state.root_owned_resources().len(), 1);
    assert!(state
        .root_owned_resources()
        .contains(&ResourceIdentity::Text(text_id)));
    assert_eq!(
        state.owner(ResourceIdentity::Text(text_id)),
        Some(&ResourceOwner::ScopeRoot(runtime.scope_id()))
    );
    assert_eq!(
        runtime
            .current_snapshot()
            .component_kernel()
            .text_creation(text_id),
        Some(creating)
    );
    // The change holds exactly the operation 36 and its patch list is empty (an empty text shows
    // nothing).
    let record = runtime.graph().record(&result.change_id).unwrap();
    assert_eq!(record.body().operations(), &[Operation::RootTextCreate]);
    assert!(result.patches.is_empty());

    // A rich text takes the formatting marks that a plain owned text refuses.
    runtime
        .transact(
            TransactionMetadata::default(),
            &[
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "hello".into(),
                },
                Command::SetMark {
                    text_id,
                    start_scalar: 0,
                    end_scalar: 5,
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Fixed,
                },
            ],
        )
        .unwrap();
    assert_eq!(runtime.visible_text(text_id), "hello");

    // A second creation derives another identity, and a remote replica derives the same ones.
    let second = runtime
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let second_id = created_root_text(&second);
    assert_ne!(second_id, text_id);
    let mut replica = self::runtime(0x12);
    for change in runtime.graph().replay_order() {
        deliver(&mut replica, &change_bytes(&runtime, change)).unwrap();
    }
    assert_eq!(replica.visible_text(text_id), "hello");
    assert!(replica.text(second_id).is_some());
    assert_eq!(replica.state_hash().unwrap(), runtime.state_hash().unwrap());
}

#[test]
fn a_root_text_creation_in_a_step_transaction_reports_its_identity_and_names_it_next() {
    // Rule I4: the creating step reports the derived identity and the next step of the same
    // transaction names it.
    let mut runtime = runtime(0x13);
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let created = runtime.execute(handle, Command::CreateRootText).unwrap();
    let text_id = match created.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("the step reports the root text, got {other:?}"),
    };
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "one change".into(),
            },
        )
        .unwrap();
    let commit = runtime.commit(handle).unwrap();
    assert_eq!(commit.created, vec![CreatedIdentity::RootText(text_id)]);
    let record = runtime.graph().record(&commit.change_id).unwrap();
    assert_eq!(record.body().operations().len(), 2);
    assert_eq!(runtime.visible_text(text_id), "one change");
}

#[test]
fn seed_root_text_creates_and_fills_a_root_text_in_one_change() {
    let mut runtime = runtime(0x14);
    let result = runtime.seed_root_text("seeded").unwrap();
    let text_id = created_root_text(&result);
    assert_eq!(runtime.visible_text(text_id), "seeded");
    assert_eq!(
        runtime
            .graph()
            .record(&result.change_id)
            .unwrap()
            .body()
            .operations()
            .len(),
        2
    );
    assert!(matches!(
        runtime.seed_root_text(""),
        Err(CollabError::EmptyInsertRun)
    ));
}

#[test]
fn text_operations_on_an_unknown_text_never_create_it() {
    // No implicit creation (decision 2.3): a text operation on a text that no operation 36 or 129
    // made is refused, remotely and locally, and no text appears.
    let mut author = runtime(0x21);
    let unknown = TextId::from_bytes([0x77; 16]);
    let run = OperationId::new(ActorId::from_bytes([0x22; 16]), 1, 0).unwrap();
    for (name, operation) in forged_operations(unknown, run) {
        let forged = foreign_change(&author, 0x22, 1, Vec::new(), vec![operation]);
        let before = author.state_hash().unwrap();
        let result = deliver(&mut author, &forged);
        assert!(is_structural(&result), "{name}: {result:?}");
        assert!(author.text(unknown).is_none(), "{name}: no text appeared");
        assert_eq!(author.state_hash().unwrap(), before, "{name}");
        assert!(author
            .component_state()
            .unwrap()
            .root_owned_resources()
            .is_empty());
    }

    // Locally, every text command names a text that exists.
    let mut local = |command| author.transact(TransactionMetadata::default(), &[command]);
    assert!(matches!(
        local(Command::InsertText {
            text_id: unknown,
            scalar_index: 0,
            text: "x".into(),
        }),
        Err(CollabError::InvalidRange)
    ));
    assert!(matches!(
        local(Command::DeleteText {
            text_id: unknown,
            start_scalar: 0,
            end_scalar: 1,
        }),
        Err(CollabError::InvalidRange)
    ));
    assert!(matches!(
        local(Command::SetMark {
            text_id: unknown,
            start_scalar: 0,
            end_scalar: 1,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        }),
        Err(CollabError::InvalidRange)
    ));
    assert!(author.text(unknown).is_none());
    assert!(author.graph().accepted().is_empty());
    assert!(author
        .component_state()
        .unwrap()
        .root_owned_resources()
        .is_empty());
}

#[test]
fn forged_text_operations_on_a_predicted_owned_text_are_refused_in_every_delivery_order() {
    // The reviewer attack on RM4.5 (RT1). The owned TextId of a card is a pure function of the
    // OperationId of its 129, so a forger predicts it before the 129 exists. A text operation on
    // it that arrives first used to create a root text under that identity, and the legitimate 129
    // then collided with it on that replica only. Now the forged operation is refused identically
    // on every replica in every order, and the legitimate 129 is accepted everywhere.
    let mut author = runtime_with_card(0x31);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = change_bytes(&author, definitions);
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&created);
    let created_by = author.generic_component(component_id).unwrap().created_by();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    let typed = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: body,
                scalar_index: 0,
                text: "hello".into(),
            }],
        )
        .unwrap();
    let run = OperationId::new(author.actor_id(), 3, 0).unwrap();

    for (name, operation) in forged_operations(body, run) {
        // The forger depends on the definitions change only, so the 129 is concurrent with it.
        let forged = foreign_change(&author, 0x32, 1, vec![definitions], vec![operation]);
        // Three receivers: the creation first, the forgery first, and the forgery between the
        // creation and the first edit.
        let mut create_first = self::runtime(0x41);
        let mut forged_first = self::runtime(0x42);
        let mut forged_between = self::runtime(0x43);
        for receiver in [&mut create_first, &mut forged_first, &mut forged_between] {
            deliver(receiver, &definitions_bytes).unwrap();
        }
        deliver(&mut create_first, &created.outbound_change).unwrap();
        let after_create = deliver(&mut create_first, &forged);
        deliver(&mut create_first, &typed.outbound_change).unwrap();

        let before_create = deliver(&mut forged_first, &forged);
        assert_eq!(deliver(&mut forged_first, &created.outbound_change), Ok(1));
        deliver(&mut forged_first, &typed.outbound_change).unwrap();

        deliver(&mut forged_between, &created.outbound_change).unwrap();
        let between = deliver(&mut forged_between, &forged);
        deliver(&mut forged_between, &typed.outbound_change).unwrap();

        for (when, result) in [
            ("after the creation", &after_create),
            ("before the creation", &before_create),
            ("between the creation and the first edit", &between),
        ] {
            assert!(is_structural(result), "{name} {when}: {result:?}");
        }
        for replica in [&create_first, &forged_first, &forged_between] {
            assert_eq!(accepted_set(replica), accepted_set(&author), "{name}");
            assert_eq!(
                replica.state_hash().unwrap(),
                author.state_hash().unwrap(),
                "{name}: one state hash in every order"
            );
            assert_eq!(replica.visible_text(body), "hello", "{name}: no trace");
            assert!(
                replica.generic_component(component_id).is_some(),
                "{name}: the legitimate 129 is accepted everywhere"
            );
            assert!(
                replica
                    .component_state()
                    .unwrap()
                    .root_owned_resources()
                    .is_empty(),
                "{name}: the forgery made no root text"
            );
        }
    }
}

#[test]
fn forged_text_operation_on_a_predicted_root_text_is_refused_before_and_after_its_creation() {
    // The same attack on the predicted identity of an operation 36.
    let mut author = runtime(0x33);
    let created = author
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let root = created_root_text(&created);
    let typed = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: root,
                scalar_index: 0,
                text: "hello".into(),
            }],
        )
        .unwrap();
    let run = OperationId::new(author.actor_id(), 2, 0).unwrap();
    for (name, operation) in forged_operations(root, run) {
        // No dependency at all: the 36 is concurrent with the forged change.
        let forged = foreign_change(&author, 0x34, 1, Vec::new(), vec![operation]);
        let mut create_first = self::runtime(0x44);
        deliver(&mut create_first, &created.outbound_change).unwrap();
        let after = deliver(&mut create_first, &forged);
        deliver(&mut create_first, &typed.outbound_change).unwrap();

        let mut forged_first = self::runtime(0x45);
        let before = deliver(&mut forged_first, &forged);
        deliver(&mut forged_first, &created.outbound_change).unwrap();
        deliver(&mut forged_first, &typed.outbound_change).unwrap();

        assert!(is_structural(&after), "{name} after the 36: {after:?}");
        assert!(is_structural(&before), "{name} before the 36: {before:?}");
        assert_eq!(
            accepted_set(&create_first),
            accepted_set(&forged_first),
            "{name}"
        );
        assert_eq!(
            create_first.state_hash().unwrap(),
            forged_first.state_hash().unwrap(),
            "{name}"
        );
        assert_eq!(forged_first.visible_text(root), "hello", "{name}");
        assert_eq!(
            forged_first.state_hash().unwrap(),
            author.state_hash().unwrap(),
            "{name}: the receivers hold exactly the author's history"
        );
    }
}

#[test]
fn root_text_operation_requires_its_creator_in_the_causal_past() {
    let mut author = runtime(0x51);
    let created = author
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let root = created_root_text(&created);
    let creation = created.change_id;
    let run = OperationId::new(ActorId::from_bytes([0x52; 16]), 1, 0).unwrap();

    // A change that declares the creation as a dependency is pending until the creation arrives,
    // then accepted: the causal past is fixed by the change.
    let honest = foreign_change(
        &author,
        0x52,
        1,
        vec![creation],
        vec![insert_op(root, "ok")],
    );
    let mut late = runtime(0x53);
    assert_eq!(deliver(&mut late, &honest), Ok(0), "pending");
    assert_eq!(late.graph().pending().len(), 1);
    assert_eq!(deliver(&mut late, &created.outbound_change), Ok(2));
    assert_eq!(late.visible_text(root), "ok");
    assert!(late.graph().pending().is_empty());

    // A change that does not have the creation in its past is refused whether or not the receiver
    // holds the creation, in both delivery orders (decision 2.3).
    for (name, operation) in forged_operations(root, run) {
        let concurrent = foreign_change(&author, 0x54, 1, Vec::new(), vec![operation]);
        let mut holds_creation = runtime(0x55);
        deliver(&mut holds_creation, &created.outbound_change).unwrap();
        let known = deliver(&mut holds_creation, &concurrent);
        let mut lacks_creation = runtime(0x56);
        let unknown = deliver(&mut lacks_creation, &concurrent);
        assert!(
            is_structural(&known),
            "{name} with the creation known: {known:?}"
        );
        assert!(
            is_structural(&unknown),
            "{name} with the creation unknown: {unknown:?}"
        );
        assert!(holds_creation.graph().pending().is_empty(), "{name}");
        assert!(lacks_creation.graph().accepted().is_empty(), "{name}");
    }

    // A rich root text takes a formatting mark from a change that has the creation in its past.
    let late_forged = foreign_change(&author, 0x57, 1, vec![creation], vec![mark_op(root)]);
    let mut replica = runtime(0x58);
    deliver(&mut replica, &created.outbound_change).unwrap();
    assert_eq!(
        deliver(&mut replica, &late_forged),
        Ok(1),
        "a mark on a rich root text"
    );
}

#[test]
fn same_change_root_text_creation_orders_by_operation_index() {
    let author = runtime(0x61);
    let creating = OperationId::new(ActorId::from_bytes([0x62; 16]), 1, 0).unwrap();
    let root = root_text_id_for_create(creating).unwrap();

    // The 36 at index 0 and the insert at index 1: accepted, and the text holds the insert.
    let ordered = foreign_change(
        &author,
        0x62,
        1,
        Vec::new(),
        vec![Operation::RootTextCreate, insert_op(root, "x")],
    );
    let mut accepted = runtime(0x63);
    assert_eq!(deliver(&mut accepted, &ordered), Ok(1));
    assert_eq!(accepted.visible_text(root), "x");

    // The insert at index 0 names a text whose 36 sits at a higher index of the same change: the
    // whole change is refused (rule O3), and nothing of it stays.
    let creating = OperationId::new(ActorId::from_bytes([0x64; 16]), 1, 1).unwrap();
    let later_root = root_text_id_for_create(creating).unwrap();
    let inverted = foreign_change(
        &author,
        0x64,
        1,
        Vec::new(),
        vec![insert_op(later_root, "x"), Operation::RootTextCreate],
    );
    let mut refused = runtime(0x65);
    let result = deliver(&mut refused, &inverted);
    assert!(is_structural(&result), "{result:?}");
    assert!(refused.text(later_root).is_none());
    assert!(refused.graph().accepted().is_empty());
    assert!(refused
        .component_state()
        .unwrap()
        .root_owned_resources()
        .is_empty());
}

#[test]
fn owned_text_insert_and_delete_require_the_owning_129_in_the_causal_past() {
    // Operation 34 on an owned text keeps its test in predecessors.rs; operations 32 and 33 follow
    // the same rule through the general text-creator check.
    let mut author = runtime_with_card(0x71);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&created);
    let created_by = author.generic_component(component_id).unwrap().created_by();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    let definitions_bytes = change_bytes(&author, definitions);
    let run = OperationId::new(author.actor_id(), 3, 0).unwrap();
    for (name, operation) in forged_operations(body, run)
        .into_iter()
        .filter(|(name, _)| *name != "MarkSpan")
    {
        let concurrent = foreign_change(&author, 0x72, 1, vec![definitions], vec![operation]);
        let mut replica = runtime(0x73);
        deliver(&mut replica, &definitions_bytes).unwrap();
        deliver(&mut replica, &created.outbound_change).unwrap();
        let result = deliver(&mut replica, &concurrent);
        assert!(is_structural(&result), "{name}: {result:?}");
        assert_eq!(replica.visible_text(body), "");
    }
    // The legitimate edit, which declares the 129 through its dependencies, is accepted.
    let honest = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: body,
                scalar_index: 0,
                text: "abc".into(),
            }],
        )
        .unwrap();
    let mut replica = runtime(0x74);
    deliver(&mut replica, &definitions_bytes).unwrap();
    deliver(&mut replica, &created.outbound_change).unwrap();
    assert_eq!(deliver(&mut replica, &honest.outbound_change), Ok(1));
    assert_eq!(replica.visible_text(body), "abc");
}

#[test]
fn root_texts_survive_a_snapshot_and_the_restored_runtime_keeps_the_rule() {
    let mut author = runtime(0x81);
    let first = author.seed_root_text("kept").unwrap();
    let root = created_root_text(&first);
    let blob = author.current_snapshot().snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    assert_eq!(
        decoded.component_kernel().text_creation(root),
        author
            .current_snapshot()
            .component_kernel()
            .text_creation(root)
    );
    let mut restored =
        DocumentRuntime::from_snapshot(decoded, ActorId::from_bytes([0x82; 16])).unwrap();
    assert_eq!(restored.visible_text(root), "kept");
    assert_eq!(restored.state_hash().unwrap(), author.state_hash().unwrap());

    // The restored runtime edits the root text and creates another.
    let edit = restored
        .transact(
            TransactionMetadata::default(),
            &[
                Command::InsertText {
                    text_id: root,
                    scalar_index: 4,
                    text: "!".into(),
                },
                Command::CreateRootText,
            ],
        )
        .unwrap();
    assert_eq!(restored.visible_text(root), "kept!");
    assert_eq!(deliver(&mut author, &edit.outbound_change), Ok(1));
    assert_eq!(author.state_hash().unwrap(), restored.state_hash().unwrap());

    // A forged operation on the compacted creation is refused on the restored runtime as well: the
    // 36 is part of the compacted history, not of the forger's past.
    let forged = foreign_change(
        &restored,
        0x83,
        1,
        Vec::new(),
        vec![insert_op(root, "forged")],
    );
    let mut compacted = restored.clone();
    compacted.compact_proven_history().unwrap();
    for receiver in [&mut restored, &mut compacted] {
        let result = deliver(receiver, &forged);
        assert!(is_structural(&result), "{result:?}");
    }
    assert_eq!(
        restored.state_hash().unwrap(),
        compacted.state_hash().unwrap()
    );
}

#[test]
fn accepted_replay_order_with_root_texts_replays_on_a_fresh_replica() {
    // The causal rule is decided by the change, so the replay of an accepted graph in its replay
    // order succeeds on a fresh replica. Two actors create and edit root texts concurrently.
    let mut left = runtime(0x91);
    let left_root = created_root_text(&left.seed_root_text("left").unwrap());
    let mut right = runtime(0x92);
    let right_root = created_root_text(&right.seed_root_text("right").unwrap());
    for id in right.graph().accepted().keys().copied().collect::<Vec<_>>() {
        deliver(&mut left, &change_bytes(&right, id)).unwrap();
    }
    for id in left.graph().accepted().keys().copied().collect::<Vec<_>>() {
        deliver(&mut right, &change_bytes(&left, id)).unwrap();
    }
    left.transact(
        TransactionMetadata::default(),
        &[Command::InsertText {
            text_id: right_root,
            scalar_index: 5,
            text: "+L".into(),
        }],
    )
    .unwrap();
    right
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: left_root,
                scalar_index: 4,
                text: "+R".into(),
            }],
        )
        .unwrap();
    for id in right.graph().accepted().keys().copied().collect::<Vec<_>>() {
        deliver(&mut left, &change_bytes(&right, id)).unwrap();
    }
    for id in left.graph().accepted().keys().copied().collect::<Vec<_>>() {
        deliver(&mut right, &change_bytes(&left, id)).unwrap();
    }
    assert_eq!(left.state_hash().unwrap(), right.state_hash().unwrap());
    assert_eq!(left.visible_text(left_root), "left+R");
    assert_eq!(left.visible_text(right_root), "right+L");

    let mut fresh = runtime(0x93);
    for id in left.graph().replay_order() {
        assert_eq!(
            deliver(&mut fresh, &change_bytes(&left, id)),
            Ok(1),
            "every change of the replay order is accepted on a fresh replica"
        );
    }
    assert_eq!(accepted_set(&fresh), accepted_set(&left));
    assert_eq!(fresh.state_hash().unwrap(), left.state_hash().unwrap());
}

#[test]
fn root_text_creation_is_not_undoable_but_an_insert_into_a_root_text_is() {
    let mut runtime = runtime(0xa1);
    let created = runtime
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let root = created_root_text(&created);
    assert!(matches!(
        runtime.undo_change(created.change_id, TransactionMetadata::default()),
        Err(CollabError::UnsupportedUndo(_))
    ));
    let typed = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: root,
                scalar_index: 0,
                text: "undo me".into(),
            }],
        )
        .unwrap();
    runtime
        .undo_change(typed.change_id, TransactionMetadata::default())
        .unwrap();
    assert_eq!(runtime.visible_text(root), "");
}
