//! Runtime tests: transactions (RM4.2 item 1 split).

use super::*;
use crate::document::DocumentRuntime;
use collab_history::{ChangeBody, ChangeBodyInit};
use collab_types::{ActorId, AtomInterval, CanonicalValue, Operation, TextDeleteAtoms};

#[test]
fn presence_anchor_reads_follow_concurrent_edits_without_mutating_either_replica() {
    use collab_codec::{decode_canonical, CborValue};
    use collab_history::{
        decode_read_batch_view, decode_text_anchor, encode_read_query, ReadQuery,
    };
    use collab_types::AnchorAssociation::{AfterConcurrent, BeforeConcurrent};

    let replica = |id| {
        DocumentRuntime::new(
            DocumentId::default(),
            ScopeId::default(),
            ActorId::from_bytes([id; 16]),
        )
    };
    let mut a = replica(1);
    let mut b = replica(2);
    let base = a.seed_root_text("A😀B").unwrap();
    let text_id = created_root_text_of(&base);
    b.apply_change(&base.outbound_change).unwrap();
    let before = a.state_hash().unwrap();
    let capture = |association| ReadQuery::AnchorAt {
        text_id,
        scalar_index: 2,
        association,
    };
    let query = |queries| encode_read_query(&ReadQuery::ReadBatch { queries }).unwrap();
    let captured = a
        .read(&query(vec![
            capture(BeforeConcurrent),
            capture(AfterConcurrent),
        ]))
        .unwrap();
    let anchors: Vec<_> = decode_read_batch_view(&captured)
        .unwrap()
        .0
        .into_iter()
        .map(|entry| {
            let CborValue::Bytes(raw) = decode_canonical(&entry).unwrap() else {
                panic!("missing anchor")
            };
            decode_text_anchor(1, &raw).unwrap()
        })
        .collect();
    assert_eq!(
        anchors[1],
        a.anchor_at(text_id, 2, AfterConcurrent).unwrap()
    );
    assert_eq!(a.state_hash().unwrap(), before);
    assert_eq!(
        a.read_query(&ReadQuery::AnchorAt {
            text_id,
            scalar_index: 4,
            association: AfterConcurrent
        }),
        Err(CollabError::InvalidRange)
    );

    let insert = a
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "🌍".into(),
            }],
        )
        .unwrap();
    let delete = b
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 1,
            }],
        )
        .unwrap();
    let early = a.anchor_at(text_id, 3, AfterConcurrent).unwrap();
    let resolve = query(vec![
        ReadQuery::ResolveAnchor(anchors[0]),
        ReadQuery::ResolveAnchor(early),
        ReadQuery::ResolveAnchor(anchors[1]),
    ]);
    let positions = |runtime: &DocumentRuntime| {
        let hash = runtime.state_hash().unwrap();
        let views = decode_read_batch_view(&runtime.read(&resolve).unwrap()).unwrap();
        assert_eq!(runtime.state_hash().unwrap(), hash);
        views
            .0
            .iter()
            .map(|raw| decode_canonical(raw).unwrap())
            .collect::<Vec<_>>()
    };
    // B has not received the insertion yet. Only the middle anchor depends on it.
    assert_eq!(
        positions(&b),
        [CborValue::Int(1), CborValue::Null, CborValue::Int(1)]
    );
    a.apply_change(&delete.outbound_change).unwrap();
    b.apply_change(&insert.outbound_change).unwrap();
    assert_eq!(a.visible_text(text_id), "😀🌍B");
    assert_eq!(a.state_hash().unwrap(), b.state_hash().unwrap());
    assert_eq!(
        positions(&a),
        [CborValue::Int(1), CborValue::Int(2), CborValue::Int(2)]
    );
    assert_eq!(positions(&a), positions(&b));
}

#[test]
fn local_commit_returns_projection_patches_with_utf16_ranges() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "A😀B");

    let insert = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "Z".into(),
            }],
        )
        .unwrap();
    assert_eq!(
        insert.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(3, 1),
            text: "Z".into(),
        }]
    );
    assert_eq!(apply_text_patches("A😀B".into(), &insert.patches), "A😀ZB");

    let delete = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id,
                start_scalar: 1,
                end_scalar: 3,
            }],
        )
        .unwrap();
    assert_eq!(
        delete.patches,
        vec![Patch::TextDeleted {
            text_id,
            range: Utf16Range::new(1, 3),
        }]
    );
    assert_eq!(apply_text_patches("A😀ZB".into(), &delete.patches), "AB");
}

#[test]
fn fork_replacement_removes_stale_candidate_sources() {
    let document_id = DocumentId::from_bytes([0x41; 16]);
    let scope_id = ScopeId::from_bytes([0x42; 16]);
    let fork_actor = actor("00000000000000000000000000000044");
    let mut base = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut base);
    let dependencies = base.graph.canonical_dependencies_for_actor(fork_actor);
    let make_fork = |nonce| {
        let body = ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id: fork_actor,
            actor_sequence: 1,
            dependencies: dependencies.clone(),
            transaction_id: TransactionId::from_bytes([nonce; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![cell_write_operation(dataset_id, "row", "score", 9)],
        })
        .unwrap();
        (body.change_id().unwrap(), body.canonical_bytes().unwrap())
    };
    let first = make_fork(1);
    let second = make_fork(2);
    let (low, high) = if first.0 < second.0 {
        (first, second)
    } else {
        (second, first)
    };

    let blob = base.current_snapshot().snapshot_blob_bytes().unwrap();
    let mut restored = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&blob).unwrap(),
        actor("00000000000000000000000000000045"),
    )
    .unwrap();
    restored.apply_change(&high.1).unwrap();
    let _ = restored.current_snapshot().snapshot_blob_bytes().unwrap();
    restored.apply_change(&low.1).unwrap();

    assert_eq!(
        restored.graph.change_id_for_actor_clock(fork_actor, 1),
        Some(low.0)
    );
    assert!(restored.graph.quarantined().contains(&high.0));
    assert_eq!(
        restored
            .dataset(dataset_id)
            .unwrap()
            .visible_cell("row", "score"),
        Some(DatasetCellValue::Int(9))
    );
    assert_incremental_encoding_matches_rebuild(&restored);

    let current = restored.current_snapshot();
    assert_eq!(current.actor_clock().get(&(fork_actor, 1)), Some(&low.0));
    let journal = restored.dependency_journal.lock();
    assert!(journal.pending.is_empty());
    assert!(journal.edges.contains_key(&low.0));
    assert!(!journal.edges.contains_key(&high.0));
    drop(journal);

    let encoded = current.snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&encoded).unwrap();
    let round_trip =
        DocumentRuntime::from_snapshot(decoded, actor("00000000000000000000000000000046")).unwrap();
    assert_eq!(
        round_trip.state_hash().unwrap(),
        restored.state_hash().unwrap()
    );
}

#[test]
fn execute_failed_command_leaves_transaction_usable() {
    // In-place execute must roll back a failed command's working entries so
    // the transaction stays usable (the direct begin/execute/commit path,
    // which transact's abort-on-error does not exercise).
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "abc");
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime
        .execute(handle, runtime.dataset_command(&dataset_fields()))
        .unwrap();
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "X".into(),
            },
        )
        .unwrap();
    // A view over a dataset that does not exist fails inside apply (rule C5; RM4.5 R2c: a host can
    // no longer repeat a component identity, because identities are derived); the working state
    // must be left intact so the transaction can continue.
    let failed = runtime.execute(handle, command_refused_during_apply(runtime.scope_id()));
    assert!(failed.is_err());
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 4,
                text: "Y".into(),
            },
        )
        .unwrap();
    let committed = runtime.commit(handle).unwrap();
    assert_eq!(runtime.visible_text(text_id), "abcXY");
    assert!(!committed.outbound_change.is_empty());
}

/// Failure detected (RM4.2 sub-slice task 3, item 4): the local `execute` path rolls back
/// a failed command's working entries, but no test had a command that fails during apply
/// rather than during lowering. A mark with an empty key lowers without a key check and is
/// refused by `apply_mark_span` before any write, so it is such a command. The failed
/// command must leave the text and the commit identical to a transaction that never issued
/// it, and the transaction must stay usable.
#[test]
fn mark_refused_during_apply_leaves_the_transaction_as_if_never_issued() {
    let writer = actor("00000000000000000000000000000001");

    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), writer);
    let text_id = seed_root(&mut runtime, "abc");
    let mark = Command::SetMark {
        text_id,
        start_scalar: 0,
        end_scalar: 2,
        key: String::new(),
        value: CanonicalValue::Bool(true),
        boundary_mode: collab_types::MarkBoundaryMode::Fixed,
    };
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "X".into(),
            },
        )
        .unwrap();
    assert_eq!(
        runtime.execute(handle, mark).unwrap_err(),
        CollabError::InvalidRange
    );
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 4,
                text: "Y".into(),
            },
        )
        .unwrap();
    let committed = runtime.commit(handle).unwrap();
    assert_eq!(runtime.visible_text(text_id), "abcXY");

    let mut reference = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), writer);
    // The same writer derives the same root text in the reference document.
    assert_eq!(seed_root(&mut reference, "abc"), text_id);
    let handle = reference
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    for (scalar_index, text) in [(3, "X"), (4, "Y")] {
        reference
            .execute(
                handle,
                Command::InsertText {
                    text_id,
                    scalar_index,
                    text: text.into(),
                },
            )
            .unwrap();
    }
    let reference_commit = reference.commit(handle).unwrap();
    assert_eq!(
        runtime.state_hash().unwrap(),
        reference.state_hash().unwrap()
    );
    assert_eq!(committed.outbound_change, reference_commit.outbound_change);
}

#[test]
fn local_mark_commit_returns_marks_changed_patch() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "A😀B");

    let result = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id,
                start_scalar: 1,
                end_scalar: 2,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();
    assert_eq!(
        result.patches,
        vec![Patch::MarksChanged {
            text_id,
            range: Utf16Range::new(1, 2),
        }]
    );
}

#[test]
fn transaction_lifecycle_batches_commands_until_commit() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    // The root text is created by its own change (RT1); the transaction batches the two inserts.
    let text_id = create_root(&mut runtime);
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();

    let first = runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "A".into(),
            },
        )
        .unwrap();
    assert_eq!(
        first.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(0, 1),
            text: "A".into(),
        }]
    );
    assert_eq!(runtime.visible_text(text_id), "");

    let second = runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "😀".into(),
            },
        )
        .unwrap();
    assert_eq!(
        second.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(1, 2),
            text: "😀".into(),
        }]
    );

    let committed = runtime.commit(handle).unwrap();
    assert_eq!(runtime.visible_text(text_id), "A😀");
    assert_eq!(apply_text_patches(String::new(), &committed.patches), "A😀");
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 2, "sequence 1 created the root text");
    assert_eq!(body.operations().len(), 2);
}

#[test]
fn cow_overlay_does_not_leak_into_live_reads_and_commits_after_abort() {
    // The copy-on-write overlay must be invisible to live reads: mutating an
    // existing text inside an open transaction must not change the live
    // materialized state, an abort must leave it byte-identical, and a fresh
    // transaction must then commit the change normally.
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);

    let text_id = seed_root(&mut runtime, "base");
    assert_eq!(runtime.visible_text(text_id), "base");
    let pre_hash = runtime.state_hash().unwrap();

    // Open a transaction and mutate the existing text (copy-on-write touch).
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 4,
                text: "+more".into(),
            },
        )
        .unwrap();
    // Live reads stay on the base map: the overlay is invisible mid-transaction.
    assert_eq!(runtime.visible_text(text_id), "base");
    assert_eq!(runtime.state_hash().unwrap(), pre_hash);

    // Abort drops the overlay; the base map is byte-identical to before.
    runtime.abort(handle).unwrap();
    assert_eq!(runtime.visible_text(text_id), "base");
    assert_eq!(runtime.state_hash().unwrap(), pre_hash);

    // A fresh transaction commits the same edit successfully.
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 4,
                text: "+more".into(),
            },
        )
        .unwrap();
    runtime.commit(handle).unwrap();
    assert_eq!(runtime.visible_text(text_id), "base+more");
    assert_ne!(runtime.state_hash().unwrap(), pre_hash);
}

