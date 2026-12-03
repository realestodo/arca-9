//! Runtime tests: snapshot (RM4.2 item 1 split).

use super::*;
use crate::document::DocumentRuntime;
use collab_history::ChangeBody;
use collab_types::{ActorId, CanonicalValue};

#[test]
fn borrow_based_state_hash_matches_owned_snapshot_hash() {
    // SC-1: the borrow-based state_hash must be byte-identical to hashing an
    // owned snapshot across texts, comments, datasets, and views.
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "anchor target");
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateTextComment {
                text_id,
                start_scalar: 0,
                end_scalar: 6,
                body: "review".into(),
                created_by: MetadataValue::Text("tester".into()),
                quoted_context: Some("anchor".into()),
            }],
        )
        .unwrap();
    create_dataset_with_views(
        &mut runtime,
        &[("row-1", "score", DatasetCellValue::Int(7))],
    );
    assert_eq!(
        runtime.state_hash().unwrap(),
        runtime.current_snapshot().state_hash().unwrap(),
    );
}

#[test]
fn typing_into_a_collapsed_fixed_mark_keeps_the_snapshot_valid() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut runtime, "abc");
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id,
                start_scalar: 1,
                end_scalar: 1,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "X".into(),
            }],
        )
        .unwrap();
    assert_eq!(runtime.visible_text(text_id), "aXbc");
    let bytes = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    Snapshot::decode_canonical(&bytes).unwrap();
}

#[test]
fn runtime_from_snapshot_accepts_tail_after_compacted_actor_prefix() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let actor_id = actor("0000000000000000000000000000000a");
    let mut source = DocumentRuntime::new(document_id, scope_id, actor_id);
    let text_id = seed_root(&mut source, "a");
    source
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "b".into(),
            }],
        )
        .unwrap();
    let snapshot =
        Snapshot::decode_canonical(&source.current_snapshot().snapshot_blob_bytes().unwrap())
            .unwrap();

    let tail = source
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "c".into(),
            }],
        )
        .unwrap();
    let mut restored = DocumentRuntime::from_snapshot(snapshot, actor_id).unwrap();
    let result = restored.apply_change(&tail.outbound_change).unwrap();

    assert_eq!(result.accepted_changes, 1);
    assert_eq!(result.pending_changes, 0);
    assert_eq!(restored.visible_text(text_id), "abc");
    assert_eq!(restored.state_hash().unwrap(), source.state_hash().unwrap());

    let next = restored
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "d".into(),
            }],
        )
        .unwrap();
    let body = ChangeBody::decode_canonical(&next.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 4);
}

#[test]
fn concurrent_marks_have_delivery_independent_state_hash() {
    let mut base = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut base, "ab");

    let mut a = base.clone();
    a.set_actor(actor("0000000000000000000000000000000a"));
    let ca = a
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id,
                start_scalar: 0,
                end_scalar: 2,
                key: "core.color".into(),
                value: CanonicalValue::Text("red".into()),
                boundary_mode: MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();

    let mut b = base.clone();
    b.set_actor(actor("0000000000000000000000000000000b"));
    let cb = b
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id,
                start_scalar: 0,
                end_scalar: 2,
                key: "core.color".into(),
                value: CanonicalValue::Text("blue".into()),
                boundary_mode: MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();

    let mut r1 = base.clone();
    r1.apply_change(&ca.outbound_change).unwrap();
    r1.apply_change(&cb.outbound_change).unwrap();
    let mut r2 = base;
    r2.apply_change(&cb.outbound_change).unwrap();
    r2.apply_change(&ca.outbound_change).unwrap();
    assert_eq!(r1.state_hash().unwrap(), r2.state_hash().unwrap());
}

