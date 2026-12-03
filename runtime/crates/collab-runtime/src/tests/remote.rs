//! Runtime tests: remote (RM4.2 item 1 split).

use super::*;
use crate::document::DocumentRuntime;
use crate::overlay::MaterializedRefs;
use crate::patches::diff_materialized_to_patches;
use collab_history::{ChangeBody, ChangeBodyInit};
use collab_types::{
    ActorId, AtomInterval, AtomRef, CanonicalValue, LimitKind, Operation, TextDeleteAtoms,
    TextInsertRun,
};

#[test]
fn pending_lower_fork_rebuilds_materialized_state_and_journal() {
    fn apply_with_mode(
        runtime: &mut DocumentRuntime,
        change: &[u8],
        emit_patches: bool,
    ) -> (usize, usize, Vec<Patch>) {
        if emit_patches {
            let result = runtime.apply_change_deferred_hash(change).unwrap();
            (
                result.accepted_changes,
                result.pending_changes,
                result.patches,
            )
        } else {
            let result = runtime.apply_change_silent_deferred_hash(change).unwrap();
            (result.accepted_changes, result.pending_changes, Vec::new())
        }
    }

    let document_id = DocumentId::from_bytes([0x47; 16]);
    let scope_id = ScopeId::from_bytes([0x48; 16]);
    let fork_actor = actor("0000000000000000000000000000004a");
    let dependency_actor = actor("0000000000000000000000000000004b");
    let mut base = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000001"),
    );
    let created = base
        .transact(
            TransactionMetadata::default(),
            &[base.dataset_command(&dataset_fields())],
        )
        .unwrap();
    let dataset_id = created_component_of_commit(&created);
    let create_id = created.change_id;

    let dependency_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: dependency_actor,
        actor_sequence: 1,
        dependencies: vec![create_id],
        transaction_id: TransactionId::from_bytes([0xd0; 16]),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier],
    })
    .unwrap();
    let dependency_id = dependency_body.change_id().unwrap();
    let dependency_bytes = dependency_body.canonical_bytes().unwrap();

    let make_fork = |nonce: u8, value: i64, wait_for_dependency: bool| {
        let mut dependencies = vec![create_id];
        if wait_for_dependency {
            dependencies.push(dependency_id);
        }
        let body = ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id: fork_actor,
            actor_sequence: 1,
            dependencies,
            transaction_id: TransactionId::from_bytes([nonce; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![cell_write_operation(dataset_id, "row", "score", value)],
        })
        .unwrap();
        (body.change_id().unwrap(), body.canonical_bytes().unwrap())
    };
    let high = (1u8..=64)
        .map(|nonce| make_fork(nonce, 9, false))
        .max_by_key(|candidate| candidate.0)
        .unwrap();
    let low = (65u8..=128)
        .map(|nonce| make_fork(nonce, 2, true))
        .min_by_key(|candidate| candidate.0)
        .unwrap();
    assert!(low.0 < high.0, "test forks must exercise replacement");

    let base_snapshot_bytes = base.current_snapshot().snapshot_blob_bytes().unwrap();
    for restored in [false, true] {
        for emit_patches in [false, true] {
            let starting = if restored {
                DocumentRuntime::from_snapshot(
                    Snapshot::decode_canonical(&base_snapshot_bytes).unwrap(),
                    actor("0000000000000000000000000000004c"),
                )
                .unwrap()
            } else {
                base.clone()
            };
            let mut runtime = starting.clone();
            let mut expected = starting;

            assert_eq!(
                apply_with_mode(&mut runtime, &high.1, emit_patches),
                (
                    1,
                    0,
                    if emit_patches {
                        vec![cell_changed(dataset_id, "row", "score")]
                    } else {
                        Vec::new()
                    },
                )
            );
            let pending = apply_with_mode(&mut runtime, &low.1, emit_patches);
            assert_eq!((pending.0, pending.1), (0, 1));
            assert!(
                pending.2.is_empty(),
                "unready lower fork must defer replacement until its causal dependencies arrive"
            );
            assert_eq!(
                runtime.graph.change_id_for_actor_clock(fork_actor, 1),
                Some(high.0)
            );
            assert!(runtime.graph.pending().contains_key(&low.0));
            assert!(!runtime.graph.quarantined().contains(&high.0));
            assert_eq!(
                runtime
                    .dataset(dataset_id)
                    .unwrap()
                    .visible_cell("row", "score"),
                Some(DatasetCellValue::Int(9))
            );
            let pending_edges = runtime
                .dependency_journal
                .fold_and_share(&runtime.graph)
                .expect("deferred pending fork must preserve exact journal coverage");
            assert!(pending_edges.contains_key(&high.0));
            assert!(!pending_edges.contains_key(&low.0));

            let promoted = apply_with_mode(&mut runtime, &dependency_bytes, emit_patches);
            assert_eq!((promoted.0, promoted.1), (2, 0));
            assert_eq!(
                promoted.2,
                if emit_patches {
                    vec![cell_changed(dataset_id, "row", "score")]
                } else {
                    Vec::new()
                }
            );
            assert_eq!(
                runtime.graph.change_id_for_actor_clock(fork_actor, 1),
                Some(low.0)
            );
            assert_eq!(
                runtime
                    .dataset(dataset_id)
                    .unwrap()
                    .visible_cell("row", "score"),
                Some(DatasetCellValue::Int(2))
            );
            let promoted_edges = runtime
                .dependency_journal
                .fold_and_share(&runtime.graph)
                .expect("promotion must leave exact journal coverage");
            assert!(promoted_edges.contains_key(&dependency_id));
            assert!(promoted_edges.contains_key(&low.0));
            assert!(!promoted_edges.contains_key(&high.0));

            expected
                .apply_change_silent_deferred_hash(&dependency_bytes)
                .unwrap();
            expected.apply_change_silent_deferred_hash(&low.1).unwrap();
            expected.apply_change_silent_deferred_hash(&high.1).unwrap();
            assert_eq!(runtime.graph.version(), expected.graph.version());
            assert_eq!(runtime.graph.quarantined(), expected.graph.quarantined());
            assert_eq!(
                runtime.state_hash().unwrap(),
                expected.state_hash().unwrap()
            );
            assert_eq!(
                runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
                expected.current_snapshot().snapshot_blob_bytes().unwrap()
            );
            assert_incremental_encoding_matches_rebuild(&runtime);
        }
    }
}

#[test]
fn semantic_quarantine_rebuilds_candidate_sources() {
    let document_id = DocumentId::from_bytes([0x51; 16]);
    let scope_id = ScopeId::from_bytes([0x52; 16]);
    let text_id = TextId::from_bytes([0x54; 16]);
    let mut source = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut source);
    source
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
        .unwrap();
    let snapshot_blob = source.current_snapshot().snapshot_blob_bytes().unwrap();
    let mut restored = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&snapshot_blob).unwrap(),
        actor("00000000000000000000000000000055"),
    )
    .unwrap();
    let dataset_before = restored.generic_component(dataset_id).cloned().unwrap();

    let parent_actor = actor("00000000000000000000000000000056");
    let parent = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: parent_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier],
    })
    .unwrap();
    let parent_id = parent.change_id().unwrap();
    let child_actor = actor("00000000000000000000000000000057");
    let child = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: child_actor,
        actor_sequence: 1,
        dependencies: vec![parent_id],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            cell_write_operation(dataset_id, "row", "score", 99),
            Operation::TextDeleteAtoms(TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: OperationId::new(child_actor, 9, 0).unwrap(),
                    start_scalar: 0,
                    scalar_count: 1,
                }],
            }),
        ],
    })
    .unwrap();
    let child_id = child.change_id().unwrap();
    let pending = restored
        .apply_change_silent_deferred_hash(&child.canonical_bytes().unwrap())
        .unwrap();
    assert_eq!(pending.pending_changes, 1);
    restored
        .apply_change_silent_deferred_hash(&parent.canonical_bytes().unwrap())
        .unwrap();

    assert!(restored.graph.quarantined().contains(&child_id));
    assert_eq!(
        restored
            .dataset(dataset_id)
            .unwrap()
            .visible_cell("row", "score"),
        Some(DatasetCellValue::Int(1))
    );
    assert_eq!(
        restored.generic_component(dataset_id),
        Some(&dataset_before),
        "the quarantined write leaves the dataset registers as the snapshot had them"
    );
    assert!(!restored.texts.contains_key(&text_id));
    assert_incremental_encoding_matches_rebuild(&restored);
}