#[test]
fn aborted_transaction_does_not_advance_sequence_or_mutate_state() {
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let created = runtime.execute(handle, Command::CreateRootText).unwrap();
    let aborted_text = match created.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("the step reports the root text, got {other:?}"),
    };
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id: aborted_text,
                scalar_index: 0,
                text: "discarded".into(),
            },
        )
        .unwrap();
    runtime.abort(handle).unwrap();
    assert_eq!(runtime.visible_text(aborted_text), "");
    assert!(runtime.text(aborted_text).is_none());

    // The abort consumed no sequence, so the next change derives the same root text identity.
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let created = runtime.execute(handle, Command::CreateRootText).unwrap();
    let text_id = match created.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("the step reports the root text, got {other:?}"),
    };
    assert_eq!(text_id, aborted_text);
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "kept".into(),
            },
        )
        .unwrap();
    let committed = runtime.commit(handle).unwrap();
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 1);
    assert_eq!(runtime.visible_text(text_id), "kept");
}

#[test]
fn abort_restores_identical_state_hash_across_component_types() {
    // Populate a document with every mutable component kind, snapshot its
    // canonical state hash, then run a multi-component transaction and abort
    // it. Abort must restore state byte-identically: the post-abort hash must
    // equal the pre-transaction hash, uncommitted edits must remain invisible
    // in live reads, and the aborted transaction must not consume an actor
    // sequence.
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "abc");
    let (ids, _) = create_dataset_with_views(
        &mut runtime,
        &[("row-1", "name", DatasetCellValue::Text("Ada".into()))],
    );
    let dataset_id = ids.dataset;
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateTextComment {
                text_id,
                start_scalar: 0,
                end_scalar: 1,
                body: "seed comment".into(),
                created_by: MetadataValue::Text("alice".into()),
                quoted_context: Some("a".into()),
            }],
        )
        .unwrap();

    let before_hash = runtime.state_hash().unwrap();
    let before_text = runtime.visible_text(text_id);

    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    // Touch every component family: mutate existing entries and insert brand
    // new ones so rollback must both restore prior values and remove inserts.
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "XYZ".into(),
            },
        )
        .unwrap();
    runtime
        .execute(
            handle,
            sugar::set_dataset_cell_command(
                dataset_id,
                "row-1",
                "score",
                &DatasetCellValue::Int(42),
            )
            .unwrap(),
        )
        .unwrap();
    let aborted_dataset = created_component_of(
        &runtime
            .execute(handle, runtime.dataset_command(&dataset_fields()))
            .unwrap(),
    );
    runtime
        .execute(
            handle,
            Command::CreateTextComment {
                text_id,
                start_scalar: 1,
                end_scalar: 2,
                body: "transient".into(),
                created_by: MetadataValue::Text("bob".into()),
                quoted_context: None,
            },
        )
        .unwrap();
    // The runtime derives the identities of the block (ADR-0022 decision 2.1), so the step result
    // reports them and the test checks the aborted block through them.
    let created_block = sugar::BlockPlacer::new(&runtime)
        .unwrap()
        .place_text_block(&mut runtime, handle, TextBlockKind::Paragraph, 0)
        .unwrap()
        .created;
    let (block_id, block_text_id) = match created_block.as_slice() {
        [CreatedIdentity::Component(component), CreatedIdentity::Text(text)] => (*component, *text),
        other => panic!("a text block creation reports component and text, got {other:?}"),
    };

    runtime.abort(handle).unwrap();

    assert_eq!(
        runtime.state_hash().unwrap(),
        before_hash,
        "abort must restore a byte-identical state hash"
    );
    assert_eq!(runtime.visible_text(text_id), before_text);
    assert!(runtime.comment(CommentId::from_bytes([10; 16])).is_none());
    assert!(runtime.dataset(aborted_dataset).is_none());
    assert!(runtime.text_block(block_id).is_none());
    assert!(runtime.text(block_text_id).is_none());
    assert!(runtime.text_block_order().unwrap().is_empty());

    // The aborted transaction must not have consumed an actor sequence: the
    // next commit continues from the pre-transaction sequence.
    let committed = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "!".into(),
            }],
        )
        .unwrap();
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 4);
}

#[test]
fn mid_transaction_failure_reverts_to_pre_transaction_state_hash() {
    // A command that fails partway through a multi-command transaction must
    // leave no partially applied state: the canonical hash after the failed
    // transact must equal the pre-transaction hash.
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "abc");
    let dataset_id = create_dataset(&mut runtime);

    let before_hash = runtime.state_hash().unwrap();

    // The third command is a view over a dataset that does not exist and fails inside apply
    // (RM4.5 R2c: a host can no longer repeat a component identity); transact must abort and
    // revert the earlier commands.
    let result = runtime.transact(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "XYZ".into(),
            },
            sugar::set_dataset_cell_command(
                dataset_id,
                "row-1",
                "name",
                &DatasetCellValue::Text("Ada".into()),
            )
            .unwrap(),
            command_refused_during_apply(runtime.scope_id()),
        ],
    );
    assert!(result.is_err());
    assert_eq!(
        runtime.state_hash().unwrap(),
        before_hash,
        "a mid-transaction failure must revert to the pre-transaction state hash"
    );
    assert_eq!(runtime.visible_text(text_id), "abc");

    // State remains committable: a subsequent transaction continues from the
    // pre-failure sequence (seq 1 seed, seq 2 dataset, seq 3 next).
    let committed = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "Z".into(),
            }],
        )
        .unwrap();
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 3);
    assert_eq!(runtime.visible_text(text_id), "abcZ");
}

#[test]
fn empty_transaction_commit_fails_without_mutation() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    // The root text that the first change will create (rule I4).
    let text_id = predicted_root_text(&runtime);
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    assert!(matches!(
        runtime.commit(handle),
        Err(CollabError::EmptyOperations)
    ));
    assert_eq!(runtime.visible_text(text_id), "");

    let committed = runtime
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "a".into(),
                },
            ],
        )
        .unwrap();
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 1);
    assert_eq!(runtime.visible_text(text_id), "a");
}

#[test]
fn stale_transaction_commit_is_rejected_without_mutation() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = create_root(&mut runtime);
    let stale = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime
        .execute(
            stale,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "stale".into(),
            },
        )
        .unwrap();
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "fresh".into(),
            }],
        )
        .unwrap();

    assert_eq!(
        runtime.commit(stale).unwrap_err(),
        CollabError::StaleTransaction
    );
    assert_eq!(runtime.visible_text(text_id), "fresh");
}

#[test]
fn deferred_hash_commit_and_apply_match_hashed_runtime_state() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let actor_a = actor("0000000000000000000000000000000a");
    let actor_b = actor("0000000000000000000000000000000b");
    let mut hashed_author = DocumentRuntime::new(document_id, scope_id, actor_a);
    let mut deferred_author = DocumentRuntime::new(document_id, scope_id, actor_a);
    let mut hashed_replica = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000c"),
    );
    let mut deferred_replica = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000d"),
    );
    // Both authors create the root text first (RT1): the deferred-hash commit and the hashed
    // commit give the same change, and both replicas apply it.
    let hashed_root = hashed_author
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let deferred_root = deferred_author
        .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    assert_eq!(deferred_root.change_id, hashed_root.change_id);
    assert_eq!(deferred_root.created, hashed_root.created);
    let text_id = created_root_text_of(&hashed_root);
    hashed_replica
        .apply_change(&hashed_root.outbound_change)
        .unwrap();
    deferred_replica
        .apply_change_deferred_hash(&deferred_root.outbound_change)
        .unwrap();
    let edits = [(actor_a, "alpha"), (actor_b, " beta"), (actor_a, " gamma")];
    let mut scalar_index = 0usize;
    let mut expected = String::new();

    for (actor_id, text) in edits {
        hashed_author.set_actor(actor_id);
        deferred_author.set_actor(actor_id);
        let command = Command::InsertText {
            text_id,
            scalar_index,
            text: text.into(),
        };
        let hashed_commit = hashed_author
            .transact(
                TransactionMetadata::default(),
                std::slice::from_ref(&command),
            )
            .unwrap();
        let deferred_commit = deferred_author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                std::slice::from_ref(&command),
            )
            .unwrap();
        assert_eq!(deferred_commit.change_id, hashed_commit.change_id);
        assert_eq!(
            deferred_commit.outbound_change,
            hashed_commit.outbound_change
        );
        assert_eq!(deferred_commit.patches, hashed_commit.patches);

        let hashed_apply = hashed_replica
            .apply_change(&hashed_commit.outbound_change)
            .unwrap();
        let deferred_apply = deferred_replica
            .apply_change_deferred_hash(&deferred_commit.outbound_change)
            .unwrap();
        assert_eq!(
            deferred_apply.accepted_changes,
            hashed_apply.accepted_changes
        );
        assert_eq!(deferred_apply.pending_changes, hashed_apply.pending_changes);
        assert_eq!(deferred_apply.patches, hashed_apply.patches);

        expected.push_str(text);
        scalar_index += text.chars().count();
    }

    assert_eq!(deferred_author.visible_text(text_id), expected);
    assert_eq!(deferred_replica.visible_text(text_id), expected);
    assert_eq!(
        deferred_author.state_hash().unwrap(),
        hashed_author.state_hash().unwrap()
    );
    assert_eq!(
        deferred_replica.state_hash().unwrap(),
        hashed_replica.state_hash().unwrap()
    );
    assert_eq!(
        deferred_replica.state_hash().unwrap(),
        deferred_author.state_hash().unwrap()
    );
}

#[test]
fn invalid_local_transaction_emits_no_patches_and_does_not_advance_sequence() {
    let actor_id = actor("00000000000000000000000000000001");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let text_id = seed_root(&mut runtime, "ab");

    let failed = runtime.transact(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "c".into(),
            },
            Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 99,
            },
        ],
    );
    assert!(failed.is_err());
    assert_eq!(runtime.visible_text(text_id), "ab");

    let next = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "c".into(),
            }],
        )
        .unwrap();
    let body = ChangeBody::decode_canonical(&next.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 2);
    assert_eq!(runtime.visible_text(text_id), "abc");
}

#[test]
fn same_actor_remote_change_advances_next_local_sequence() {
    let actor_id = actor("0000000000000000000000000000000a");
    let mut source = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    let first = source.seed_root_text("a").unwrap();
    let text_id = created_root_text_of(&first);
    let mut target = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor_id);
    target.apply_change(&first.outbound_change).unwrap();

    let second = target
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "b".into(),
            }],
        )
        .unwrap();
    let body = ChangeBody::decode_canonical(&second.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 2);
    assert_eq!(target.visible_text(text_id), "ab");
}

#[test]
fn explicit_transaction_two_writes_to_one_cell_commits_atomically() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut runtime);
    let before_hash = runtime.state_hash().unwrap();
    let write = |value: i64| {
        sugar::set_dataset_cell_command(dataset_id, "row", "score", &DatasetCellValue::Int(value))
            .unwrap()
    };

    // Abort: live state and hash stay identical.
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime.execute(handle, write(1)).unwrap();
    runtime.execute(handle, write(2)).unwrap();
    assert!(runtime
        .dataset(dataset_id)
        .unwrap()
        .visible_cell("row", "score")
        .is_none());
    assert_eq!(runtime.state_hash().unwrap(), before_hash);
    runtime.abort(handle).unwrap();
    assert!(runtime
        .dataset(dataset_id)
        .unwrap()
        .visible_cell("row", "score")
        .is_none());
    assert_eq!(runtime.state_hash().unwrap(), before_hash);

    // Commit: the same-change second write wins with its complete causal
    // identity, and dataset patches are present.
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime.execute(handle, write(1)).unwrap();
    runtime.execute(handle, write(2)).unwrap();
    assert_eq!(runtime.state_hash().unwrap(), before_hash);
    let result = runtime.commit(handle).unwrap();
    assert!(result
        .patches
        .iter()
        .any(|patch| matches!(patch, Patch::ComponentChanged { component_id, .. } if *component_id == dataset_id)));
    let dataset = runtime.dataset(dataset_id).unwrap();
    assert_eq!(
        dataset.visible_cell("row", "score"),
        Some(DatasetCellValue::Int(2))
    );
    let register = dataset.cell_register("row", "score").unwrap();
    assert_eq!(register.candidate_count(), 1);
    assert_eq!(
        register.visible_operation_id(),
        OperationId::new(actor("00000000000000000000000000000001"), 2, 1).unwrap()
    );
    assert_ne!(runtime.state_hash().unwrap(), before_hash);
}