#[test]
fn current_snapshot_wrapper_cache_produces_exact_canonical_bytes() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut runtime);
    for index in 0..5i64 {
        runtime
            .transact(
                TransactionMetadata::default(),
                &[sugar::set_dataset_cell_command(
                    dataset_id,
                    &format!("row-{index}"),
                    "score",
                    &DatasetCellValue::Int(index),
                )
                .unwrap()],
            )
            .unwrap();
    }
    // The decoder proves exact canonical bytes (wrapper order checks plus
    // nested byte equality), so a successful round trip proves the
    // wrapper-entry splices are byte-identical to the inline encoding.
    let blob = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    assert_eq!(decoded.snapshot_blob_bytes().unwrap(), blob);
    assert_eq!(decoded.state_hash().unwrap(), runtime.state_hash().unwrap());

    // Restore mixes compacted coverage with new live changes: the cache
    // must keep splicing exact bytes across both entry kinds.
    let mut restored =
        DocumentRuntime::from_snapshot(decoded, actor("00000000000000000000000000000002")).unwrap();
    for index in 0..3i64 {
        restored
            .transact(
                TransactionMetadata::default(),
                &[sugar::set_dataset_cell_command(
                    dataset_id,
                    &format!("tail-{index}"),
                    "score",
                    &DatasetCellValue::Int(100 + index),
                )
                .unwrap()],
            )
            .unwrap();
    }
    let tail_blob = restored.current_snapshot().snapshot_blob_bytes().unwrap();
    let tail_decoded = Snapshot::decode_canonical(&tail_blob).unwrap();
    assert_eq!(tail_decoded.snapshot_blob_bytes().unwrap(), tail_blob);
    assert_eq!(
        tail_decoded.state_hash().unwrap(),
        restored.state_hash().unwrap()
    );
}

#[test]
fn non_ascending_dependency_change_is_rejected_and_merge_encodes_identically() {
    let mut base = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut base);
    let mut writer_a = base.clone();
    writer_a.set_actor(actor("0000000000000000000000000000000a"));
    let write_a = writer_a
        .transact(
            TransactionMetadata::default(),
            &[sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "score",
                &DatasetCellValue::Int(1),
            )
            .unwrap()],
        )
        .unwrap()
        .outbound_change;
    let mut writer_b = base.clone();
    writer_b.set_actor(actor("0000000000000000000000000000000b"));
    let write_b = writer_b
        .transact(
            TransactionMetadata::default(),
            &[sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "score",
                &DatasetCellValue::Int(2),
            )
            .unwrap()],
        )
        .unwrap()
        .outbound_change;
    let mut replica = base.clone();
    replica.apply_change(&write_a).unwrap();
    replica.apply_change(&write_b).unwrap();

    // A merge commit over both concurrent heads carries two dependencies.
    // The same change rewritten into descending, duplicated wire order
    // would hash to a second ChangeId, so it is rejected at decode.
    let mut author = replica.clone();
    author.set_actor(actor("0000000000000000000000000000000c"));
    let natural = author
        .transact(
            TransactionMetadata::default(),
            &[sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "score",
                &DatasetCellValue::Int(3),
            )
            .unwrap()],
        )
        .unwrap()
        .outbound_change;
    let crafted = reverse_and_duplicate_dependencies(&natural);
    assert_ne!(crafted, natural);
    let before = replica.state_hash().unwrap();
    assert!(matches!(
        replica.apply_change(&crafted),
        Err(CollabError::Structural(_))
    ));
    assert_eq!(replica.state_hash().unwrap(), before);
    let result = replica.apply_change(&natural).unwrap();
    assert_eq!(result.accepted_changes, 1);
    assert_eq!(result.pending_changes, 0);

    assert_incremental_encoding_matches_rebuild(&replica);
    let blob = replica.current_snapshot().snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    let restored =
        DocumentRuntime::from_snapshot(decoded, actor("0000000000000000000000000000000d")).unwrap();
    assert_eq!(
        restored.state_hash().unwrap(),
        replica.state_hash().unwrap()
    );
    assert_incremental_encoding_matches_rebuild(&restored);
}