#[test]
fn first_semantic_failure_after_restore_preserves_compacted_state() {
    let document_id = DocumentId::from_bytes([0x61; 16]);
    let scope_id = ScopeId::from_bytes([0x62; 16]);
    let mut source = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000001"),
    );
    let dataset_id = create_dataset(&mut source);
    let blob = source.current_snapshot().snapshot_blob_bytes().unwrap();
    let mut restored = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&blob).unwrap(),
        actor("00000000000000000000000000000064"),
    )
    .unwrap();
    let invalid_actor = actor("00000000000000000000000000000065");
    let invalid = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: invalid_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id: TextId::default(),
            intervals: vec![AtomInterval {
                run_id: OperationId::new(invalid_actor, 9, 0).unwrap(),
                start_scalar: 0,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();

    assert!(restored
        .apply_change(&invalid.canonical_bytes().unwrap())
        .is_err());
    assert!(restored.dataset(dataset_id).is_some());
    assert_eq!(
        restored.current_snapshot().snapshot_blob_bytes().unwrap(),
        blob
    );
}

#[test]
fn affected_set_apply_patches_match_full_diff() {
    // Oracle for the scoped remote-apply diff: the patches it emits must
    // equal a full before/after diff across text, dataset, view (fan-out),
    // and comment edits.
    let mut source = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    // One transaction, executed step by step: the dataset and the views are created by it, so the
    // commands that name them take the identities that the step results report.
    let handle = source
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    sugar::BlockPlacer::new(&source)
        .unwrap()
        .place_text_block(&mut source, handle, TextBlockKind::Paragraph, 0)
        .unwrap();
    let text_id = step_root_text(&mut source, handle);
    source
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "abc".into(),
            },
        )
        .unwrap();
    let dataset_id = created_component_of(
        &source
            .execute(handle, source.dataset_command(&dataset_fields()))
            .unwrap(),
    );
    source
        .execute(handle, source.table_view_command(dataset_id))
        .unwrap();
    source
        .execute(
            handle,
            source.chart_view_command(dataset_id, "name", "score"),
        )
        .unwrap();
    source
        .execute(
            handle,
            sugar::set_dataset_cell_command(
                dataset_id,
                "row-1",
                "name",
                &DatasetCellValue::Text("Ada".into()),
            )
            .unwrap(),
        )
        .unwrap();
    source
        .execute(handle, set_int_cell(dataset_id, "row-1", "score", 1))
        .unwrap();
    let setup = source.commit(handle).unwrap().outbound_change;
    let changes = vec![
        setup,
        source
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "Z".into(),
                }],
            )
            .unwrap()
            .outbound_change,
        source
            .transact(
                TransactionMetadata::default(),
                &[sugar::set_dataset_cell_command(
                    dataset_id,
                    "row-1",
                    "score",
                    &DatasetCellValue::Int(42),
                )
                .unwrap()],
            )
            .unwrap()
            .outbound_change,
        source
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateTextComment {
                    text_id,
                    start_scalar: 0,
                    end_scalar: 2,
                    body: "note".into(),
                    created_by: MetadataValue::Text("tester".into()),
                    quoted_context: Some("Za".into()),
                }],
            )
            .unwrap()
            .outbound_change,
        // Mark-only change: visible text stays identical, so the scoped
        // diff must detect it through the growth fingerprint tie-break.
        source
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
            .unwrap()
            .outbound_change,
        // No-op cell write (same value as before): the dataset entry is
        // unchanged, so neither diff may emit dataset or fan-out patches.
        source
            .transact(
                TransactionMetadata::default(),
                &[sugar::set_dataset_cell_command(
                    dataset_id,
                    "row-1",
                    "score",
                    &DatasetCellValue::Int(42),
                )
                .unwrap()],
            )
            .unwrap()
            .outbound_change,
    ];

    let mut target = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000002"),
    );
    for change in &changes {
        let before_kernel = target.component_kernel.clone();
        let before_texts = target.texts.clone();
        let before_comments = target.comments.clone();
        let before_graph = target.graph.clone();
        let applied = target.apply_change(change).unwrap();
        let before_refs = MaterializedRefs {
            component_kernel: &before_kernel,
            texts: &before_texts,
            comments: &before_comments,
        };
        let placement = crate::apply::rebuild_placement(
            target.scope_id,
            (&before_graph, before_refs),
            (&target.graph, target.materialized_refs()),
        )
        .unwrap();
        let full = diff_materialized_to_patches(
            before_refs,
            target.materialized_refs(),
            placement.as_ref().map(|(left, right)| (left, right)),
            (&before_graph, &target.graph),
        )
        .unwrap();
        assert_eq!(
            applied.patches, full,
            "scoped apply diff must match the full diff"
        );
    }
    assert_eq!(target.visible_text(text_id), "Zabc");
}

#[test]
fn remote_apply_returns_projection_patches_for_accepted_changes() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let actor_id = actor("0000000000000000000000000000000a");
    let mut source = DocumentRuntime::new(document_id, scope_id, actor_id);
    let seed = source.seed_root_text("hi").unwrap();
    let text_id = created_root_text_of(&seed);
    let insert = source
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "😀".into(),
            }],
        )
        .unwrap();

    let mut target = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000b"),
    );
    let seed_result = target.apply_change(&seed.outbound_change).unwrap();
    assert_eq!(
        seed_result.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(0, 2),
            text: "hi".into(),
        }]
    );
    let insert_result = target.apply_change(&insert.outbound_change).unwrap();
    assert_eq!(
        insert_result.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(2, 2),
            text: "😀".into(),
        }]
    );
    assert_eq!(
        apply_text_patches("hi".into(), &insert_result.patches),
        target.visible_text(text_id)
    );

    let duplicate = target.apply_change(&insert.outbound_change).unwrap();
    assert_eq!(duplicate.accepted_changes, 0);
    assert!(duplicate.patches.is_empty());
}

#[test]
fn silent_remote_apply_first_promoted_failure_rolls_back_materialized_state() {
    let actor_id = actor("00000000000000000000000000000a01");
    // The change creates its root text (operation 36 at index 0), inserts into it (index 1), and
    // then fails on a delete that names more atoms than the run holds.
    let text_id = root_text_of(actor_id, 1, 0);
    let op0 = OperationId::new(actor_id, 1, 1).unwrap();
    let body = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            Operation::RootTextCreate,
            Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
            Operation::TextDeleteAtoms(TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: op0,
                    start_scalar: 0,
                    scalar_count: 2,
                }],
            }),
        ],
    })
    .unwrap();
    let bytes = body.canonical_bytes().unwrap();
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000b01"),
    );
    let before_snapshot = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let before_hash = runtime.state_hash().unwrap();

    assert!(runtime.apply_change_silent_deferred_hash(&bytes).is_err());

    assert_eq!(
        runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
        before_snapshot
    );
    assert_eq!(runtime.state_hash().unwrap(), before_hash);
    assert_eq!(runtime.visible_text(text_id), "");
    assert!(runtime.graph().accepted().is_empty());
}