#[test]
fn transaction_abort_preserves_blob_bytes_hashes_and_revision() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut runtime);
    let text_id = seed_root(&mut runtime, "before");
    let before_revision = runtime.revision;
    let before = runtime.current_snapshot();
    let before_blob = before.snapshot_blob_bytes().unwrap();
    let before_state_hash = before.state_hash().unwrap();
    let before_blob_hash = before.snapshot_blob_hash().unwrap();

    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "aborted ".into(),
            },
        )
        .unwrap();
    runtime
        .execute(
            handle,
            sugar::set_dataset_cell_command(dataset_id, "row", "score", &DatasetCellValue::Int(9))
                .unwrap(),
        )
        .unwrap();
    runtime.abort(handle).unwrap();

    assert_eq!(runtime.revision, before_revision);
    let after = runtime.current_snapshot();
    assert_eq!(after.snapshot_blob_bytes().unwrap(), before_blob);
    assert_eq!(after.state_hash().unwrap(), before_state_hash);
    assert_eq!(after.snapshot_blob_hash().unwrap(), before_blob_hash);
    // The rebuild proves the underlying state (not just the revision
    // cache) is untouched.
    assert_incremental_encoding_matches_rebuild(&runtime);
}

#[test]
fn local_edits_invalidate_only_touched_component_fragments() {
    // RM4.5 R2c: the typed dataset kept a cached canonical fragment that a text edit had to leave
    // alone. A generic component keeps no fragment cache (its envelope is encoded from its
    // registers by each snapshot; incremental encoding is RM4.6's), so the isolation that remains
    // checkable is the one of state: a text edit leaves the dataset component untouched, a dataset
    // edit leaves the text state untouched, and the incremental encoding equals a rebuild.
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut runtime);
    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 1)],
        )
        .unwrap();
    let text_id = seed_root(&mut runtime, "fragments");
    let dataset_before = runtime.generic_component(dataset_id).cloned().unwrap();
    let text_before = runtime.texts[&text_id].canonical_fragment_cached().unwrap();

    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "new ".into(),
            }],
        )
        .unwrap();
    let text_after = runtime.texts[&text_id].canonical_fragment_cached().unwrap();
    assert_eq!(
        runtime.generic_component(dataset_id),
        Some(&dataset_before),
        "a text edit must leave the dataset component as it was"
    );
    assert!(!std::sync::Arc::ptr_eq(&text_before, &text_after));
    assert_ne!(text_before.as_bytes(), text_after.as_bytes());

    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 2)],
        )
        .unwrap();
    let text_after_dataset_edit = runtime.texts[&text_id].canonical_fragment_cached().unwrap();
    assert_ne!(
        runtime.generic_component(dataset_id),
        Some(&dataset_before),
        "a dataset edit changes the dataset component"
    );
    assert!(
        std::sync::Arc::ptr_eq(&text_after, &text_after_dataset_edit),
        "a dataset edit must not re-encode the untouched text fragment"
    );
    assert_incremental_encoding_matches_rebuild(&runtime);
}

#[test]
#[should_panic(expected = "SilentRecordBatch::commit called after apply() returned an error")]
fn silent_record_batch_commit_after_error_is_rejected() {
    let document_id = DocumentId::from_bytes([102; 16]);
    let scope_id = ScopeId::from_bytes([103; 16]);
    let text_id = TextId::from_bytes([104; 16]);
    let mut replica = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([105; 16]));
    let unknown_run = OperationId::new(ActorId::from_bytes([106; 16]), 7, 0).unwrap();
    let semantic_reject = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: ActorId::from_bytes([106; 16]),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::from_bytes([8; 16]),
        metadata: Default::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: unknown_run,
                start_scalar: 0,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let semantic_reject = ChangeRecord::from_body(semantic_reject).unwrap();
    let mut batch = replica.begin_silent_record_batch();
    batch
        .apply(std::sync::Arc::new(semantic_reject))
        .unwrap_err();
    // Committing after a failed apply is a caller bug: the poisoned batch
    // must refuse to keep the staged graph.
    batch.commit();
}

/// Failure detected (RM4.2 item 4): a command that fails at index `i` of a transaction
/// leaves the commands before it applied to the overlay, so the transaction would commit a
/// partial prefix or keep a state that differs from the pre-transaction state. Every index
/// is checked in turn, with a text command, a dataset command, and an invalid text
/// command as the failing one.
#[test]
fn mid_transaction_failure_at_every_index_reverts_to_pre_transaction_state() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "abc");
    let dataset_id = create_dataset(&mut runtime);
    let before_hash = runtime.state_hash().unwrap();
    let before_text = runtime.visible_text(text_id);
    let valid = [
        Command::InsertText {
            text_id,
            scalar_index: 1,
            text: "X".into(),
        },
        sugar::set_dataset_cell_command(
            dataset_id,
            "row-1",
            "name",
            &DatasetCellValue::Text("Ada".into()),
        )
        .unwrap(),
        Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "Y".into(),
        },
    ];
    let failing = Command::InsertText {
        text_id,
        scalar_index: 99,
        text: "!".into(),
    };
    for failing_index in 0..=valid.len() {
        let mut commands = valid.to_vec();
        commands.insert(failing_index, failing.clone());
        let result = runtime.transact(TransactionMetadata::default(), &commands);
        assert!(
            result.is_err(),
            "a failing command at index {failing_index} must fail the transaction"
        );
        assert_eq!(
            runtime.state_hash().unwrap(),
            before_hash,
            "failing index {failing_index} left a partial transaction"
        );
        assert_eq!(
            runtime.visible_text(text_id),
            before_text,
            "failing index {failing_index}"
        );
    }
    runtime
        .transact(TransactionMetadata::default(), &valid)
        .expect("the runtime stays usable after every failure");
}

// ---- RM4.6 review fix X6 (a): an open transaction and a remote change -----------------------------
//
// A transaction stages its writes in overlays over the base stores (the texts, the comments, the
// kernel layers, and a forked placement reducer for a placing step). A remote change that is applied
// while it is open moves the base under it, so the transaction is stale: `execute` and `commit`
// refuse it with `StaleTransaction`, `abort` leaves no residue of the staged writes (none reached the
// base), and a new transaction behaves as on a replica that never opened the first one. The paths
// that move the base are the patch apply, the silent apply, a silent batch, and the replacement of
// an accepted fork winner by a lower fork.

/// The author's history (a root text with content and one placed paragraph) and the identities that
/// the transactions below name.
struct StaleWorld {
    history: Vec<Vec<u8>>,
    text_id: TextId,
    block: ComponentId,
}

fn stale_world() -> StaleWorld {
    let mut author = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000031"),
    );
    let text_id = seed_root(&mut author, "base text");
    author.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let block = author
        .component_state()
        .unwrap()
        .slot_children(&PlacementTarget::ScopeRoot)[0];
    let history = author
        .graph()
        .replay_order()
        .into_iter()
        .map(|id| {
            author
                .graph()
                .record(&id)
                .unwrap()
                .canonical_bytes()
                .to_vec()
        })
        .collect();
    StaleWorld {
        history,
        text_id,
        block,
    }
}

/// A replica that holds the history of `world`, authoring as the actor made of `actor_byte`.
fn stale_replica(world: &StaleWorld, actor_byte: u8) -> DocumentRuntime {
    let mut replica = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        ActorId::from_bytes([actor_byte; 16]),
    );
    for change in &world.history {
        replica.apply_change(change).unwrap();
    }
    replica
}

/// The two steps that every transaction here stages: a text insert (no placement) and a detach of
/// the placed paragraph (a placement, which forks the reducer of the transaction).
fn staged_steps(world: &StaleWorld, text: &str) -> [Command; 2] {
    [
        Command::InsertText {
            text_id: world.text_id,
            scalar_index: 0,
            text: text.into(),
        },
        Command::DetachComponent {
            component_id: world.block,
        },
    ]
}

/// What a replica must hold after a stale transaction is aborted: nothing of the staged writes.
fn assert_no_residue(label: &str, replica: &mut DocumentRuntime, clean: &mut DocumentRuntime) {
    assert!(
        replica.open_transactions.is_empty(),
        "{label}: no transaction stays open"
    );
    assert!(
        replica.component_kernel.layers_are_flat(),
        "{label}: the kernel holds no staged layer"
    );
    assert_eq!(
        replica.state_hash().unwrap(),
        clean.state_hash().unwrap(),
        "{label}: the state is the clean replica's"
    );
    assert!(
        replica.current_snapshot().snapshot_blob_bytes().unwrap()
            == clean.current_snapshot().snapshot_blob_bytes().unwrap(),
        "{label}: the snapshot is the clean replica's"
    );
    assert_eq!(
        format!("{:?}", replica.component_kernel.explicit_placement_log()),
        format!("{:?}", clean.component_kernel.explicit_placement_log()),
        "{label}: the placement log is the clean replica's"
    );
}

/// Applies `change` to `replica` by the named path.
fn apply_by(path: &str, replica: &mut DocumentRuntime, change: &[u8]) {
    match path {
        "patch" => {
            replica.apply_change(change).unwrap();
        }
        "silent" => {
            replica.apply_change_silent_deferred_hash(change).unwrap();
        }
        "batch" => {
            let record = std::sync::Arc::new(ChangeRecord::decode(change).unwrap());
            let mut batch = replica.begin_silent_record_batch();
            batch.apply(record).unwrap();
            batch.commit();
        }
        other => panic!("unknown path {other}"),
    }
}

#[test]
fn pending_only_remote_change_does_not_bump_revision_on_any_path() {
    let world = stale_world();
    let mut remote_author = stale_replica(&world, 0x44);
    let _parent = remote_author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "P".into(),
            }],
        )
        .unwrap();
    let pending_child = remote_author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 1,
                text: "C".into(),
            }],
        )
        .unwrap()
        .outbound_change;

    for path in ["patch", "silent", "batch"] {
        let mut replica = stale_replica(&world, 0x73);
        let rev_before = replica.revision;
        apply_by(path, &mut replica, &pending_child);
        assert_eq!(
            replica.graph().pending().len(),
            1,
            "{path}: pending change stored"
        );
        assert_eq!(
            replica.revision, rev_before,
            "{path}: pending-only remote change must not bump revision"
        );
    }
}