#[test]
fn snapshot_sharing_isolates_captured_state_from_later_mutations() {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut runtime);
    let text_id = seed_root(&mut runtime, "shared");
    let captured = runtime.current_snapshot();
    let captured_blob = captured.snapshot_blob_bytes().unwrap();
    let captured_hash = captured.state_hash().unwrap();

    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "mutated ".into(),
            }],
        )
        .unwrap();
    runtime
        .transact(
            TransactionMetadata::default(),
            &[sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "score",
                &DatasetCellValue::Int(7),
            )
            .unwrap()],
        )
        .unwrap();

    assert_eq!(
        captured.snapshot_blob_bytes().unwrap(),
        captured_blob,
        "a captured snapshot must keep its exact bytes across later runtime mutations"
    );
    assert_eq!(captured.state_hash().unwrap(), captured_hash);
    assert_ne!(runtime.state_hash().unwrap(), captured_hash);
    assert_incremental_encoding_matches_rebuild(&runtime);
}

#[test]
fn randomized_traces_keep_incremental_and_rebuilt_encodings_identical() {
    let mut seed = 42u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for trace in 0u8..6 {
        let mut author = DocumentRuntime::new(
            DocumentId::default(),
            ScopeId::default(),
            actor("00000000000000000000000000000001"),
        );
        let created = author
            .transact(
                TransactionMetadata::default(),
                &[author.dataset_command(&dataset_fields())],
            )
            .unwrap();
        let dataset_id = created_component_of_commit(&created);
        let create_dataset = created.outbound_change;
        let seed_change_seed = author.seed_root_text("trace").unwrap();
        let text_id = created_root_text_of(&seed_change_seed);
        let seed_change = seed_change_seed.outbound_change;
        let mut replica = DocumentRuntime::new(
            DocumentId::default(),
            ScopeId::default(),
            actor("00000000000000000000000000000002"),
        );
        // Deliver the two setup changes so both replicas share the base.
        replica.apply_change(&create_dataset).unwrap();
        replica.apply_change(&seed_change).unwrap();

        let mut outbound: Vec<Vec<u8>> = Vec::new();
        for step in 0..20u32 {
            let roll = next() % 3;
            let commit = if roll == 0 {
                let visible = author.visible_text(text_id).chars().count();
                let scalar_index = (next() as usize) % (visible + 1);
                author
                    .transact(
                        TransactionMetadata::default(),
                        &[Command::InsertText {
                            text_id,
                            scalar_index,
                            text: format!("s{step}-"),
                        }],
                    )
                    .unwrap()
            } else {
                let row = next() % 4;
                author
                    .transact(
                        TransactionMetadata::default(),
                        &[sugar::set_dataset_cell_command(
                            dataset_id,
                            &format!("row-{row}"),
                            "score",
                            &DatasetCellValue::Int((next() % 1000) as i64),
                        )
                        .unwrap()],
                    )
                    .unwrap()
            };
            outbound.push(commit.outbound_change);
            if step % 5 == 4 {
                // Deliver the batch in reversed order so later changes sit
                // pending until their dependencies promote them.
                for change in outbound.drain(..).rev() {
                    replica.apply_change(&change).unwrap();
                }
                assert_incremental_encoding_matches_rebuild(&author);
                assert_incremental_encoding_matches_rebuild(&replica);
            }
        }
        for change in outbound.drain(..) {
            replica.apply_change(&change).unwrap();
        }
        assert_eq!(author.state_hash().unwrap(), replica.state_hash().unwrap());

        // One non-canonical wire ordering per trace: reversed, duplicated
        // dependencies from a third writer, applied to both replicas.
        let mut third = replica.clone();
        third.set_actor(actor("0000000000000000000000000000000e"));
        let natural = third
            .transact(
                TransactionMetadata::default(),
                &[sugar::set_dataset_cell_command(
                    dataset_id,
                    &format!("trace-{trace}"),
                    "score",
                    &DatasetCellValue::Int(i64::from(trace)),
                )
                .unwrap()],
            )
            .unwrap()
            .outbound_change;
        if collab_history::ChangeBody::decode_canonical(&natural)
            .unwrap()
            .dependencies()
            .len()
            >= 2
        {
            let crafted = reverse_and_duplicate_dependencies(&natural);
            author.apply_change(&crafted).unwrap();
            replica.apply_change(&crafted).unwrap();
        } else {
            author.apply_change(&natural).unwrap();
            replica.apply_change(&natural).unwrap();
        }
        assert_eq!(author.state_hash().unwrap(), replica.state_hash().unwrap());
        assert_incremental_encoding_matches_rebuild(&author);
        assert_incremental_encoding_matches_rebuild(&replica);

        let blob = replica.current_snapshot().snapshot_blob_bytes().unwrap();
        let decoded = Snapshot::decode_canonical(&blob).unwrap();
        let restored =
            DocumentRuntime::from_snapshot(decoded, actor("0000000000000000000000000000000f"))
                .unwrap();
        assert_eq!(
            restored.state_hash().unwrap(),
            replica.state_hash().unwrap()
        );
    }
}