#[test]
fn remote_apply_uses_stricter_runtime_change_budget_before_mutation() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000a11"),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier],
    })
    .unwrap();
    let bytes = body.canonical_bytes().unwrap();
    let maximum = bytes.len() - 1;
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000b11"),
    )
    .with_config(RuntimeConfig {
        max_change_bytes: maximum,
        ..RuntimeConfig::default()
    });
    let before_hash = runtime.state_hash().unwrap();
    let before_revision = runtime.revision;

    assert_eq!(
        runtime.apply_change_deferred_hash(&bytes),
        Err(CollabError::LimitExceeded {
            limit: LimitKind::ChangeBytes,
            actual: bytes.len() as u64,
            maximum: maximum as u64,
        })
    );
    assert_eq!(runtime.state_hash().unwrap(), before_hash);
    assert_eq!(runtime.revision, before_revision);
    assert!(runtime.graph().accepted().is_empty());
    assert!(runtime.graph().pending().is_empty());
}

#[test]
fn silent_remote_pending_and_duplicate_leave_materialized_state_unchanged() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let parent_actor = actor("00000000000000000000000000000a02");
    // The parent creates its root text (operation 36 at index 0) and inserts into it.
    let text_id = root_text_of(parent_actor, 1, 0);
    let parent_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: parent_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            Operation::RootTextCreate,
            Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
        ],
    })
    .unwrap();
    let parent_id = parent_body.change_id().unwrap();
    let child_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000b02"),
        actor_sequence: 1,
        dependencies: vec![parent_id],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(parent_actor, 1, 1).unwrap(),
                start_scalar: 0,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let child_bytes = child_body.canonical_bytes().unwrap();
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000c02"),
    );
    let before_snapshot = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let before_hash = runtime.state_hash().unwrap();

    let pending = runtime
        .apply_change_silent_deferred_hash(&child_bytes)
        .unwrap();
    assert_eq!(pending.accepted_changes, 0);
    assert_eq!(runtime.visible_text(text_id), "");
    assert_eq!(
        runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
        before_snapshot
    );
    assert_eq!(runtime.state_hash().unwrap(), before_hash);

    let duplicate = runtime
        .apply_change_silent_deferred_hash(&child_bytes)
        .unwrap();
    assert_eq!(duplicate.accepted_changes, 0);
    assert_eq!(runtime.visible_text(text_id), "");
    assert_eq!(
        runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
        before_snapshot
    );
    assert_eq!(runtime.state_hash().unwrap(), before_hash);
}

#[test]
fn silent_remote_later_promoted_failure_quarantines_child_and_keeps_parent() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let parent_actor = actor("00000000000000000000000000000a03");
    // The parent creates its root text (operation 36 at index 0) and inserts into it.
    let text_id = root_text_of(parent_actor, 1, 0);
    let parent_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: parent_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            Operation::RootTextCreate,
            Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
        ],
    })
    .unwrap();
    let parent_id = parent_body.change_id().unwrap();
    let parent_bytes = parent_body.canonical_bytes().unwrap();
    let child_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000b03"),
        actor_sequence: 1,
        dependencies: vec![parent_id],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(parent_actor, 1, 1).unwrap(),
                start_scalar: 1,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let child_id = child_body.change_id().unwrap();
    let child_bytes = child_body.canonical_bytes().unwrap();
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000c03"),
    );

    let pending = runtime
        .apply_change_silent_deferred_hash(&child_bytes)
        .unwrap();
    assert_eq!(pending.accepted_changes, 0);
    assert_eq!(pending.pending_changes, 1);

    let accepted = runtime
        .apply_change_silent_deferred_hash(&parent_bytes)
        .unwrap();
    assert_eq!(accepted.accepted_changes, 1);
    assert_eq!(accepted.pending_changes, 0);
    assert_eq!(runtime.visible_text(text_id), "x");
    assert!(runtime.graph().accepted().contains_key(&parent_id));
    assert!(runtime.graph().quarantined().contains(&child_id));
}

#[test]
fn patch_apply_head_record_failure_is_atomic() {
    // The in-place patch path must restore the exact pre-call state when
    // the head promoted record fails semantically (the retired
    // clone-and-apply helper got this for free by dropping the clones).
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let remote_actor = actor("00000000000000000000000000000a05");
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000c05"),
    );
    let text_id = seed_root(&mut runtime, "base");
    let before_hash = runtime.state_hash().unwrap();
    let before_accepted = runtime.graph().accepted().len();

    // Causally valid (no dependencies) but semantically failing head
    // record: it deletes atoms of a run that does not exist.
    let body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: remote_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(remote_actor, 9, 0).unwrap(),
                start_scalar: 0,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let bytes = body.canonical_bytes().unwrap();

    assert!(runtime.apply_change(&bytes).is_err());
    assert_eq!(runtime.visible_text(text_id), "base");
    assert_eq!(runtime.state_hash().unwrap(), before_hash);
    assert_eq!(runtime.graph().accepted().len(), before_accepted);
}

#[test]
fn patch_apply_later_promoted_failure_quarantines_and_emits_parent_patches() {
    // Patch-path mirror of the silent later-promoted-failure test: the
    // child is quarantined, the parent survives, and the emitted patches
    // (full-diff fallback after the mid-batch rebuild) describe exactly
    // the parent's net effect.
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let parent_actor = actor("00000000000000000000000000000a06");
    // The parent creates its root text (operation 36 at index 0) and inserts into it.
    let text_id = root_text_of(parent_actor, 1, 0);
    let parent_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: parent_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            Operation::RootTextCreate,
            Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
        ],
    })
    .unwrap();
    let parent_id = parent_body.change_id().unwrap();
    let parent_bytes = parent_body.canonical_bytes().unwrap();
    let child_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000b06"),
        actor_sequence: 1,
        dependencies: vec![parent_id],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(parent_actor, 1, 1).unwrap(),
                start_scalar: 1,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let child_id = child_body.change_id().unwrap();
    let child_bytes = child_body.canonical_bytes().unwrap();
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000c06"),
    );

    let pending = runtime.apply_change(&child_bytes).unwrap();
    assert_eq!(pending.accepted_changes, 0);
    assert!(pending.patches.is_empty());

    let accepted = runtime.apply_change(&parent_bytes).unwrap();
    assert_eq!(accepted.accepted_changes, 1);
    assert_eq!(
        accepted.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(0, 1),
            text: "x".into(),
        }]
    );
    assert_eq!(runtime.visible_text(text_id), "x");
    assert!(runtime.graph().accepted().contains_key(&parent_id));
    assert!(runtime.graph().quarantined().contains(&child_id));
}

#[test]
fn silent_remote_apply_matches_patch_apply_visible_text_and_hash() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let actor_id = actor("00000000000000000000000000000a04");
    let mut source = DocumentRuntime::new(document_id, scope_id, actor_id);
    let seed = source.seed_root_text("hi").unwrap();
    let text_id = created_root_text_of(&seed);
    let insert = source
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: " there".into(),
            }],
        )
        .unwrap();
    let mut patch_replica = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000b04"),
    );
    let mut silent_replica = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000c04"),
    );

    let patch_seed = patch_replica
        .apply_change_deferred_hash(&seed.outbound_change)
        .unwrap();
    let silent_seed = silent_replica
        .apply_change_silent_deferred_hash(&seed.outbound_change)
        .unwrap();
    assert_eq!(patch_seed.accepted_changes, silent_seed.accepted_changes);
    assert_eq!(patch_seed.pending_changes, silent_seed.pending_changes);
    assert_eq!(
        patch_seed.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(0, 2),
            text: "hi".into(),
        }]
    );

    let patch_insert = patch_replica
        .apply_change_deferred_hash(&insert.outbound_change)
        .unwrap();
    let silent_insert = silent_replica
        .apply_change_silent_deferred_hash(&insert.outbound_change)
        .unwrap();
    assert_eq!(
        patch_insert.accepted_changes,
        silent_insert.accepted_changes
    );
    assert_eq!(patch_insert.pending_changes, silent_insert.pending_changes);
    assert_eq!(
        patch_insert.patches,
        vec![Patch::TextInserted {
            text_id,
            range: Utf16Range::new(2, 6),
            text: " there".into(),
        }]
    );
    assert_eq!(silent_replica.visible_text(text_id), "hi there");
    assert_eq!(
        silent_replica.visible_text(text_id),
        patch_replica.visible_text(text_id)
    );
    assert_eq!(
        silent_replica.state_hash().unwrap(),
        patch_replica.state_hash().unwrap()
    );
}