#[test]
fn a_remote_change_makes_an_open_transaction_stale_on_every_path() {
    use collab_types::TransactionPrecondition;

    let world = stale_world();
    // The remote change: another actor places a second paragraph (a placing change).
    let mut remote_author = stale_replica(&world, 0x45);
    let remote = remote_author
        .transact_block(TextBlockKind::Paragraph, 1)
        .unwrap()
        .outbound_change;
    for path in ["patch", "silent", "batch"] {
        // 1. Without preconditions: inbound remote change queues while `handle` is open,
        // lets `execute` and `commit` succeed, and converges to a clean replica!
        let label = format!("remote change queued by {path}");
        let mut replica = stale_replica(&world, 0x73);
        let rev_before = replica.revision;
        let handle = replica
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        for step in staged_steps(&world, "L") {
            replica.execute(handle, step).unwrap();
        }
        apply_by(path, &mut replica, &remote);
        assert_eq!(replica.queued_remote_change_count(), 1, "{label}: queued");
        assert_eq!(
            replica.revision, rev_before,
            "{label}: revision unchanged while queued"
        );
        replica
            .execute(
                handle,
                Command::InsertText {
                    text_id: world.text_id,
                    scalar_index: 0,
                    text: "M".into(),
                },
            )
            .unwrap();
        let committed = replica.commit(handle).unwrap();
        assert_eq!(replica.queued_remote_change_count(), 0, "{label}: drained");

        let mut clean = stale_replica(&world, 0x73);
        clean.apply_change(&remote).unwrap();
        clean.apply_change(&committed.outbound_change).unwrap();
        assert_no_residue(&label, &mut replica, &mut clean);

        // 2. With `FrontierEquals` precondition: conflicting queued remote change causes
        // `commit` to fail with `PreconditionFailed`, leaving remote change cleanly applied!
        let precond_label = format!("frontier precondition by {path}");
        let mut pre_replica = stale_replica(&world, 0x73);
        let s0_heads = pre_replica.graph().version().heads;
        let pre_handle = pre_replica
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        pre_replica
            .add_precondition(
                pre_handle,
                TransactionPrecondition::FrontierEquals(s0_heads),
            )
            .unwrap();
        for step in staged_steps(&world, "L") {
            pre_replica.execute(pre_handle, step).unwrap();
        }
        apply_by(path, &mut pre_replica, &remote);
        let err = pre_replica.commit(pre_handle).unwrap_err();
        assert!(
            matches!(err, CollabError::PreconditionFailed { .. }),
            "{precond_label}: expected PreconditionFailed, got {err:?}"
        );
        pre_replica.abort(pre_handle).unwrap();
        let mut pre_clean = stale_replica(&world, 0x73);
        pre_clean.apply_change(&remote).unwrap();
        assert_no_residue(&precond_label, &mut pre_replica, &mut pre_clean);

        let steps = staged_steps(&world, "N");
        let from_stale = pre_replica
            .transact(TransactionMetadata::default(), &steps)
            .unwrap();
        let from_clean = pre_clean
            .transact(TransactionMetadata::default(), &steps)
            .unwrap();
        assert_eq!(from_stale.state_hash, from_clean.state_hash);
        assert_eq!(from_stale.outbound_change, from_clean.outbound_change);

        // 3. `abort(handle)` while remote changes are queued drains and applies them cleanly!
        let abort_label = format!("abort drain by {path}");
        let mut abort_replica = stale_replica(&world, 0x73);
        let abort_handle = abort_replica
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        for step in staged_steps(&world, "L") {
            abort_replica.execute(abort_handle, step).unwrap();
        }
        apply_by(path, &mut abort_replica, &remote);
        assert_eq!(abort_replica.queued_remote_change_count(), 1);
        abort_replica.abort(abort_handle).unwrap();
        assert_eq!(abort_replica.queued_remote_change_count(), 0);
        let mut abort_clean = stale_replica(&world, 0x73);
        abort_clean.apply_change(&remote).unwrap();
        assert_no_residue(&abort_label, &mut abort_replica, &mut abort_clean);
    }
}

#[test]
fn a_fork_replacement_makes_an_open_transaction_stale_on_every_path() {
    use collab_types::TransactionPrecondition;

    let world = stale_world();
    // Two changes of one actor at one clock: the lower id replaces the accepted higher one.
    let fork = |byte: u8, text: &str| {
        let mut replica = stale_replica(&world, 0x55);
        replica
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: world.text_id,
                    scalar_index: 0,
                    text: format!("{text}{byte}"),
                }],
            )
            .unwrap()
    };
    let (first, second) = (fork(1, "a"), fork(2, "b"));
    assert_ne!(first.change_id, second.change_id);
    let (higher, lower) = if first.change_id > second.change_id {
        (first, second)
    } else {
        (second, first)
    };
    for path in ["patch", "silent", "batch"] {
        // 1. Without preconditions: fork replacement queues cleanly while `handle` is open,
        // lets `execute` and `commit` succeed, and converges to a clean replica!
        let label = format!("fork replacement queued by {path}");
        let mut replica = stale_replica(&world, 0x73);
        replica.apply_change(&higher.outbound_change).unwrap();
        let rev_before = replica.revision;
        let handle = replica
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        for step in staged_steps(&world, "L") {
            replica.execute(handle, step).unwrap();
        }
        apply_by(path, &mut replica, &lower.outbound_change);
        assert_eq!(replica.queued_remote_change_count(), 1);
        assert_eq!(replica.revision, rev_before);
        replica
            .execute(
                handle,
                Command::InsertText {
                    text_id: world.text_id,
                    scalar_index: 0,
                    text: "M".into(),
                },
            )
            .unwrap();
        let committed = replica.commit(handle).unwrap();
        assert_eq!(replica.queued_remote_change_count(), 0);
        let mut clean = stale_replica(&world, 0x73);
        clean.apply_change(&higher.outbound_change).unwrap();
        clean.apply_change(&lower.outbound_change).unwrap();
        clean.apply_change(&committed.outbound_change).unwrap();
        assert_no_residue(&label, &mut replica, &mut clean);

        // 2. With `TextEquals` precondition: fork replacement changes text from `higher` to `lower`,
        // causing `commit_with_preconditions` to return `PreconditionFailed` with zero residue!
        let precond_label = format!("fork replacement text precondition by {path}");
        let mut pre_replica = stale_replica(&world, 0x73);
        pre_replica.apply_change(&higher.outbound_change).unwrap();
        let s0_text = pre_replica.visible_text(world.text_id);
        let pre_handle = pre_replica
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        for step in staged_steps(&world, "L") {
            pre_replica.execute(pre_handle, step).unwrap();
        }
        apply_by(path, &mut pre_replica, &lower.outbound_change);
        let err = pre_replica
            .commit_with_preconditions(
                pre_handle,
                &[TransactionPrecondition::TextEquals {
                    text_id: world.text_id,
                    expected: s0_text,
                }],
            )
            .unwrap_err();
        assert!(
            matches!(err, CollabError::PreconditionFailed { .. }),
            "{precond_label}: expected PreconditionFailed, got {err:?}"
        );
        pre_replica.abort(pre_handle).unwrap();
        let mut pre_clean = stale_replica(&world, 0x73);
        pre_clean.apply_change(&higher.outbound_change).unwrap();
        pre_clean.apply_change(&lower.outbound_change).unwrap();
        assert_no_residue(&precond_label, &mut pre_replica, &mut pre_clean);

        let steps = staged_steps(&world, "N");
        let from_stale = pre_replica
            .transact(TransactionMetadata::default(), &steps)
            .unwrap();
        let from_clean = pre_clean
            .transact(TransactionMetadata::default(), &steps)
            .unwrap();
        assert_eq!(
            from_stale.state_hash, from_clean.state_hash,
            "{precond_label}: a new transaction after the refused one"
        );
        assert_eq!(from_stale.outbound_change, from_clean.outbound_change);
    }
}

#[test]
fn transaction_preconditions_cover_lifecycle_field_value_and_unqueued_fast_path() {
    use collab_types::{
        CanonicalValue, ComponentLifecycleState, MarkValue, TransactionPrecondition,
    };

    let mut author = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000031"),
    );
    let text_id = seed_root(&mut author, "hello");
    author
        .transact_block(TextBlockKind::Heading { level: 1 }, 0)
        .unwrap();
    let heading_id = author
        .component_state()
        .unwrap()
        .slot_children(&PlacementTarget::ScopeRoot)[0];

    let history: Vec<Vec<u8>> = author
        .graph()
        .replay_order()
        .into_iter()
        .map(|id| {
            author
                .graph()
                .record(&id)
                .unwrap()
                .canonical_bytes()
                .to_vec()
        })
        .collect();
    let make_replica = |byte: u8| {
        let mut r = DocumentRuntime::new(
            DocumentId::default(),
            ScopeId::default(),
            ActorId::from_bytes([byte; 16]),
        );
        for ch in &history {
            r.apply_change(ch).unwrap();
        }
        r
    };

    // 1. Fast path (no queued remote changes): unsatisfied precondition leaves handle open for `abort`.
    let mut fast = make_replica(0x61);
    let fast_handle = fast
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    fast.execute(
        fast_handle,
        Command::InsertText {
            text_id,
            scalar_index: 5,
            text: "!".into(),
        },
    )
    .unwrap();
    let fast_err = fast
        .commit_deferred_hash_with_preconditions(
            fast_handle,
            &[TransactionPrecondition::FieldValueEquals {
                component_id: heading_id,
                field: "level".into(),
                key: None,
                expected: MarkValue::Set(CanonicalValue::Int(2)),
            }],
        )
        .unwrap_err();
    assert!(matches!(fast_err, CollabError::PreconditionFailed { .. }));
    fast.abort(fast_handle).unwrap();
    assert_eq!(fast.visible_text(text_id), "hello");

    // 2. `ComponentLifecycle` precondition against a queued remote detach.
    let mut remote_detacher = make_replica(0x62);
    let remote_detach = remote_detacher
        .transact(
            TransactionMetadata::default(),
            &[Command::DetachComponent {
                component_id: heading_id,
            }],
        )
        .unwrap()
        .outbound_change;
    let mut lc_replica = make_replica(0x63);
    let lc_handle = lc_replica
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    lc_replica
        .add_precondition(
            lc_handle,
            TransactionPrecondition::ComponentLifecycle {
                component_id: heading_id,
                expected: Some(ComponentLifecycleState::Attached {
                    target: PlacementTarget::ScopeRoot,
                    index: 0,
                }),
            },
        )
        .unwrap();
    lc_replica
        .execute(
            lc_handle,
            Command::InsertText {
                text_id,
                scalar_index: 5,
                text: "!".into(),
            },
        )
        .unwrap();
    lc_replica.apply_change(&remote_detach).unwrap();
    assert!(matches!(
        lc_replica.commit(lc_handle).unwrap_err(),
        CollabError::PreconditionFailed { .. }
    ));
    lc_replica.abort(lc_handle).unwrap();
    let mut lc_clean = make_replica(0x63);
    lc_clean.apply_change(&remote_detach).unwrap();
    assert_no_residue("lifecycle precondition", &mut lc_replica, &mut lc_clean);

    // 3. `FieldValueEquals` precondition against a queued remote field change (and passing case).
    let mut remote_setter = make_replica(0x64);
    let remote_set_level = remote_setter
        .transact(
            TransactionMetadata::default(),
            &[Command::SetField {
                component_id: heading_id,
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(3)),
            }],
        )
        .unwrap()
        .outbound_change;
    let mut fv_replica = make_replica(0x65);
    let fv_handle = fv_replica
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    fv_replica
        .add_precondition(
            fv_handle,
            TransactionPrecondition::FieldValueEquals {
                component_id: heading_id,
                field: "level".into(),
                key: None,
                expected: MarkValue::Set(CanonicalValue::Int(1)),
            },
        )
        .unwrap();
    fv_replica
        .execute(
            fv_handle,
            Command::InsertText {
                text_id,
                scalar_index: 5,
                text: "!".into(),
            },
        )
        .unwrap();
    fv_replica.apply_change(&remote_set_level).unwrap();
    assert!(matches!(
        fv_replica.commit(fv_handle).unwrap_err(),
        CollabError::PreconditionFailed { .. }
    ));
    fv_replica.abort(fv_handle).unwrap();
    let mut fv_clean = make_replica(0x65);
    fv_clean.apply_change(&remote_set_level).unwrap();
    assert_no_residue("field value precondition", &mut fv_replica, &mut fv_clean);
}