#[test]
fn compacted_and_never_compacted_runtimes_converge_byte_for_byte() {
    let document_id = DocumentId::from_bytes([111; 16]);
    let scope_id = ScopeId::from_bytes([112; 16]);
    let mut author = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([114; 16]));
    let text_id = predicted_root_text(&author);
    let mut concurrent =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([115; 16]));
    let mut prefix = Vec::new();
    for index in 0..4usize {
        // The first change of the prefix creates the root text (rule I4).
        let mut commands = Vec::new();
        if index == 0 {
            commands.push(Command::CreateRootText);
        }
        commands.push(Command::InsertText {
            text_id,
            scalar_index: index,
            text: "p".into(),
        });
        prefix.push(
            author
                .transact(TransactionMetadata::default(), &commands)
                .unwrap()
                .outbound_change,
        );
    }
    // A concurrent same-text change from another replica that saw only
    // the first half of the prefix (cross-seam concurrency).
    for change in prefix.iter().take(2) {
        concurrent
            .apply_change_silent_deferred_hash(change)
            .unwrap();
    }
    let concurrent_change = concurrent
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "c".into(),
            }],
        )
        .unwrap()
        .outbound_change;
    let tail = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 4,
                text: "t".into(),
            }],
        )
        .unwrap()
        .outbound_change;

    let mut compacting =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([116; 16]));
    let mut plain = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([116; 16]));
    for change in &prefix {
        compacting
            .apply_change_silent_deferred_hash(change)
            .unwrap();
        plain.apply_change_silent_deferred_hash(change).unwrap();
    }
    let snapshot_before = compacting.current_snapshot().snapshot_blob_bytes().unwrap();
    let compacted = compacting.compact_proven_history().unwrap();
    assert_eq!(compacted, 4);
    assert!(compacting.graph().accepted().is_empty());
    // Snapshot bytes are identical immediately after compaction.
    let snapshot_after = compacting.current_snapshot().snapshot_blob_bytes().unwrap();
    assert_eq!(snapshot_before, snapshot_after);

    // Both runtimes accept the same tail, cross-seam concurrency, and
    // redelivery, and converge byte for byte.
    for change in [&tail, &concurrent_change, &prefix[2]] {
        let compacting_result = compacting
            .apply_change_silent_deferred_hash(change)
            .unwrap();
        let plain_result = plain.apply_change_silent_deferred_hash(change).unwrap();
        assert_eq!(
            compacting_result.accepted_changes,
            plain_result.accepted_changes
        );
        assert_eq!(
            compacting_result.pending_changes,
            plain_result.pending_changes
        );
    }
    assert_eq!(
        compacting.state_hash().unwrap(),
        plain.state_hash().unwrap()
    );
    assert_eq!(
        compacting.visible_text(text_id),
        plain.visible_text(text_id)
    );
    assert_eq!(
        compacting.current_snapshot().snapshot_blob_bytes().unwrap(),
        plain.current_snapshot().snapshot_blob_bytes().unwrap()
    );

    // A rebuild-demanding path after compaction replays only the live
    // tail on top of the folded base: force a rebuild via a semantic
    // quarantine of a later-promoted record is exercised elsewhere; here
    // pin that rebuild_materialized_state coverage still holds by
    // undoing a LIVE change (undo captures before-values and replays).
    let undo = compacting.undo_change(
        ChangeRecord::decode(&tail).unwrap().id(),
        TransactionMetadata::default(),
    );
    assert!(undo.is_ok());
}