#[test]
fn snapshot_coverage_rejects_fork_for_compacted_actor_clock() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let actor_id = actor("0000000000000000000000000000000a");
    let mut source = DocumentRuntime::new(document_id, scope_id, actor_id);
    let first = source.seed_root_text("a").unwrap();
    let text_id = created_root_text_of(&first);
    let snapshot =
        Snapshot::decode_canonical(&source.current_snapshot().snapshot_blob_bytes().unwrap())
            .unwrap();

    let fork = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextInsertRun(
            TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
        )],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap();
    assert_ne!(first.outbound_change, fork);

    let mut restored = DocumentRuntime::from_snapshot(snapshot, actor_id).unwrap();
    let result = restored.apply_change(&fork).unwrap();
    assert_eq!(result.accepted_changes, 0);
    assert!(restored.graph().quarantined().contains(
        &ChangeBody::decode_canonical(&fork)
            .unwrap()
            .change_id()
            .unwrap()
    ));
    assert_eq!(restored.visible_text(text_id), "a");
}

#[test]
fn two_replicas_converge_for_concurrent_same_gap_insertions() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let mut base = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut base, "milk");

    let mut a = base.clone();
    a.set_actor(actor("0000000000000000000000000000000a"));
    let ca = a
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 4,
                text: " apples".into(),
            }],
        )
        .unwrap();

    let mut b = base.clone();
    b.set_actor(actor("0000000000000000000000000000000b"));
    let cb = b
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 4,
                text: " oranges".into(),
            }],
        )
        .unwrap();

    let mut r1 = base.clone();
    r1.apply_change(&ca.outbound_change).unwrap();
    r1.apply_change(&cb.outbound_change).unwrap();

    let mut r2 = base;
    r2.apply_change(&cb.outbound_change).unwrap();
    r2.apply_change(&ca.outbound_change).unwrap();

    assert_eq!(r1.visible_text(text_id), "milk apples oranges");
    assert_eq!(r2.visible_text(text_id), "milk apples oranges");
    assert_eq!(r1.state_hash().unwrap(), r2.state_hash().unwrap());
}

#[test]
fn foreign_document_change_is_rejected_without_mutation() {
    let mut foreign = DocumentRuntime::new(
        DocumentId::from_bytes([1; 16]),
        ScopeId::default(),
        actor("0000000000000000000000000000000a"),
    );
    let change = foreign.seed_root_text("x").unwrap();
    let text_id = created_root_text_of(&change);
    let mut target = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000b"),
    );

    assert!(target.apply_change(&change.outbound_change).is_err());
    assert_eq!(target.visible_text(text_id), "");
    assert!(target.graph().accepted().is_empty());
}

#[test]
fn invalid_remote_change_is_atomic() {
    let actor_id = actor("0000000000000000000000000000000a");
    // The change creates its root text (index 0), inserts into it (index 1), and then fails.
    let text_id = root_text_of(actor_id, 1, 0);
    let op0 = OperationId::new(actor_id, 1, 1).unwrap();
    let body = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            Operation::RootTextCreate,
            Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
            Operation::TextDeleteAtoms(TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: op0,
                    start_scalar: 0,
                    scalar_count: 2,
                }],
            }),
        ],
    })
    .unwrap();
    let bytes = body.canonical_bytes().unwrap();
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000b"),
    );

    assert!(runtime.apply_change(&bytes).is_err());
    assert_eq!(runtime.visible_text(text_id), "");
    assert!(runtime.graph().accepted().is_empty());
}

#[test]
fn mid_batch_quarantine_falls_back_to_exact_rebuilt_bytes() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let parent_actor = actor("00000000000000000000000000000a13");
    // The parent creates its root text (operation 36 at index 0) and inserts into it.
    let text_id = root_text_of(parent_actor, 1, 0);
    let parent_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: parent_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            Operation::RootTextCreate,
            Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
        ],
    })
    .unwrap();
    let parent_id = parent_body.change_id().unwrap();
    let parent_bytes = parent_body.canonical_bytes().unwrap();
    let child_body = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000b13"),
        actor_sequence: 1,
        dependencies: vec![parent_id],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(parent_actor, 1, 1).unwrap(),
                start_scalar: 1,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let child_id = child_body.change_id().unwrap();
    let child_bytes = child_body.canonical_bytes().unwrap();
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000c13"),
    );
    runtime
        .apply_change_silent_deferred_hash(&child_bytes)
        .unwrap();
    runtime
        .apply_change_silent_deferred_hash(&parent_bytes)
        .unwrap();
    assert!(runtime.graph.quarantined().contains(&child_id));

    // The journal fold consults the graph, so the quarantined pending
    // identity is skipped instead of stranding a stale key: the fold
    // yields an exact coverage map and the encoding stays byte-identical
    // to a full rebuild.
    let coverage = runtime.graph.actor_clock_entries().count();
    let folded = runtime
        .dependency_journal
        .fold_and_share(&runtime.graph)
        .expect("fold must skip quarantined pending identities and match coverage");
    assert!(!folded.contains_key(&child_id));
    assert_eq!(folded.len(), coverage);
    assert_incremental_encoding_matches_rebuild(&runtime);
    let blob = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let decoded = Snapshot::decode_canonical(&blob).unwrap();
    let restored =
        DocumentRuntime::from_snapshot(decoded, actor("00000000000000000000000000000d13")).unwrap();
    assert_eq!(
        restored.state_hash().unwrap(),
        runtime.state_hash().unwrap()
    );
    assert_incremental_encoding_matches_rebuild(&restored);
}

#[test]
fn out_of_order_pending_promotion_encodes_ascending_actor_clock() {
    let mut author = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000001"),
    );
    let first_seed = author.seed_root_text("hello").unwrap();
    let text_id = created_root_text_of(&first_seed);
    let first = first_seed.outbound_change;
    let second = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 5,
                text: " world".into(),
            }],
        )
        .unwrap()
        .outbound_change;
    let mut replica = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("00000000000000000000000000000002"),
    );
    let pending = replica.apply_change(&second).unwrap();
    assert_eq!(pending.accepted_changes, 0);
    assert_eq!(pending.pending_changes, 1);
    let promoted = replica.apply_change(&first).unwrap();
    assert_eq!(promoted.accepted_changes, 2);
    assert_eq!(replica.visible_text(text_id), "hello world");
    // Successful strict decode inside the helper proves the actor-clock
    // array is ascending even though acceptance order was reversed.
    assert_incremental_encoding_matches_rebuild(&replica);
    assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
}