#[test]
fn multi_open_transactions_drain_remote_changes_poison_failed_handles_and_scope_fork_remap() {
    use collab_types::TransactionPrecondition;

    let world = stale_world();
    let mut remote_author_a = stale_replica(&world, 0x45);
    let remote_a1 = remote_author_a
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 9,
                text: "+A1".into(),
            }],
        )
        .unwrap();
    let remote_a2 = remote_author_a
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 12,
                text: "+A2".into(),
            }],
        )
        .unwrap();

    // 1. Multi-open-transaction queued remote drain on commit + un-aborted sibling staleness:
    let mut replica = stale_replica(&world, 0x73);
    let h1 = replica
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    replica
        .execute(
            h1,
            Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "S:".into(),
            },
        )
        .unwrap();
    let h2 = replica
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    replica.apply_change(&remote_a1.outbound_change).unwrap();
    assert_eq!(
        replica.queued_remote_change_count(),
        1,
        "remote_a1 must queue while live open transactions exist"
    );
    replica
        .execute(
            h2,
            Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "L:".into(),
            },
        )
        .unwrap();
    let committed_h2 = replica.commit(h2).unwrap();
    assert_eq!(
        replica.queued_remote_change_count(),
        0,
        "committing h2 must drain queued remote changes even when sibling h1 is still open"
    );
    assert!(
        replica.visible_text(world.text_id).contains("+A1")
            && replica.visible_text(world.text_id).starts_with("L:"),
        "both drained remote_a1 and committed h2 must be materialized"
    );

    // Sibling h1 is now stale (`actor_sequence < next_sequence`), so subsequent remote changes
    // must NOT be queued behind un-aborted h1, while `abort(h1)` still succeeds!
    replica.apply_change(&remote_a2.outbound_change).unwrap();
    assert_eq!(
        replica.queued_remote_change_count(),
        0,
        "stale un-aborted sibling h1 must not re-queue remote_a2"
    );
    assert!(replica.visible_text(world.text_id).contains("+A2"));
    assert_eq!(
        replica.commit(h1).unwrap_err(),
        CollabError::StaleTransaction
    );
    replica.abort(h1).unwrap();

    // Also verify single-command `transact` drains queued remote changes when another handle is open.
    let mut transact_replica = stale_replica(&world, 0x74);
    let h_hold = transact_replica
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    transact_replica
        .apply_change(&remote_a1.outbound_change)
        .unwrap();
    assert_eq!(transact_replica.queued_remote_change_count(), 1);
    let tx_res = transact_replica
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "T:".into(),
            }],
        )
        .unwrap();
    assert_eq!(
        transact_replica.queued_remote_change_count(),
        0,
        "single-command transact must not bypass queued_remote_changes"
    );
    assert!(transact_replica.visible_text(world.text_id).contains("+A1"));
    assert!(!tx_res.outbound_change.is_empty());
    transact_replica.abort(h_hold).unwrap();
    let _ = committed_h2;

    // 2. Poisoned un-aborted handle liveness (both unqueued fast path and queued drain path):
    // 2a. Unqueued fast path: failed precondition poisons handle so subsequent remote apply does not wedge,
    //     and `abort(handle)` still succeeds.
    let mut poison_fast = stale_replica(&world, 0x75);
    let h_pfast = poison_fast
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    poison_fast
        .execute(
            h_pfast,
            Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "P".into(),
            },
        )
        .unwrap();
    let pfast_err = poison_fast
        .commit_with_preconditions(
            h_pfast,
            &[TransactionPrecondition::TextEquals {
                text_id: world.text_id,
                expected: "mismatch".into(),
            }],
        )
        .unwrap_err();
    assert!(matches!(pfast_err, CollabError::PreconditionFailed { .. }));
    // Without calling abort(h_pfast) yet, remote_a1 must apply immediately without queueing!
    poison_fast
        .apply_change(&remote_a1.outbound_change)
        .unwrap();
    assert_eq!(
        poison_fast.queued_remote_change_count(),
        0,
        "poisoned un-aborted handle must not wedge remote apply"
    );
    assert!(poison_fast.visible_text(world.text_id).contains("+A1"));
    poison_fast.abort(h_pfast).unwrap();

    // 2b. Queued drain path: failed precondition poisons handle, preserves `abort(handle) -> Ok(())`,
    //     and leaves subsequent remote ingestion live!
    let mut poison_queued = stale_replica(&world, 0x76);
    let s0_heads = poison_queued.graph().version().heads;
    let h_pqueued = poison_queued
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    poison_queued
        .add_precondition(h_pqueued, TransactionPrecondition::FrontierEquals(s0_heads))
        .unwrap();
    poison_queued
        .execute(
            h_pqueued,
            Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "Q".into(),
            },
        )
        .unwrap();
    poison_queued
        .apply_change(&remote_a1.outbound_change)
        .unwrap();
    assert_eq!(poison_queued.queued_remote_change_count(), 1);
    let pq_err = poison_queued.commit(h_pqueued).unwrap_err();
    assert!(matches!(pq_err, CollabError::PreconditionFailed { .. }));
    assert_eq!(poison_queued.queued_remote_change_count(), 0);
    // Without calling abort(h_pqueued) yet, remote_a2 applies immediately:
    poison_queued
        .apply_change(&remote_a2.outbound_change)
        .unwrap();
    assert_eq!(poison_queued.queued_remote_change_count(), 0);
    assert!(poison_queued.visible_text(world.text_id).contains("+A2"));
    // And abort(h_pqueued) still returns Ok(())!
    poison_queued.abort(h_pqueued).unwrap();

    // 3. Scoped fork dependency remap: remaps fork-replaced dep to lower winner WITHOUT pulling in
    //    unobserved concurrent remote heads!
    let make_fork = |byte: u8, tag: &str| {
        let mut r = stale_replica(&world, 0x55);
        r.transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: format!("{tag}{byte}"),
            }],
        )
        .unwrap()
    };
    let (f1, f2) = (make_fork(1, "x"), make_fork(2, "y"));
    let (higher, lower) = if f1.change_id > f2.change_id {
        (f1, f2)
    } else {
        (f2, f1)
    };
    let mut other_peer = stale_replica(&world, 0x56);
    let unobserved_concurrent = other_peer
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 9,
                text: "+unobserved".into(),
            }],
        )
        .unwrap();

    let mut remap_replica = stale_replica(&world, 0x77);
    remap_replica.apply_change(&higher.outbound_change).unwrap();
    let h_remap = remap_replica
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    remap_replica
        .execute(
            h_remap,
            Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "R:".into(),
            },
        )
        .unwrap();
    // Both `lower` (replacing `higher`) and `unobserved_concurrent` arrive while `h_remap` is open:
    remap_replica.apply_change(&lower.outbound_change).unwrap();
    remap_replica
        .apply_change(&unobserved_concurrent.outbound_change)
        .unwrap();
    assert_eq!(remap_replica.queued_remote_change_count(), 2);

    let committed_remap = remap_replica.commit(h_remap).unwrap();
    let remap_body = ChangeBody::decode_canonical(&committed_remap.outbound_change).unwrap();
    assert!(
        remap_body.dependencies().contains(&lower.change_id),
        "fork-replaced dependency must remap to lower winner"
    );
    assert!(
        !remap_body.dependencies().contains(&higher.change_id),
        "quarantined higher fork loser must not remain in dependencies"
    );
    assert!(
        !remap_body
            .dependencies()
            .contains(&unobserved_concurrent.change_id),
        "scoped fork remap must NOT pull unobserved concurrent heads into transaction dependencies"
    );

    // Unremappable dependency (dependent of `higher` with no replacement at its own actor clock)
    // must fail commit with `StaleTransaction` and preserve `abort(handle) -> Ok(())`:
    let mut dep_of_higher_author = stale_replica(&world, 0x57);
    dep_of_higher_author
        .apply_change(&higher.outbound_change)
        .unwrap();
    let child_of_higher = dep_of_higher_author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "C:".into(),
            }],
        )
        .unwrap();
    let mut doomed_replica = stale_replica(&world, 0x78);
    doomed_replica
        .apply_change(&higher.outbound_change)
        .unwrap();
    doomed_replica
        .apply_change(&child_of_higher.outbound_change)
        .unwrap();
    let h_doomed = doomed_replica
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    doomed_replica
        .execute(
            h_doomed,
            Command::InsertText {
                text_id: world.text_id,
                scalar_index: 0,
                text: "D:".into(),
            },
        )
        .unwrap();
    doomed_replica.apply_change(&lower.outbound_change).unwrap();
    assert_eq!(
        doomed_replica.commit(h_doomed).unwrap_err(),
        CollabError::StaleTransaction
    );
    doomed_replica.abort(h_doomed).unwrap();
}

fn wave3_official_pinned(type_id: &str) -> collab_types::PinnedDefinitionKey {
    let key = collab_snapshot::kernel::ComponentDefinitionKey {
        type_id: type_id.into(),
        schema_version: 1,
    };
    let hash = collab_snapshot::kernel::ComponentRegistry::official()
        .definition(&key)
        .expect("official definition exists")
        .hash();
    collab_types::PinnedDefinitionKey {
        type_id: type_id.into(),
        schema_version: 1,
        definition_hash: hash,
    }
}