#[test]
fn compact_history_up_to_preserves_concurrent_tail_across_later_rebuild() {
    let document_id = DocumentId::from_bytes([117; 16]);
    let scope_id = ScopeId::from_bytes([118; 16]);
    let actor_a = ActorId::from_bytes([119; 16]);
    let actor_b = ActorId::from_bytes([120; 16]);

    let mut author_a = DocumentRuntime::new(document_id, scope_id, actor_a);
    let t1 = author_a.seed_root_text("hello").unwrap();
    let text_id = match t1.created.as_slice() {
        [collab_types::CreatedIdentity::RootText(id)] => *id,
        other => panic!("expected RootText, got {other:?}"),
    };
    let t2 = author_a
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 5,
                text: " world".into(),
            }],
        )
        .unwrap();

    let mut compacting =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([121; 16]));
    let mut reference = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([121; 16]));

    compacting
        .apply_change_silent_deferred_hash(&t1.outbound_change)
        .unwrap();
    reference
        .apply_change_silent_deferred_hash(&t1.outbound_change)
        .unwrap();

    let snap_v1 = compacting.capture_snapshot_unencoded();
    let base_v1: crate::RebuildBaseHandle = compacting.capture_rebuild_base();

    compacting
        .apply_change_silent_deferred_hash(&t2.outbound_change)
        .unwrap();
    reference
        .apply_change_silent_deferred_hash(&t2.outbound_change)
        .unwrap();

    let compacted = compacting.compact_history_up_to(&snap_v1, base_v1).unwrap();
    assert_eq!(compacted, 1);
    assert!(!compacting.graph().accepted().contains_key(&t1.change_id));
    assert!(compacting.graph().accepted().contains_key(&t2.change_id));

    // Author an actor fork on actor_b at sequence 1 after (t1, t2) so applying high_id then low_id
    // forces `rebuild_materialized_state` over `rebuild_base (v1) + remaining accepted tail (t2 + low_id)`.
    let mut fork_b1 = reference.clone();
    fork_b1.set_actor(actor_b);
    let f1 = fork_b1
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 11,
                text: "!".into(),
            }],
        )
        .unwrap();

    let mut fork_b2 = reference.clone();
    fork_b2.set_actor(actor_b);
    let f2 = fork_b2
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 11,
                text: "?".into(),
            }],
        )
        .unwrap();

    let (high_fork, low_fork, winner_suffix) = if f1.change_id > f2.change_id {
        (&f1.outbound_change, &f2.outbound_change, "?")
    } else {
        (&f2.outbound_change, &f1.outbound_change, "!")
    };

    compacting.apply_change(high_fork).unwrap();
    reference.apply_change(high_fork).unwrap();
    compacting.apply_change(low_fork).unwrap();
    reference.apply_change(low_fork).unwrap();

    assert_eq!(
        compacting.visible_text(text_id),
        format!("hello world{winner_suffix}")
    );
    assert_eq!(
        compacting.state_hash().unwrap(),
        reference.state_hash().unwrap()
    );
}