#[test]
fn record_apply_matches_byte_apply() {
    let document_id = DocumentId::from_bytes([71; 16]);
    let scope_id = ScopeId::from_bytes([72; 16]);
    let mut author = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([74; 16]));
    // The first change creates the root text and inserts into it (rule I4).
    let text_id = predicted_root_text(&author);
    let first = author
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "hello".into(),
                },
            ],
        )
        .unwrap();
    let second = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 5,
                text: " world".into(),
            }],
        )
        .unwrap();

    // Patch-emitting, hash-inclusive path in delivery order.
    let mut byte_replica =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([75; 16]));
    let mut record_replica =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([75; 16]));
    for change in [&first.outbound_change, &second.outbound_change] {
        let byte_result = byte_replica.apply_change(change).unwrap();
        let record = ChangeRecord::decode(change).unwrap();
        let record_result = record_replica.apply_change_record(record).unwrap();
        assert_eq!(byte_result.accepted_changes, record_result.accepted_changes);
        assert_eq!(byte_result.pending_changes, record_result.pending_changes);
        assert_eq!(byte_result.patches, record_result.patches);
        assert_eq!(byte_result.state_hash, record_result.state_hash);
    }
    assert_eq!(
        byte_replica.state_hash().unwrap(),
        record_replica.state_hash().unwrap()
    );

    // Silent deferred path with out-of-order delivery (pending then
    // promotion) stays equivalent as well.
    let mut byte_silent =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([76; 16]));
    let mut record_silent =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([76; 16]));
    for change in [&second.outbound_change, &first.outbound_change] {
        let byte_result = byte_silent
            .apply_change_silent_deferred_hash(change)
            .unwrap();
        let record_result = record_silent
            .apply_change_record_silent_deferred_hash(ChangeRecord::decode(change).unwrap())
            .unwrap();
        assert_eq!(byte_result.accepted_changes, record_result.accepted_changes);
        assert_eq!(byte_result.pending_changes, record_result.pending_changes);
    }
    assert_eq!(
        byte_silent.state_hash().unwrap(),
        record_silent.state_hash().unwrap()
    );
}

#[test]
fn record_apply_enforces_the_runtime_admission_profile() {
    let document_id = DocumentId::from_bytes([81; 16]);
    let scope_id = ScopeId::from_bytes([82; 16]);
    let mut author = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([84; 16]));
    let text_id = predicted_root_text(&author);
    let change = author
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "a".into(),
                },
                Command::InsertText {
                    text_id,
                    scalar_index: 1,
                    text: "b".into(),
                },
            ],
        )
        .unwrap()
        .outbound_change;
    // The record decodes under the default profile, then meets a stricter
    // runtime: the record path must reject exactly like the byte path.
    let record = ChangeRecord::decode(&change).unwrap();
    let strict = RuntimeConfig {
        max_operations_per_change: 1,
        ..RuntimeConfig::default()
    };
    let mut strict_byte =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([85; 16]))
            .with_config(strict);
    let mut strict_record =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([85; 16]))
            .with_config(strict);
    let byte_error = strict_byte.apply_change(&change).unwrap_err();
    let record_error = strict_record
        .apply_change_record(record.clone())
        .unwrap_err();
    assert_eq!(byte_error, record_error);

    // Limit failures precede the document/scope check on both paths: a
    // too-large record targeting a foreign scope reports the limit error.
    let mut foreign_strict = DocumentRuntime::new(
        DocumentId::from_bytes([86; 16]),
        scope_id,
        ActorId::from_bytes([85; 16]),
    )
    .with_config(strict);
    let foreign_byte_error = foreign_strict.apply_change(&change).unwrap_err();
    let foreign_record_error = foreign_strict.apply_change_record(record).unwrap_err();
    assert_eq!(foreign_byte_error, byte_error);
    assert_eq!(foreign_record_error, foreign_byte_error);
}

#[test]
fn silent_record_batch_matches_sequential_single_applies() {
    let document_id = DocumentId::from_bytes([91; 16]);
    let scope_id = ScopeId::from_bytes([92; 16]);
    let mut author = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([94; 16]));
    let text_id = predicted_root_text(&author);
    let mut changes = Vec::new();
    for index in 0..4usize {
        // The first change creates the root text (rule I4).
        let mut commands = Vec::new();
        if index == 0 {
            commands.push(Command::CreateRootText);
        }
        commands.push(Command::InsertText {
            text_id,
            scalar_index: index,
            text: "x".into(),
        });
        changes.push(
            author
                .transact_deferred_hash(TransactionMetadata::default(), &commands)
                .unwrap()
                .outbound_change,
        );
    }

    // Sequential single applies (delivery order and out of order).
    for order in [[0usize, 1, 2, 3], [3, 1, 0, 2]] {
        let mut sequential =
            DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([95; 16]));
        let mut batched =
            DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([95; 16]));
        let mut batch = batched.begin_silent_record_batch();
        for &index in &order {
            let sequential_result = sequential
                .apply_change_silent_deferred_hash(&changes[index])
                .unwrap();
            let record = ChangeRecord::decode(&changes[index]).unwrap();
            let batch_result = batch.apply(std::sync::Arc::new(record)).unwrap();
            assert_eq!(
                sequential_result.accepted_changes,
                batch_result.accepted_changes
            );
            assert_eq!(
                sequential_result.pending_changes,
                batch_result.pending_changes
            );
        }
        batch.commit();
        assert_eq!(
            sequential.state_hash().unwrap(),
            batched.state_hash().unwrap()
        );
        assert_eq!(
            sequential.visible_text(text_id),
            batched.visible_text(text_id)
        );
    }
}

#[test]
fn silent_record_batch_rolls_back_on_drop_and_on_semantic_failure() {
    let document_id = DocumentId::from_bytes([96; 16]);
    let scope_id = ScopeId::from_bytes([97; 16]);
    let actor_id = ActorId::from_bytes([99; 16]);
    let mut author = DocumentRuntime::new(document_id, scope_id, actor_id);
    let text_id = predicted_root_text(&author);
    let first = author
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "committed".into(),
                },
            ],
        )
        .unwrap()
        .outbound_change;
    let second = author
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 9,
                text: "!".into(),
            }],
        )
        .unwrap()
        .outbound_change;

    let mut replica = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([100; 16]));
    replica.apply_change_silent_deferred_hash(&first).unwrap();
    let baseline_hash = replica.state_hash().unwrap();
    let baseline_text = replica.visible_text(text_id);
    let baseline_revision = replica.revision;

    // Dropping an uncommitted batch restores the exact pre-batch state.
    {
        let mut batch = replica.begin_silent_record_batch();
        let record = ChangeRecord::decode(&second).unwrap();
        batch.apply(std::sync::Arc::new(record)).unwrap();
    }
    assert_eq!(replica.state_hash().unwrap(), baseline_hash);
    assert_eq!(replica.visible_text(text_id), baseline_text);
    assert_eq!(replica.revision, baseline_revision);
    assert_eq!(replica.graph.accepted().len(), 1);

    // A semantic failure of a batch record fails the batch; the earlier
    // successful record of the same batch is rolled back too.
    let unknown_run = OperationId::new(ActorId::from_bytes([101; 16]), 7, 0).unwrap();
    // The change depends on the creation of the text, so the causal text-creator rule holds and
    // the failure is the semantic one under test: a delete of an atom that no run holds.
    let first_change = ChangeRecord::decode(&first).unwrap().id();
    let semantic_reject = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: ActorId::from_bytes([101; 16]),
        actor_sequence: 1,
        dependencies: vec![first_change],
        transaction_id: TransactionId::from_bytes([7; 16]),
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
    {
        let mut batch = replica.begin_silent_record_batch();
        let good = ChangeRecord::decode(&second).unwrap();
        batch.apply(std::sync::Arc::new(good)).unwrap();
        let error = batch
            .apply(std::sync::Arc::new(semantic_reject))
            .unwrap_err();
        assert_eq!(error, CollabError::UnknownAtom);
    }
    assert_eq!(replica.state_hash().unwrap(), baseline_hash);
    assert_eq!(replica.visible_text(text_id), baseline_text);
    assert_eq!(replica.revision, baseline_revision);
    assert_eq!(replica.graph.accepted().len(), 1);

    // The rolled-back replica still accepts the change afterwards.
    let mut batch = replica.begin_silent_record_batch();
    let record = ChangeRecord::decode(&second).unwrap();
    batch.apply(std::sync::Arc::new(record)).unwrap();
    batch.commit();
    assert_eq!(replica.visible_text(text_id), "committed!");
}