#[test]
fn wave3_item6_bulk_and_batched_reads_and_placement_diagnostics() {
    use collab_history::{
        decode_document_view, decode_placement_diagnostics_view, decode_read_batch_view,
        decode_subtree_view, encode_read_query, ReadQuery,
    };
    use collab_types::{BlockRef, ComponentLifecycleState, MetadataValue, PlacementTarget};

    let mut rt = DocumentRuntime::new(
        DocumentId::from_bytes([0x61; 16]),
        ScopeId::from_bytes([0x62; 16]),
        actor("00000000000000000000000000000001"),
    );
    let para_def = wave3_official_pinned("core.paragraph");
    let quote_def = wave3_official_pinned("core.blockquote");

    // Build nested subtree: outer_quote -> inner_quote -> leaf_para (with text + comment)
    // plus a sibling root paragraph, a detached paragraph, a tombstoned paragraph, and a root text.
    let root_text = seed_root(&mut rt, "root-text");
    let h = rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let outer_created = rt
        .execute(
            h,
            Command::CreateComponent {
                definition: quote_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap();
    let outer_id = created_component_of(&outer_created);
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: outer_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    let inner_created = rt
        .execute(
            h,
            Command::CreateComponent {
                definition: quote_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap();
    let inner_id = created_component_of(&inner_created);
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: inner_id,
            target: PlacementTarget::ComponentSlot {
                parent: outer_id,
                slot: "content".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    let leaf_created = rt
        .execute(
            h,
            Command::CreateComponent {
                definition: para_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap();
    let (leaf_id, leaf_text) = match leaf_created.created.as_slice() {
        [CreatedIdentity::Component(c), CreatedIdentity::Text(t)] => (*c, *t),
        other => panic!("unexpected paragraph created identities: {other:?}"),
    };
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: leaf_id,
            target: PlacementTarget::ComponentSlot {
                parent: inner_id,
                slot: "content".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    rt.execute(
        h,
        Command::InsertText {
            text_id: leaf_text,
            scalar_index: 0,
            text: "deep leaf text".into(),
        },
    )
    .unwrap();
    let comment_created = rt
        .execute(
            h,
            Command::CreateTextComment {
                text_id: leaf_text,
                start_scalar: 0,
                end_scalar: 4,
                body: "comment on leaf".into(),
                created_by: MetadataValue::Text("alice".into()),
                quoted_context: Some("deep".into()),
            },
        )
        .unwrap();
    let leaf_comment = match comment_created.created.as_slice() {
        [CreatedIdentity::Comment(c)] => *c,
        other => panic!("unexpected comment created: {other:?}"),
    };

    // Detached and tombstoned paragraphs for DocumentRead filtering.
    let detached_id = created_component_of(
        &rt.execute(
            h,
            Command::CreateComponent {
                definition: para_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    let tomb_id = created_component_of(
        &rt.execute(
            h,
            Command::CreateComponent {
                definition: para_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    rt.execute(
        h,
        Command::TombstoneComponent {
            component_id: tomb_id,
        },
    )
    .unwrap();
    rt.commit(h).unwrap();

    // 1. SubtreeRead max_depth = Some(0), Some(1), None, and include_texts/include_comments flags.
    let q_depth0 = encode_read_query(&ReadQuery::SubtreeRead {
        component_id: outer_id,
        include_texts: true,
        include_comments: true,
        max_depth: Some(0),
    })
    .unwrap();
    let v_depth0 = decode_subtree_view(&rt.read(&q_depth0).unwrap()).unwrap();
    assert_eq!(v_depth0.root, outer_id);
    assert_eq!(v_depth0.components.len(), 1);
    assert_eq!(v_depth0.components[0].component_id, outer_id);
    assert!(v_depth0.texts.is_empty());
    assert!(v_depth0.comments.is_empty());

    let q_depth1 = encode_read_query(&ReadQuery::SubtreeRead {
        component_id: outer_id,
        include_texts: true,
        include_comments: true,
        max_depth: Some(1),
    })
    .unwrap();
    let v_depth1 = decode_subtree_view(&rt.read(&q_depth1).unwrap()).unwrap();
    assert_eq!(v_depth1.components.len(), 2);

    let q_full = encode_read_query(&ReadQuery::SubtreeRead {
        component_id: outer_id,
        include_texts: true,
        include_comments: true,
        max_depth: None,
    })
    .unwrap();
    let v_full_bytes = rt.read(&q_full).unwrap();
    assert_eq!(
        v_full_bytes,
        rt.read_subtree_view_cbor(outer_id, true, true, None)
            .unwrap()
    );
    let v_full = decode_subtree_view(&v_full_bytes).unwrap();
    assert_eq!(v_full.components.len(), 3);
    assert!(v_full
        .components
        .windows(2)
        .all(|w| w[0].component_id < w[1].component_id));
    assert_eq!(v_full.texts.len(), 1);
    assert_eq!(v_full.texts[0].text_id, leaf_text);
    assert_eq!(v_full.texts[0].visible, "deep leaf text");
    assert_eq!(v_full.comments.len(), 1);
    assert_eq!(v_full.comments[0].comment_id, leaf_comment);

    // Unknown component -> CollabError::InvalidRange.
    let q_unknown = encode_read_query(&ReadQuery::SubtreeRead {
        component_id: ComponentId::from_bytes([0xee; 16]),
        include_texts: false,
        include_comments: false,
        max_depth: None,
    })
    .unwrap();
    assert_eq!(rt.read(&q_unknown).unwrap_err(), CollabError::InvalidRange);

    // 2. DocumentRead (attached-only vs include_detached, tombstoned excluded, registry optional).
    let q_doc_attached = encode_read_query(&ReadQuery::DocumentRead {
        include_texts: true,
        include_comments: true,
        include_detached: false,
        include_registry: false,
    })
    .unwrap();
    let doc_attached = decode_document_view(&rt.read(&q_doc_attached).unwrap()).unwrap();
    assert_eq!(doc_attached.root_children, vec![outer_id]);
    assert_eq!(doc_attached.root_texts, vec![root_text]);
    assert_eq!(doc_attached.components.len(), 3);
    assert!(doc_attached
        .components
        .iter()
        .all(|c| c.component_id != detached_id && c.component_id != tomb_id));
    assert_eq!(doc_attached.texts.len(), 2); // root_text + leaf_text
    assert_eq!(doc_attached.comments.len(), 1);
    assert!(doc_attached.registry.is_none());

    let q_doc_detached = encode_read_query(&ReadQuery::DocumentRead {
        include_texts: true,
        include_comments: false,
        include_detached: true,
        include_registry: true,
    })
    .unwrap();
    let doc_detached = decode_document_view(&rt.read(&q_doc_detached).unwrap()).unwrap();
    assert_eq!(doc_detached.components.len(), 4);
    assert!(doc_detached
        .components
        .iter()
        .any(|c| c.component_id == detached_id
            && matches!(c.lifecycle, ComponentLifecycleState::Detached)));
    assert!(doc_detached
        .components
        .iter()
        .all(|c| c.component_id != tomb_id));
    assert!(doc_detached.comments.is_empty());
    assert!(doc_detached
        .registry
        .as_ref()
        .is_some_and(|r| !r.is_empty()));

    // 3. ReadBatch executes all queries against the same immutable state snapshot.
    let q_batch = encode_read_query(&ReadQuery::ReadBatch {
        queries: vec![
            ReadQuery::SubtreeRead {
                component_id: outer_id,
                include_texts: true,
                include_comments: true,
                max_depth: None,
            },
            ReadQuery::RootTexts,
            ReadQuery::PlacementDiagnostics,
        ],
    })
    .unwrap();
    let batch_view = decode_read_batch_view(&rt.read(&q_batch).unwrap()).unwrap();
    assert_eq!(batch_view.0.len(), 3);
    assert_eq!(batch_view.0[0], v_full_bytes);
    assert!(decode_placement_diagnostics_view(&batch_view.0[2])
        .unwrap()
        .0
        .is_empty());

    // 4. PlacementDiagnostics (tag 13) reports replicated concurrent placement conflict with target.
    let mut r1 = DocumentRuntime::new(
        DocumentId::from_bytes([0x63; 16]),
        ScopeId::from_bytes([0x64; 16]),
        actor("00000000000000000000000000000001"),
    );
    let mut r2 = DocumentRuntime::new(
        DocumentId::from_bytes([0x63; 16]),
        ScopeId::from_bytes([0x64; 16]),
        actor("00000000000000000000000000000002"),
    );
    // Create two blockquotes (q_a, q_b) and sync both replicas.
    let h_seed = r1
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let q_a = created_component_of(
        &r1.execute(
            h_seed,
            Command::CreateComponent {
                definition: quote_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    let q_b = created_component_of(
        &r1.execute(
            h_seed,
            Command::CreateComponent {
                definition: quote_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    r1.execute(
        h_seed,
        Command::AttachComponent {
            component_id: q_a,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    r1.execute(
        h_seed,
        Command::AttachComponent {
            component_id: q_b,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(q_a),
            after: BlockRef::End,
        },
    )
    .unwrap();
    let seed_commit = r1.commit(h_seed).unwrap();
    r2.apply_change(&seed_commit.outbound_change).unwrap();

    // Concurrent cycle: r1 moves q_b inside q_a; r2 moves q_a inside q_b!
    let c_r1 = r1
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: q_b,
                target: PlacementTarget::ComponentSlot {
                    parent: q_a,
                    slot: "content".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .unwrap();
    let c_r2 = r2
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: q_a,
                target: PlacementTarget::ComponentSlot {
                    parent: q_b,
                    slot: "content".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .unwrap();
    r1.apply_change(&c_r2.outbound_change).unwrap();
    r2.apply_change(&c_r1.outbound_change).unwrap();
    assert_eq!(r1.state_hash().unwrap(), r2.state_hash().unwrap());

    let diags_r1 = r1.placement_diagnostics();
    let diags_r2 = r2.placement_diagnostics();
    assert_eq!(diags_r1, diags_r2);
    assert_eq!(diags_r1.len(), 1);
    assert_eq!(
        diags_r1[0].reason,
        collab_types::PlacementConflictReason::CycleDetected
    );
    assert!(diags_r1[0].target.is_some());

    let q_diags = encode_read_query(&ReadQuery::PlacementDiagnostics).unwrap();
    let diags_view = decode_placement_diagnostics_view(&r1.read(&q_diags).unwrap()).unwrap();
    assert_eq!(diags_view.0, diags_r1);
}

#[test]
fn wave3_item4_conditional_writes_and_section_subtree_isolation() {
    use collab_history::encode_host_conditional_transaction;
    use collab_types::{
        BlockRef, ComponentLifecycleKind, ComponentLifecycleState, KernelStateHash, MarkValue,
        PlacementTarget, TransactionPrecondition,
    };

    let mut rt = DocumentRuntime::new(
        DocumentId::from_bytes([0x41; 16]),
        ScopeId::from_bytes([0x42; 16]),
        actor("00000000000000000000000000000001"),
    );
    let quote_def = wave3_official_pinned("core.blockquote");
    let para_def = wave3_official_pinned("core.paragraph");

    // Create two sibling sections: Section A (with para_a) and Section B (with para_b).
    let h = rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let sec_a = created_component_of(
        &rt.execute(
            h,
            Command::CreateComponent {
                definition: quote_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: sec_a,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    let (para_a, text_a) = match rt
        .execute(
            h,
            Command::CreateComponent {
                definition: para_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap()
        .created
        .as_slice()
    {
        [CreatedIdentity::Component(c), CreatedIdentity::Text(t)] => (*c, *t),
        other => panic!("unexpected: {other:?}"),
    };
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: para_a,
            target: PlacementTarget::ComponentSlot {
                parent: sec_a,
                slot: "content".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    rt.execute(
        h,
        Command::InsertText {
            text_id: text_a,
            scalar_index: 0,
            text: "Section A".into(),
        },
    )
    .unwrap();

    let sec_b = created_component_of(
        &rt.execute(
            h,
            Command::CreateComponent {
                definition: quote_def,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: sec_b,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(sec_a),
            after: BlockRef::End,
        },
    )
    .unwrap();
    let (para_b, text_b) = match rt
        .execute(
            h,
            Command::CreateComponent {
                definition: para_def,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap()
        .created
        .as_slice()
    {
        [CreatedIdentity::Component(c), CreatedIdentity::Text(t)] => (*c, *t),
        other => panic!("unexpected: {other:?}"),
    };
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: para_b,
            target: PlacementTarget::ComponentSlot {
                parent: sec_b,
                slot: "content".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    rt.execute(
        h,
        Command::InsertText {
            text_id: text_b,
            scalar_index: 0,
            text: "Section B".into(),
        },
    )
    .unwrap();
    rt.commit(h).unwrap();

    // Capture all preconditions before an unrelated edit to Section B.
    let frontier_before = rt.graph.version().heads.clone();
    let state_hash_before = rt.state_hash().unwrap();
    let text_a_hash = rt.text_hash(text_a).unwrap();
    let subtree_a_hash = rt.subtree_hash(sec_a, true, true, None).unwrap();

    // Verify all 9 TransactionPrecondition variants hold right now.
    rt.evaluate_preconditions(&[
        TransactionPrecondition::FrontierEquals(frontier_before.clone()),
        TransactionPrecondition::StateHashEquals(state_hash_before),
        TransactionPrecondition::TextEquals {
            text_id: text_a,
            expected: "Section A".into(),
        },
        TransactionPrecondition::TextHashEquals {
            text_id: text_a,
            expected_sha256: text_a_hash,
        },
        TransactionPrecondition::ComponentLifecycle {
            component_id: sec_a,
            expected: Some(ComponentLifecycleState::Attached {
                target: PlacementTarget::ScopeRoot,
                index: 0,
            }),
        },
        TransactionPrecondition::ComponentLifecycleKind {
            component_id: sec_a,
            expected: ComponentLifecycleKind::Attached,
        },
        TransactionPrecondition::FieldValueEquals {
            component_id: para_a,
            field: "indent".into(),
            key: None,
            expected: MarkValue::Clear,
        },
        TransactionPrecondition::SlotChildrenEquals {
            target: PlacementTarget::ScopeRoot,
            expected_children: vec![sec_a, sec_b],
        },
        TransactionPrecondition::SubtreeHashEquals {
            component_id: sec_a,
            include_texts: true,
            include_comments: true,
            max_depth: None,
            expected_subtree_sha256: subtree_a_hash,
        },
    ])
    .unwrap();

    // Concurrent edit touches Section B only.
    rt.transact(
        TransactionMetadata::default(),
        &[Command::InsertText {
            text_id: text_b,
            scalar_index: 9,
            text: " updated".into(),
        }],
    )
    .unwrap();

    let hash_after_b = rt.state_hash().unwrap();
    let rev_after_b = rt.projection_cursor().revision();
    let seq_after_b = rt.next_sequence;

    // 1. StateHashEquals (old hash) fails with PreconditionFailed & zero mutation across all entry points.
    let stale_host_cmd = encode_host_conditional_transaction(
        &[TransactionPrecondition::StateHashEquals(state_hash_before)],
        &[Command::InsertText {
            text_id: text_a,
            scalar_index: 9,
            text: " nope".into(),
        }],
    )
    .unwrap();
    assert!(matches!(
        rt.transact_host_command(TransactionMetadata::default(), &stale_host_cmd),
        Err(CollabError::PreconditionFailed { .. })
    ));
    let cursor = rt.projection_cursor();
    assert!(matches!(
        rt.transact_projected_host_command(
            &cursor,
            TransactionMetadata::default(),
            &stale_host_cmd
        ),
        Err(CollabError::PreconditionFailed { .. })
    ));
    let mut persist_called = false;
    let gated_err = rt.transact_host_command_gated_deferred_hash(
        TransactionMetadata::default(),
        &stale_host_cmd,
        crate::budget::BudgetLimit::Hard,
        false,
        |_| {
            persist_called = true;
            Ok::<(), ()>(())
        },
    );
    assert!(matches!(
        gated_err,
        Err(crate::StagedCommitError::Runtime(
            CollabError::PreconditionFailed { .. }
        ))
    ));
    assert!(!persist_called);
    assert_eq!(rt.state_hash().unwrap(), hash_after_b);
    assert_eq!(rt.projection_cursor().revision(), rev_after_b);
    assert_eq!(rt.next_sequence, seq_after_b);

    // 2. Section A isolation: editing Section B broke StateHashEquals and FrontierEquals,
    //    yet SubtreeHashEquals + TextHashEquals on Section A STILL SUCCEED!
    let section_a_host_cmd = encode_host_conditional_transaction(
        &[
            TransactionPrecondition::SubtreeHashEquals {
                component_id: sec_a,
                include_texts: true,
                include_comments: true,
                max_depth: None,
                expected_subtree_sha256: subtree_a_hash,
            },
            TransactionPrecondition::TextHashEquals {
                text_id: text_a,
                expected_sha256: text_a_hash,
            },
            TransactionPrecondition::ComponentLifecycleKind {
                component_id: sec_a,
                expected: ComponentLifecycleKind::Attached,
            },
            TransactionPrecondition::SlotChildrenEquals {
                target: PlacementTarget::ScopeRoot,
                expected_children: vec![sec_a, sec_b],
            },
        ],
        &[Command::InsertText {
            text_id: text_a,
            scalar_index: 9,
            text: " clean".into(),
        }],
    )
    .unwrap();
    let committed = rt
        .transact_projected_host_command(
            &cursor,
            TransactionMetadata::default(),
            &section_a_host_cmd,
        )
        .unwrap();
    assert_eq!(rt.visible_text(text_a), "Section A clean");
    assert!(committed.batch.revision > rev_after_b);

    // 3. Re-running the same SubtreeHashEquals now fails because Section A changed!
    assert!(matches!(
        rt.transact_host_command(TransactionMetadata::default(), &section_a_host_cmd),
        Err(CollabError::PreconditionFailed { .. })
    ));

    // 4. Negative check for wrong StateHashEquals literal.
    assert!(matches!(
        rt.evaluate_preconditions(&[TransactionPrecondition::StateHashEquals(
            KernelStateHash::from_bytes([0xff; 32]),
        )]),
        Err(CollabError::PreconditionFailed { .. })
    ));
}

#[test]
fn wave3_item8_budget_report_tombstone_subtree_and_successor_id_map() {
    use collab_history::{
        decode_budget_report_view, decode_successor_id_map, encode_successor_id_map, BudgetTier,
    };
    use collab_snapshot::kernel::ComponentDefinition;
    use collab_types::{
        AuthoringPrivileges, BlockRef, ComponentLifecycleState, DefinitionKey, PinnedDefinitionKey,
        PlacementTarget, ProtectedAction, ProtectedDefinitionRule, ScopePolicyV1,
    };

    // 1. Fresh empty document MUST report BudgetTier::Ok (never HardLimit from BudgetUpper::UNKNOWN!).
    let mut rt = DocumentRuntime::new(
        DocumentId::from_bytes([0x81; 16]),
        ScopeId::from_bytes([0x82; 16]),
        actor("00000000000000000000000000000001"),
    );
    rt.set_authoring_privileges(AuthoringPrivileges::structural());
    let empty_report = decode_budget_report_view(&rt.budget_report_cbor()).unwrap();
    assert_eq!(empty_report.highest_tier, BudgetTier::Ok);
    assert_eq!(empty_report.dimensions.len(), 5);
    assert!(empty_report
        .dimensions
        .iter()
        .all(|d| d.tier == BudgetTier::Ok && d.hard_limit > 0 && d.reserve_limit <= d.hard_limit));

    // Register a custom min:1 container definition to prove tombstone_subtree handles min > 0 slots.
    let cv_map = |entries: Vec<(&str, CanonicalValue)>| -> CanonicalValue {
        let mut mapped: Vec<(CanonicalValue, CanonicalValue)> = entries
            .into_iter()
            .map(|(k, v)| (CanonicalValue::Text(k.into()), v))
            .collect();
        mapped.sort_by(|(a, _), (b, _)| {
            let (CanonicalValue::Text(ak), CanonicalValue::Text(bk)) = (a, b) else {
                unreachable!()
            };
            ak.len().cmp(&bk.len()).then_with(|| ak.cmp(bk))
        });
        CanonicalValue::Map(mapped)
    };
    let min1_manifest = cv_map(vec![
        ("manifest_format", CanonicalValue::Int(1)),
        (
            "type_id",
            CanonicalValue::Text("com.example.min-container".into()),
        ),
        ("schema_version", CanonicalValue::Int(1)),
        (
            "state_profile",
            CanonicalValue::Text("core.generic.v1".into()),
        ),
        ("capabilities", CanonicalValue::Array(vec![])),
        ("fields", cv_map(vec![])),
        (
            "slots",
            cv_map(vec![(
                "required",
                cv_map(vec![
                    (
                        "allowed_definitions",
                        CanonicalValue::Array(vec![cv_map(vec![
                            ("type_id", CanonicalValue::Text("core.paragraph".into())),
                            ("schema_version", CanonicalValue::Int(1)),
                        ])]),
                    ),
                    ("min", CanonicalValue::Int(1)),
                    ("max", CanonicalValue::Null),
                ]),
            )]),
        ),
        ("commands", CanonicalValue::Array(vec![])),
        ("anchors", CanonicalValue::Array(vec![])),
        (
            "migration_policy",
            CanonicalValue::Text("explicit_only".into()),
        ),
    ]);
    let min1_def = ComponentDefinition::from_manifest(min1_manifest.clone()).unwrap();
    let min1_pinned = PinnedDefinitionKey {
        type_id: min1_def.key().type_id.clone(),
        schema_version: min1_def.key().schema_version,
        definition_hash: min1_def.hash(),
    };
    rt.transact(
        TransactionMetadata::default(),
        &[Command::AppendRegistryDefinitions {
            definitions: vec![min1_manifest],
        }],
    )
    .unwrap();

    let quote_def = wave3_official_pinned("core.blockquote");
    let para_def = wave3_official_pinned("core.paragraph");

    // 2. Build FLOW blockquote subtree (with nested paragraph), tombstone_subtree, and undo restore!
    let h = rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let quote_id = created_component_of(
        &rt.execute(
            h,
            Command::CreateComponent {
                definition: quote_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: quote_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    let child_para = created_component_of(
        &rt.execute(
            h,
            Command::CreateComponent {
                definition: para_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    rt.execute(
        h,
        Command::AttachComponent {
            component_id: child_para,
            target: PlacementTarget::ComponentSlot {
                parent: quote_id,
                slot: "content".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    rt.commit(h).unwrap();

    let doc_read_q = collab_history::encode_read_query(&collab_history::ReadQuery::DocumentRead {
        include_texts: true,
        include_comments: true,
        include_detached: true,
        include_registry: false,
    })
    .unwrap();
    let doc_view_before_tomb = rt.read(&doc_read_q).unwrap();
    rt.tombstone_subtree(quote_id, true).unwrap();
    assert_eq!(
        rt.component_kernel.placement_lifecycle(quote_id),
        Some(ComponentLifecycleState::Tombstoned)
    );
    assert_eq!(
        rt.component_kernel.placement_lifecycle(child_para),
        Some(ComponentLifecycleState::Tombstoned)
    );
    // Single undo restores the entire FLOW subtree identically!
    assert!(rt.undo().unwrap().is_some());
    assert_eq!(
        rt.component_kernel.placement_lifecycle(quote_id),
        Some(ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            index: 0,
        })
    );
    assert_eq!(
        rt.component_kernel.placement_lifecycle(child_para),
        Some(ComponentLifecycleState::Attached {
            target: PlacementTarget::ComponentSlot {
                parent: quote_id,
                slot: "content".into(),
            },
            index: 0,
        })
    );
    assert_eq!(rt.read(&doc_read_q).unwrap(), doc_view_before_tomb);

    // 3. tombstone_subtree on a min:1 container succeeds cleanly (cascading required child after parent).
    let h_min = rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let min_parent = created_component_of(
        &rt.execute(
            h_min,
            Command::CreateComponent {
                definition: min1_pinned,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    rt.execute(
        h_min,
        Command::AttachComponent {
            component_id: min_parent,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(quote_id),
            after: BlockRef::End,
        },
    )
    .unwrap();
    let req_child = created_component_of(
        &rt.execute(
            h_min,
            Command::CreateComponent {
                definition: para_def.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            },
        )
        .unwrap(),
    );
    rt.execute(
        h_min,
        Command::AttachComponent {
            component_id: req_child,
            target: PlacementTarget::ComponentSlot {
                parent: min_parent,
                slot: "required".into(),
            },
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )
    .unwrap();
    rt.commit(h_min).unwrap();

    rt.tombstone_subtree(min_parent, false).unwrap();
    assert_eq!(
        rt.component_kernel.placement_lifecycle(min_parent),
        Some(ComponentLifecycleState::Tombstoned)
    );
    assert_eq!(
        rt.component_kernel.placement_lifecycle(req_child),
        Some(ComponentLifecycleState::Tombstoned)
    );

    // 4. Protected descendant refuses tombstone_subtree atomically (leaving parent AND child intact).
    let mut guarded = DocumentRuntime::new(
        DocumentId::from_bytes([0x83; 16]),
        ScopeId::from_bytes([0x84; 16]),
        actor("00000000000000000000000000000001"),
    );
    guarded.set_authoring_privileges(AuthoringPrivileges::structural());
    guarded
        .transact(
            TransactionMetadata::default(),
            &[Command::SetScopePolicy(ScopePolicyV1 {
                scope_root: None,
                protected_definitions: vec![ProtectedDefinitionRule {
                    definition: DefinitionKey::new("core.paragraph", 1),
                    protected_actions: BTreeSet::from([ProtectedAction::Tombstone]),
                    protected_fields: BTreeSet::new(),
                }],
                text_policy_overrides: Vec::new(),
            })],
        )
        .unwrap();
    let h_g = guarded
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let g_quote = created_component_of(
        &guarded
            .execute(
                h_g,
                Command::CreateComponent {
                    definition: quote_def,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
            )
            .unwrap(),
    );
    guarded
        .execute(
            h_g,
            Command::AttachComponent {
                component_id: g_quote,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        )
        .unwrap();
    let g_para = created_component_of(
        &guarded
            .execute(
                h_g,
                Command::CreateComponent {
                    definition: para_def,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
            )
            .unwrap(),
    );
    guarded
        .execute(
            h_g,
            Command::AttachComponent {
                component_id: g_para,
                target: PlacementTarget::ComponentSlot {
                    parent: g_quote,
                    slot: "content".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        )
        .unwrap();
    guarded.commit(h_g).unwrap();
    guarded.set_authoring_privileges(AuthoringPrivileges::default());
    let g_hash_before = guarded.state_hash().unwrap();
    assert!(matches!(
        guarded.tombstone_subtree(g_quote, false),
        Err(CollabError::PermissionDenied { .. })
    ));
    assert_eq!(guarded.state_hash().unwrap(), g_hash_before);

    // 5. SuccessorIdMap produced by seed_successor_from_snapshot round-trips canonically!
    let snap = rt.current_snapshot();
    let seeded = crate::seed_successor_from_snapshot(
        &snap,
        DocumentId::from_bytes([0x85; 16]),
        ScopeId::from_bytes([0x86; 16]),
        actor("00000000000000000000000000000009"),
    )
    .unwrap();
    let encoded_map = encode_successor_id_map(&seeded.id_map).unwrap();
    let decoded_map = decode_successor_id_map(&encoded_map).unwrap();
    assert_eq!(decoded_map, seeded.id_map);
    assert!(!decoded_map.components.is_empty());
}

#[test]
fn wave3_item7_large_insert_text_utf8_split_and_chunked_commits() {
    use collab_history::{decode_atomic_group_extension, ATOMIC_GROUP_EXTENSION_KIND};
    use collab_types::{BlockRef, PlacementTarget};

    // 1. InsertText > 256 KiB containing multi-byte UTF-8 characters straddling the 256 KiB boundary.
    let mut rt = DocumentRuntime::new(
        DocumentId::from_bytes([0x71; 16]),
        ScopeId::from_bytes([0x72; 16]),
        actor("00000000000000000000000000000001"),
    );
    let mut peer = DocumentRuntime::new(
        DocumentId::from_bytes([0x71; 16]),
        ScopeId::from_bytes([0x72; 16]),
        actor("00000000000000000000000000000002"),
    );
    let root_create = rt
        .transact(
            TransactionMetadata {
                undoable: false,
                ..TransactionMetadata::default()
            },
            &[Command::CreateRootText],
        )
        .unwrap();
    let text_id = match root_create.created.as_slice() {
        [CreatedIdentity::RootText(tid)] => *tid,
        other => panic!("unexpected: {other:?}"),
    };
    peer.apply_change(&root_create.outbound_change).unwrap();

    // Construct ~600 KiB UTF-8 payload with 4-byte emoji + 2-byte accented chars across 256 KiB boundaries.
    let unit = "aé🚀"; // 1 + 2 + 4 = 7 bytes, 3 scalars
    let large_text: String = unit.repeat(90_000); // 630,000 bytes > 2 * 256 KiB
    assert!(large_text.len() > 2 * collab_types::MAX_INSERT_RUN_BYTES_V1);

    let big_commit = rt
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: large_text.clone(),
            }],
        )
        .unwrap();
    let big_body = ChangeBody::decode_canonical(&big_commit.outbound_change).unwrap();
    assert!(
        big_body.operations().len() >= 3,
        "630 KiB InsertText must split into >=3 chained TextInsertRun ops"
    );
    assert_eq!(rt.visible_text(text_id), large_text);

    // Replicate to peer and verify byte-identical canonical state hash.
    peer.apply_change(&big_commit.outbound_change).unwrap();
    assert_eq!(peer.visible_text(text_id), large_text);
    assert_eq!(peer.state_hash().unwrap(), rt.state_hash().unwrap());

    // 1-step undo deletes all split runs atomically!
    let undo_commit = rt
        .undo()
        .unwrap()
        .expect("large InsertText must be undoable");
    assert_eq!(rt.visible_text(text_id), "");
    peer.apply_change(&undo_commit.outbound_change).unwrap();
    assert_eq!(peer.visible_text(text_id), "");
    assert_eq!(peer.state_hash().unwrap(), rt.state_hash().unwrap());

    // 2. Multi-change atomic chunked commit exceeding 4,096 ops (> 2,048 ops/chunk ceiling).
    let mut chunk_rt = DocumentRuntime::new(
        DocumentId::from_bytes([0x73; 16]),
        ScopeId::from_bytes([0x74; 16]),
        actor("00000000000000000000000000000001"),
    );
    let mut chunk_peer = DocumentRuntime::new(
        DocumentId::from_bytes([0x73; 16]),
        ScopeId::from_bytes([0x74; 16]),
        actor("00000000000000000000000000000002"),
    );
    let para_def = wave3_official_pinned("core.paragraph");

    // Create + attach 2,200 paragraphs = 4,400 operations (> 4,096 single-change limit, 3 chunks of <=2,048 ops).
    let count = 2_200usize;
    let h_fail = chunk_rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let mut prev_cid: Option<ComponentId> = None;
    for _ in 0..count {
        let created = chunk_rt
            .execute(
                h_fail,
                Command::CreateComponent {
                    definition: para_def.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
            )
            .unwrap();
        let cid = created_component_of(&created);
        let before = prev_cid.map_or(BlockRef::Start, BlockRef::Component);
        chunk_rt
            .execute(
                h_fail,
                Command::AttachComponent {
                    component_id: cid,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after: BlockRef::End,
                },
            )
            .unwrap();
        prev_cid = Some(cid);
    }

    // 2a. Persist failure rolls back ALL chunks atomically (zero state/sequence/undo mutation).
    let hash_before = chunk_rt.state_hash().unwrap();
    let seq_before = chunk_rt.next_sequence;
    let undo_before = chunk_rt.undo_depth();
    let fail_res =
        chunk_rt.commit_transaction_chunked_gated_deferred_hash(h_fail, false, |records| {
            assert!(records.len() >= 3);
            Err("simulated provider outage")
        });
    assert!(matches!(
        fail_res,
        Err(crate::StagedCommitError::Persist(_))
    ));
    assert_eq!(chunk_rt.state_hash().unwrap(), hash_before);
    assert_eq!(chunk_rt.next_sequence, seq_before);
    assert_eq!(chunk_rt.undo_depth(), undo_before);
    assert!(chunk_rt
        .children_view(&PlacementTarget::ScopeRoot)
        .unwrap()
        .is_empty());
    chunk_rt.abort(h_fail).unwrap();

    // 2b. Successful chunked commit produces >=3 chained valid ChangeRecords with atomic-group metadata.
    let h_ok = chunk_rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let mut prev_cid_ok: Option<ComponentId> = None;
    for _ in 0..count {
        let created = chunk_rt
            .execute(
                h_ok,
                Command::CreateComponent {
                    definition: para_def.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
            )
            .unwrap();
        let cid = created_component_of(&created);
        let before = prev_cid_ok.map_or(BlockRef::Start, BlockRef::Component);
        chunk_rt
            .execute(
                h_ok,
                Command::AttachComponent {
                    component_id: cid,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after: BlockRef::End,
                },
            )
            .unwrap();
        prev_cid_ok = Some(cid);
    }

    let mut persisted_count = 0usize;
    let committed = chunk_rt
        .commit_transaction_chunked_gated_deferred_hash(h_ok, false, |records| {
            persisted_count = records.len();
            Ok::<(), ()>(())
        })
        .unwrap();
    let n_chunks = committed.changes.len();
    assert!(n_chunks >= 3, "4,400 ops must split into >=3 chunks");
    assert_eq!(persisted_count, n_chunks);
    assert_eq!(
        chunk_rt
            .children_view(&PlacementTarget::ScopeRoot)
            .unwrap()
            .len(),
        count
    );
    assert_eq!(
        chunk_rt.undo_depth(),
        1,
        "chunked commit must record ONE undo group"
    );

    let shared_tx_id = committed.changes[0].body().transaction_id();
    for (idx, record) in committed.changes.iter().enumerate() {
        let body = record.body();
        assert!(body.operations().len() <= crate::CHUNK_MAX_OPS);
        assert!(record.canonical_bytes().len() <= crate::CHUNK_MAX_BYTES);
        assert_eq!(body.transaction_id(), shared_tx_id);
        assert_eq!(body.actor_sequence(), seq_before + idx as u64);
        if idx > 0 {
            assert_eq!(body.dependencies(), &[committed.changes[idx - 1].id()]);
        }
        let ext = body
            .metadata()
            .extension
            .as_ref()
            .expect("multi-chunk commit must carry atomic-group extension");
        let parsed = decode_atomic_group_extension(ext).unwrap().unwrap();
        assert_eq!(parsed.group_id, committed.group_id);
        assert_eq!(parsed.index, idx as u64);
        assert_eq!(parsed.count, n_chunks as u64);
        assert_eq!(
            crate::ATOMIC_GROUP_EXTENSION_KIND,
            ATOMIC_GROUP_EXTENSION_KIND
        );

        // Replicate each chunk into chunk_peer.
        chunk_peer
            .apply_change_deferred_hash(record.canonical_bytes())
            .unwrap();
    }
    assert_eq!(
        chunk_peer.state_hash().unwrap(),
        chunk_rt.state_hash().unwrap()
    );

    // 1-step undo reverses the entire chunked transaction cleanly!
    let undo_chunked = chunk_rt.undo_to_mark_deferred_hash(0).unwrap();
    assert!(!undo_chunked.changes.is_empty());
    assert!(chunk_rt
        .children_view(&PlacementTarget::ScopeRoot)
        .unwrap()
        .is_empty());
    assert_eq!(chunk_rt.undo_depth(), 0);
    for rec in &undo_chunked.changes {
        chunk_peer.apply_change_deferred_hash(rec).unwrap();
    }
    assert_eq!(
        chunk_peer.state_hash().unwrap(),
        chunk_rt.state_hash().unwrap()
    );
}

#[test]
fn wave3_m5a_document_read_filters_comments_to_included_texts() {
    use collab_history::{decode_document_view, encode_read_query, ReadQuery};
    use collab_types::{BlockRef, MetadataValue, PlacementTarget};

    let mut rt = DocumentRuntime::new(
        DocumentId::from_bytes([0x5a; 16]),
        ScopeId::from_bytes([0x5b; 16]),
        actor("0000000000000000000000000000005a"),
    );
    let para_ref = wave3_official_pinned("core.paragraph");

    // Create root text + 3 paragraphs (attached, detached, tombstoned).
    let root_text = seed_root(&mut rt, "root-text");
    let make_para = |rt: &mut DocumentRuntime| -> (ComponentId, TextId) {
        let h = rt
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let c = rt
            .execute(
                h,
                Command::CreateComponent {
                    definition: para_ref.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                },
            )
            .unwrap();
        let (cid, tid) = match c.created.as_slice() {
            [CreatedIdentity::Component(c), CreatedIdentity::Text(t)] => (*c, *t),
            other => panic!("unexpected paragraph created: {other:?}"),
        };
        rt.execute(
            h,
            Command::AttachComponent {
                component_id: cid,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        )
        .unwrap();
        rt.commit(h).unwrap();
        (cid, tid)
    };

    let (_attached_cid, attached_tid) = make_para(&mut rt);
    let (detached_cid, detached_tid) = make_para(&mut rt);
    let (tomb_cid, tomb_tid) = make_para(&mut rt);

    let add_comment = |rt: &mut DocumentRuntime, tid: TextId, body: &str| -> CommentId {
        if rt.visible_text(tid).is_empty() {
            rt.transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: tid,
                    scalar_index: 0,
                    text: "hello".into(),
                }],
            )
            .unwrap();
        }
        let c = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateTextComment {
                    text_id: tid,
                    start_scalar: 0,
                    end_scalar: 4,
                    body: body.into(),
                    created_by: MetadataValue::Text("alice".into()),
                    quoted_context: None,
                }],
            )
            .unwrap();
        c.created
            .iter()
            .find_map(|id| match id {
                CreatedIdentity::Comment(cid) => Some(*cid),
                _ => None,
            })
            .unwrap()
    };

    let c_root = add_comment(&mut rt, root_text, "root comment");
    let c_attached = add_comment(&mut rt, attached_tid, "attached comment");
    let c_detached = add_comment(&mut rt, detached_tid, "detached comment");
    let c_tomb = add_comment(&mut rt, tomb_tid, "tombstoned comment");

    rt.transact(
        TransactionMetadata::default(),
        &[
            Command::DetachComponent {
                component_id: detached_cid,
            },
            Command::TombstoneComponent {
                component_id: tomb_cid,
            },
        ],
    )
    .unwrap();

    // 1. include_detached=false, include_texts=true -> only c_root and c_attached.
    let q1 = encode_read_query(&ReadQuery::DocumentRead {
        include_texts: true,
        include_comments: true,
        include_detached: false,
        include_registry: false,
    })
    .unwrap();
    let v1 = decode_document_view(&rt.read(&q1).unwrap()).unwrap();
    let ids1: BTreeSet<CommentId> = v1.comments.iter().map(|c| c.comment_id).collect();
    assert_eq!(
        ids1,
        BTreeSet::from([c_root, c_attached]),
        "DocumentRead(include_detached=false) must exclude comments on detached and tombstoned components"
    );

    // 2. include_detached=false, include_texts=false, include_comments=true -> still filtered!
    let q2 = encode_read_query(&ReadQuery::DocumentRead {
        include_texts: false,
        include_comments: true,
        include_detached: false,
        include_registry: false,
    })
    .unwrap();
    let v2 = decode_document_view(&rt.read(&q2).unwrap()).unwrap();
    assert!(v2.texts.is_empty());
    let ids2: BTreeSet<CommentId> = v2.comments.iter().map(|c| c.comment_id).collect();
    assert_eq!(ids2, BTreeSet::from([c_root, c_attached]));

    // 3. include_detached=true -> includes c_detached, still excludes c_tomb.
    let q3 = encode_read_query(&ReadQuery::DocumentRead {
        include_texts: true,
        include_comments: true,
        include_detached: true,
        include_registry: false,
    })
    .unwrap();
    let v3 = decode_document_view(&rt.read(&q3).unwrap()).unwrap();
    let ids3: BTreeSet<CommentId> = v3.comments.iter().map(|c| c.comment_id).collect();
    assert_eq!(
        ids3,
        BTreeSet::from([c_root, c_attached, c_detached]),
        "DocumentRead(include_detached=true) must still exclude comments on tombstoned components"
    );
    assert!(!ids3.contains(&c_tomb));
}