#[test]
fn post_compaction_fork_is_quarantined_per_the_compacted_identity_rule() {
    let document_id = DocumentId::from_bytes([121; 16]);
    let scope_id = ScopeId::from_bytes([122; 16]);
    let winner_actor = ActorId::from_bytes([124; 16]);
    let mut winner_author = DocumentRuntime::new(document_id, scope_id, winner_actor);
    let winner = winner_author.seed_root_text("w").unwrap();
    let text_id = created_root_text_of(&winner);
    // A same-clock fork from the same actor built on a fork replica.
    let mut fork_author = DocumentRuntime::new(document_id, scope_id, winner_actor);
    let fork = fork_author.seed_root_text("f").unwrap();
    // The same actor and clock derive the same root text, so the fork edits the winner's text.
    assert_eq!(created_root_text_of(&fork), text_id);
    assert_ne!(winner.change_id, fork.change_id);

    let mut compacted_replica =
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([125; 16]));
    compacted_replica
        .apply_change_silent_deferred_hash(&winner.outbound_change)
        .unwrap();
    compacted_replica.compact_proven_history().unwrap();
    // The other compacted-coverage form: a replica restored from the
    // compacted replica's snapshot. Both must treat the fork identically.
    let snapshot_bytes = compacted_replica
        .current_snapshot()
        .snapshot_blob_bytes()
        .unwrap();
    let restored_snapshot = Snapshot::decode_canonical(&snapshot_bytes).unwrap();
    let mut restored_replica =
        DocumentRuntime::from_snapshot(restored_snapshot, ActorId::from_bytes([126; 16])).unwrap();

    // Regardless of identity order, the fork against the compacted clock
    // never replaces the winner (SPEC-011 compacted-identity rule); the
    // quarantined identity joins canonical state on both replicas
    // identically.
    compacted_replica
        .apply_change_silent_deferred_hash(&fork.outbound_change)
        .unwrap();
    restored_replica
        .apply_change_silent_deferred_hash(&fork.outbound_change)
        .unwrap();
    assert_eq!(compacted_replica.visible_text(text_id), "w");
    assert!(compacted_replica
        .graph()
        .quarantined()
        .contains(&fork.change_id));
    assert_eq!(
        compacted_replica.state_hash().unwrap(),
        restored_replica.state_hash().unwrap()
    );
    assert_eq!(restored_replica.visible_text(text_id), "w");
}

#[test]
fn remote_text_block_change_converges() {
    // H18 (RM4.5 R2b): a text block is a 129 and a 128. The pair authored in one change, and the pair
    // authored as two changes, are applied to other replicas in both orders: the second change waits
    // for the first (rule O1) and every replica reaches the author's canonical state, text block
    // order, and patches.
    let document_id = DocumentId::from_bytes([0xb1; 16]);
    let scope_id = ScopeId::from_bytes([0xb2; 16]);
    let replica = |actor_byte: u8| {
        DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([actor_byte; 16]))
    };
    let paragraph_key = {
        let definition = collab_snapshot::kernel::ComponentRegistry::official()
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap()
            .hash();
        collab_types::PinnedDefinitionKey {
            type_id: "core.paragraph".into(),
            schema_version: 1,
            definition_hash: definition,
        }
    };

    // One change that holds the creation and the attach.
    let mut author = replica(0xb3);
    let single = author.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let single_component = match single.created[0] {
        collab_types::CreatedIdentity::Component(component) => component,
        ref other => panic!("the first created identity is the component, got {other:?}"),
    };
    let mut remote = replica(0xb4);
    let applied = remote.apply_change(&single.outbound_change).unwrap();
    assert_eq!((applied.accepted_changes, applied.pending_changes), (1, 0));
    assert_eq!(
        applied.patches,
        vec![Patch::ComponentInserted {
            component_id: single_component,
            parent: PlacementTarget::ScopeRoot,
            index: 0,
        }]
    );
    assert_eq!(remote.state_hash().unwrap(), author.state_hash().unwrap());
    assert_eq!(remote.text_block_order().unwrap(), vec![single_component]);

    // Two changes: the creation, then the attach that names the created component.
    let mut author = replica(0xb5);
    let created = author
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateComponent {
                definition: paragraph_key,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let component = match created.created[0] {
        collab_types::CreatedIdentity::Component(component) => component,
        ref other => panic!("the first created identity is the component, got {other:?}"),
    };
    let attached = author
        .transact(
            TransactionMetadata::default(),
            &[Command::AttachComponent {
                component_id: component,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .unwrap();
    assert_eq!(author.text_block_order().unwrap(), vec![component]);

    let mut in_order = replica(0xb6);
    in_order
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    in_order
        .apply_change_deferred_hash(&attached.outbound_change)
        .unwrap();
    let mut reversed = replica(0xb7);
    let waiting = reversed
        .apply_change_deferred_hash(&attached.outbound_change)
        .unwrap();
    assert_eq!(
        (waiting.accepted_changes, waiting.pending_changes),
        (0, 1),
        "the 128 waits for the 129 it names"
    );
    assert!(reversed.text_block_order().unwrap().is_empty());
    let arrived = reversed
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    assert_eq!(
        arrived.accepted_changes, 2,
        "the creation and the waiting attach are accepted together"
    );
    assert_eq!(in_order.text_block_order().unwrap(), vec![component]);
    assert_eq!(reversed.text_block_order().unwrap(), vec![component]);
    let expected = author.state_hash().unwrap();
    assert_eq!(in_order.state_hash().unwrap(), expected);
    assert_eq!(reversed.state_hash().unwrap(), expected);
}

/// RM4.6 P3 (BK5): a silent batch whose record replaces an accepted fork winner rebuilds the stores
/// from the staged graph. Dropping the batch afterwards must restore the exact pre-batch state, and
/// committing it must equal the sequential apply, whether or not the batch staged other records
/// before the rebuild.
#[test]
fn silent_batch_after_a_fork_rebuild_rolls_back_and_commits_like_sequential_applies() {
    let document_id = DocumentId::from_bytes([0x47; 16]);
    let scope_id = ScopeId::from_bytes([0x48; 16]);
    let fork_actor = actor("0000000000000000000000000000004a");
    let mut base = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000001"),
    );
    let created = base
        .transact(
            TransactionMetadata::default(),
            &[base.dataset_command(&dataset_fields())],
        )
        .unwrap();
    let dataset_id = created_component_of_commit(&created);
    let create_id = created.change_id;
    let make_fork = |nonce: u8, value: i64| {
        let body = ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id: fork_actor,
            actor_sequence: 1,
            dependencies: vec![create_id],
            transaction_id: TransactionId::from_bytes([nonce; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![cell_write_operation(dataset_id, "row", "score", value)],
        })
        .unwrap();
        (body.change_id().unwrap(), body.canonical_bytes().unwrap())
    };
    let high = (1u8..=64)
        .map(|nonce| make_fork(nonce, 9))
        .max_by_key(|candidate| candidate.0)
        .unwrap();
    let low = (65u8..=128)
        .map(|nonce| make_fork(nonce, 2))
        .min_by_key(|candidate| candidate.0)
        .unwrap();
    assert!(low.0 < high.0, "the forks must exercise replacement");
    // An unrelated change that the batch applies before the replacement.
    let mut other = base.clone();
    other.set_actor(actor("0000000000000000000000000000004d"));
    let other = other
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "other", "score", 4)],
        )
        .unwrap();

    let mut runtime = base.clone();
    runtime.apply_change_silent_deferred_hash(&high.1).unwrap();
    let before = (
        runtime.state_hash().unwrap(),
        runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
        runtime.graph.accepted().keys().copied().collect::<Vec<_>>(),
        runtime.revision,
    );

    for staged_first in [false, true] {
        // Drop: the exact pre-batch state, whether or not a record was staged before the rebuild.
        {
            let mut batch = runtime.begin_silent_record_batch();
            if staged_first {
                let record = collab_history::ChangeRecord::decode(&other.outbound_change).unwrap();
                batch.apply(std::sync::Arc::new(record)).unwrap();
            }
            let record = collab_history::ChangeRecord::decode(&low.1).unwrap();
            batch.apply(std::sync::Arc::new(record)).unwrap();
        }
        assert_eq!(
            (
                runtime.state_hash().unwrap(),
                runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
                runtime.graph.accepted().keys().copied().collect::<Vec<_>>(),
                runtime.revision,
            ),
            before,
            "a dropped batch restores the pre-batch state (staged first: {staged_first})"
        );

        // Commit: the same state as the sequential applies.
        let mut sequential = runtime.clone();
        if staged_first {
            sequential
                .apply_change_silent_deferred_hash(&other.outbound_change)
                .unwrap();
        }
        sequential
            .apply_change_silent_deferred_hash(&low.1)
            .unwrap();
        let mut batched = runtime.clone();
        {
            let mut batch = batched.begin_silent_record_batch();
            if staged_first {
                let record = collab_history::ChangeRecord::decode(&other.outbound_change).unwrap();
                batch.apply(std::sync::Arc::new(record)).unwrap();
            }
            let record = collab_history::ChangeRecord::decode(&low.1).unwrap();
            batch.apply(std::sync::Arc::new(record)).unwrap();
            batch.commit();
        }
        assert_eq!(
            batched.state_hash().unwrap(),
            sequential.state_hash().unwrap(),
            "a committed batch equals the sequential applies (staged first: {staged_first})"
        );
        assert_eq!(
            batched.current_snapshot().snapshot_blob_bytes().unwrap(),
            sequential.current_snapshot().snapshot_blob_bytes().unwrap()
        );
        assert_eq!(
            batched
                .dataset(dataset_id)
                .unwrap()
                .visible_cell("row", "score"),
            Some(DatasetCellValue::Int(2)),
            "the lower fork won"
        );
    }
}

#[test]
fn apply_changes_accepts_out_of_order_interdependent_batch_with_single_revision_bump() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();

    let mut author_a = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000101"),
    );
    let c1 = author_a.seed_root_text("hello").unwrap();
    let text_id = created_root_text_of(&c1);
    let c2 = author_a
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 5,
                text: " world".into(),
            }],
        )
        .unwrap();

    let mut author_b = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000102"),
    );
    author_b.apply_change(&c1.outbound_change).unwrap();
    author_b.apply_change(&c2.outbound_change).unwrap();
    let c3 = author_b
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id,
                start_scalar: 0,
                end_scalar: 5,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();

    let mut author_c = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000103"),
    );
    author_c.apply_change(&c1.outbound_change).unwrap();
    author_c.apply_change(&c2.outbound_change).unwrap();
    let c4 = author_c
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 11,
                text: "!".into(),
            }],
        )
        .unwrap();

    author_b.apply_change(&c4.outbound_change).unwrap();
    let c5 = author_b
        .transact(
            TransactionMetadata::default(),
            &[Command::CreateTextComment {
                text_id,
                start_scalar: 0,
                end_scalar: 5,
                body: "greeting".into(),
                created_by: MetadataValue::Text("bob".into()),
                quoted_context: Some("hello".into()),
            }],
        )
        .unwrap();

    // Deliver out of causal order: c3 (depends on c1,c2), c5 (depends on c3,c4), c1, c4 (depends on c1,c2), c2.
    let out_of_order = [
        c3.outbound_change.as_slice(),
        c5.outbound_change.as_slice(),
        c1.outbound_change.as_slice(),
        c4.outbound_change.as_slice(),
        c2.outbound_change.as_slice(),
    ];

    let mut sequential = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000110"),
    );
    for slice in out_of_order {
        sequential.apply_projected(slice).unwrap();
    }
    assert!(sequential.projection_cursor().revision().0 > 1);

    // Reference net patch list from empty state to converged state:
    let mut net_ref = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000111"),
    );
    let net_batch = {
        let mut b = net_ref.begin_silent_record_batch();
        for slice in [
            c1.outbound_change.as_slice(),
            c2.outbound_change.as_slice(),
            c3.outbound_change.as_slice(),
            c4.outbound_change.as_slice(),
            c5.outbound_change.as_slice(),
        ] {
            b.apply(std::sync::Arc::new(
                collab_history::ChangeRecord::decode(slice).unwrap(),
            ))
            .unwrap();
        }
        b.commit_with_patches().unwrap()
    };

    let mut batched_plain = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000112"),
    );
    let plain_res = batched_plain.apply_changes(out_of_order).unwrap();
    assert_eq!(plain_res.accepted_changes, 5);
    assert_eq!(plain_res.pending_changes, 0);
    assert_eq!(plain_res.state_hash, sequential.state_hash().unwrap());
    assert_eq!(plain_res.patches, net_batch);
    assert_eq!(
        batched_plain.projection_cursor().revision(),
        crate::ProjectionRevision(1)
    );

    let mut batched_deferred = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000113"),
    );
    let deferred_res = batched_deferred
        .apply_changes_deferred_hash(out_of_order)
        .unwrap();
    assert_eq!(deferred_res.accepted_changes, 5);
    assert_eq!(deferred_res.pending_changes, 0);
    assert_eq!(deferred_res.patches, net_batch);
    assert_eq!(
        batched_deferred.state_hash().unwrap(),
        sequential.state_hash().unwrap()
    );

    let mut batched_proj = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000114"),
    );
    let proj_res = batched_proj.apply_changes_projected(out_of_order).unwrap();
    assert_eq!(proj_res.accepted_changes, 5);
    assert_eq!(proj_res.pending_changes, 0);
    assert_eq!(proj_res.batch.base_revision, crate::ProjectionRevision(0));
    assert_eq!(proj_res.batch.revision, crate::ProjectionRevision(1));
    assert_eq!(proj_res.batch.patches, net_batch);
    assert!(proj_res.batch.diagnostics.is_empty());
    assert_eq!(
        batched_proj.projection_cursor().revision(),
        crate::ProjectionRevision(1)
    );
    assert_eq!(
        batched_proj.state_hash().unwrap(),
        sequential.state_hash().unwrap()
    );
}

#[test]
fn apply_changes_rolls_back_entire_batch_on_decode_scope_or_semantic_failure() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000201"),
    );
    let seed = runtime.seed_root_text("base").unwrap();
    let text_id = created_root_text_of(&seed);

    // Pre-buffer one unrelated pending change so we prove pre-existing pending state is untouched.
    let missing_parent = ChangeId::from_bytes([0x77; 32]);
    let pre_pending = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000209"),
        actor_sequence: 1,
        dependencies: vec![missing_parent],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::RootTextCreate],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap();
    runtime.apply_change(&pre_pending).unwrap();
    assert_eq!(runtime.graph().pending().len(), 1);

    let mut peer = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000202"),
    );
    peer.apply_change(&seed.outbound_change).unwrap();
    let valid_c1 = peer
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 4,
                text: "+valid".into(),
            }],
        )
        .unwrap()
        .outbound_change;

    let extra_pending = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000208"),
        actor_sequence: 1,
        dependencies: vec![ChangeId::from_bytes([0x88; 32])],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::RootTextCreate],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap();

    let wrong_scope_c2 = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id: ScopeId::from_bytes([0xfe; 16]),
        actor_id: actor("00000000000000000000000000000203"),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::RootTextCreate],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap();

    // Ready change (no missing deps) that fails semantically by deleting an unknown run.
    let semantic_invalid_c2 = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000204"),
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(actor("00000000000000000000000000000204"), 99, 0).unwrap(),
                start_scalar: 0,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap();

    let malformed_cbor: &[u8] = &[0xff, 0x00, 0x01];

    let before_hash = runtime.state_hash().unwrap();
    let before_cursor = runtime.projection_cursor();
    let before_blob = runtime.current_snapshot().snapshot_blob_bytes().unwrap();

    let cases: [&[&[u8]]; 4] = [
        &[valid_c1.as_slice(), malformed_cbor],
        &[
            extra_pending.as_slice(),
            valid_c1.as_slice(),
            wrong_scope_c2.as_slice(),
        ],
        &[valid_c1.as_slice(), semantic_invalid_c2.as_slice()],
        &[extra_pending.as_slice(), malformed_cbor],
    ];

    for (idx, batch_slices) in cases.iter().enumerate() {
        assert!(
            runtime.apply_changes(batch_slices.iter().copied()).is_err(),
            "apply_changes case {idx} must fail"
        );
        assert_eq!(runtime.visible_text(text_id), "base", "case {idx}");
        assert_eq!(runtime.graph().pending().len(), 1, "case {idx}");
        assert_eq!(runtime.projection_cursor(), before_cursor, "case {idx}");
        assert_eq!(runtime.state_hash().unwrap(), before_hash, "case {idx}");
        assert_eq!(
            runtime.current_snapshot().snapshot_blob_bytes().unwrap(),
            before_blob,
            "case {idx}"
        );

        assert!(
            runtime
                .apply_changes_projected(batch_slices.iter().copied())
                .is_err(),
            "apply_changes_projected case {idx} must fail"
        );
        assert_eq!(runtime.visible_text(text_id), "base", "proj case {idx}");
        assert_eq!(runtime.graph().pending().len(), 1, "proj case {idx}");
        assert_eq!(
            runtime.projection_cursor(),
            before_cursor,
            "proj case {idx}"
        );
        assert_eq!(
            runtime.state_hash().unwrap(),
            before_hash,
            "proj case {idx}"
        );
    }
}

#[test]
fn apply_changes_empty_duplicate_pending_quarantine_and_sealed_semantics() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let mut runtime = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("00000000000000000000000000000301"),
    );

    // 1. Empty batch on empty runtime -> no-op, revision stays 0.
    let empty_slices: [&[u8]; 0] = [];
    let empty_plain = runtime.apply_changes(empty_slices).unwrap();
    assert_eq!(empty_plain.accepted_changes, 0);
    assert_eq!(empty_plain.pending_changes, 0);
    assert!(empty_plain.patches.is_empty());
    assert_eq!(
        runtime.projection_cursor().revision(),
        crate::ProjectionRevision(0)
    );

    let empty_proj = runtime.apply_changes_projected(empty_slices).unwrap();
    assert_eq!(empty_proj.accepted_changes, 0);
    assert_eq!(empty_proj.pending_changes, 0);
    assert_eq!(empty_proj.batch.base_revision, empty_proj.batch.revision);
    assert!(empty_proj.batch.patches.is_empty());

    // 2. Pending-only batch -> buffers pending, reports PendingDependencies, keeps revision 0.
    let future_change = ChangeBody::new(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000302"),
        actor_sequence: 1,
        dependencies: vec![ChangeId::from_bytes([0x55; 32])],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::RootTextCreate],
    })
    .unwrap()
    .canonical_bytes()
    .unwrap();
    let pending_proj = runtime
        .apply_changes_projected([future_change.as_slice()])
        .unwrap();
    assert_eq!(pending_proj.accepted_changes, 0);
    assert_eq!(pending_proj.pending_changes, 1);
    assert_eq!(
        pending_proj.batch.base_revision,
        crate::ProjectionRevision(0)
    );
    assert_eq!(pending_proj.batch.revision, crate::ProjectionRevision(0));
    assert_eq!(
        pending_proj.batch.diagnostics,
        vec![crate::ProjectionDiagnostic::PendingDependencies { count: 1 }]
    );

    // Empty batch while pending_changes == 1 -> reports pending_changes == 1, no revision bump.
    let empty_with_pending = runtime.apply_changes_projected(empty_slices).unwrap();
    assert_eq!(empty_with_pending.pending_changes, 1);
    assert_eq!(
        empty_with_pending.batch.base_revision,
        empty_with_pending.batch.revision
    );
    assert_eq!(
        empty_with_pending.batch.diagnostics,
        vec![crate::ProjectionDiagnostic::PendingDependencies { count: 1 }]
    );

    // 3. Actor-fork winner then loser batch -> advances revision once on winner and once on loser,
    //    and 0 on duplicate redelivery.
    let fork_actor = actor("00000000000000000000000000000303");
    let mut fork_a = DocumentRuntime::new(document_id, scope_id, fork_actor);
    let c_a = fork_a.seed_root_text("alpha").unwrap();
    let mut fork_b = DocumentRuntime::new(document_id, scope_id, fork_actor);
    let c_b = fork_b.seed_root_text("bravo").unwrap();
    let (winner, loser) = if c_a.change_id < c_b.change_id {
        (&c_a, &c_b)
    } else {
        (&c_b, &c_a)
    };

    let win_res = runtime
        .apply_changes_projected([winner.outbound_change.as_slice()])
        .unwrap();
    assert_eq!(win_res.accepted_changes, 1);
    assert_eq!(win_res.batch.revision, crate::ProjectionRevision(1));

    let lose_res = runtime
        .apply_changes_projected([loser.outbound_change.as_slice()])
        .unwrap();
    assert_eq!(lose_res.accepted_changes, 0);
    assert_eq!(lose_res.batch.base_revision, crate::ProjectionRevision(1));
    assert_eq!(lose_res.batch.revision, crate::ProjectionRevision(2));
    assert!(lose_res.batch.patches.is_empty());
    assert!(lose_res
        .batch
        .diagnostics
        .contains(&crate::ProjectionDiagnostic::Quarantined {
            changes: vec![loser.change_id],
        }));

    let dup_res = runtime
        .apply_changes_projected([
            winner.outbound_change.as_slice(),
            loser.outbound_change.as_slice(),
            future_change.as_slice(),
        ])
        .unwrap();
    assert_eq!(dup_res.accepted_changes, 0);
    assert_eq!(dup_res.batch.base_revision, crate::ProjectionRevision(2));
    assert_eq!(dup_res.batch.revision, crate::ProjectionRevision(2));
    assert!(dup_res.batch.patches.is_empty());

    // 4. Sealed runtime refuses both empty and non-empty batches with DocumentSealed.
    let succ_doc = DocumentId::from_bytes([0x99; 16]);
    let succ_scope = ScopeId::from_bytes([0x99; 16]);
    runtime.seal(succ_doc, succ_scope).unwrap();
    let sealed_hash = runtime.state_hash().unwrap();
    let sealed_cursor = runtime.projection_cursor();

    for res in [
        runtime.apply_changes(empty_slices).map(|_| ()),
        runtime
            .apply_changes([winner.outbound_change.as_slice()])
            .map(|_| ()),
        runtime.apply_changes_projected(empty_slices).map(|_| ()),
        runtime
            .apply_changes_projected([winner.outbound_change.as_slice()])
            .map(|_| ()),
    ] {
        assert!(matches!(
            res,
            Err(CollabError::DocumentSealed {
                successor_document_id,
                successor_scope_id,
            }) if successor_document_id == succ_doc && successor_scope_id == succ_scope
        ));
    }
    assert_eq!(runtime.state_hash().unwrap(), sealed_hash);
    assert_eq!(runtime.projection_cursor(), sealed_cursor);
}
