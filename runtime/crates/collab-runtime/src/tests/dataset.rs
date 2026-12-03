//! Runtime tests: datasets, tables, and charts as generic components (RM4.2 item 1 split; ported
//! to the generic registers by RM4.5 R2c). A dataset is a `core.dataset@1` component created by
//! operation 129 whose cells are `profile_map` registers written by operation 130, and a table or
//! chart view is a `core.derived-view.v1` component over it. The tests build the generic
//! `CreateComponent` and `SetField` commands through `crate::sugar` (the runtime has no typed
//! dataset command, RM4.5 R5), and the identities are derived (ADR-0022 decision 2.1), so a test
//! reads them from the commit or step result.

use super::*;
use crate::document::DocumentRuntime;
use collab_history::ValidatedChange;
use collab_types::CanonicalValue;

fn new_runtime(actor_hex: &str) -> DocumentRuntime {
    DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(actor_hex))
}

#[test]
fn component_cache_invalidates_on_dataset_mutation() {
    // Every mutation of a dataset moves the state hash. The component canonical-bytes caches of
    // the typed model are gone (the cells are generic registers), and the guard stays: each commit
    // computes the state hash, and the next mutation must move it.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut runtime);
    let hash_empty = runtime.state_hash().unwrap();

    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row-1", "score", 7)],
        )
        .unwrap();
    let hash_first_cell = runtime.state_hash().unwrap();
    assert_ne!(
        hash_empty, hash_first_cell,
        "inserting a dataset cell must change the state hash"
    );

    runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row-1", "score", 9)],
        )
        .unwrap();
    let hash_overwritten = runtime.state_hash().unwrap();
    assert_ne!(
        hash_first_cell, hash_overwritten,
        "overwriting a cell must change the state hash"
    );
}

#[test]
fn dataset_write_clones_only_the_touched_store() {
    // A cell write mutates the component store only: the text and comment stores stay shared with
    // the snapshot that was captured before the write, and the source runtime does not see the
    // writer's cell.
    let mut source = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut source);
    let mut writer = source.clone();
    let texts_before = writer.texts.share();
    let comments_before = writer.comments.share();

    writer
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 7)],
        )
        .unwrap();

    assert!(std::sync::Arc::ptr_eq(&texts_before, &writer.texts.share()));
    assert!(std::sync::Arc::ptr_eq(
        &comments_before,
        &writer.comments.share()
    ));
    assert!(source
        .dataset(dataset_id)
        .unwrap()
        .visible_cell("row", "score")
        .is_none());
    assert_eq!(
        writer
            .dataset(dataset_id)
            .unwrap()
            .visible_cell("row", "score"),
        Some(DatasetCellValue::Int(7))
    );
}

#[test]
fn concurrent_dataset_writes_converge_as_a_causal_maxima_antichain() {
    let mut base = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut base);

    let mut writer_a = base.clone();
    writer_a.set_actor(actor("0000000000000000000000000000000a"));
    let write_a = writer_a
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 10)],
        )
        .unwrap()
        .outbound_change;
    let mut writer_b = base.clone();
    writer_b.set_actor(actor("0000000000000000000000000000000b"));
    let write_b = writer_b
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 20)],
        )
        .unwrap()
        .outbound_change;

    let mut left = base.clone();
    left.apply_change(&write_a).unwrap();
    left.apply_change(&write_b).unwrap();
    let mut right = base;
    right.apply_change(&write_b).unwrap();
    right.apply_change(&write_a).unwrap();

    assert_eq!(left.state_hash().unwrap(), right.state_hash().unwrap());
    let dataset = left.dataset(dataset_id).unwrap();
    assert_eq!(dataset.candidate_count("row", "score"), 2);
    assert_eq!(
        dataset.visible_cell("row", "score"),
        Some(DatasetCellValue::Int(20))
    );
}

#[test]
fn non_transitive_dataset_shape_converges_in_all_delivery_permutations() {
    let mut base = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut base);
    let mut a = base.clone();
    a.set_actor(actor("000000000000000000000000000000fa"));
    let change_a = a
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 1)],
        )
        .unwrap()
        .outbound_change;
    let mut b = base.clone();
    b.apply_change(&change_a).unwrap();
    b.set_actor(actor("00000000000000000000000000000001"));
    let change_b = b
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 2)],
        )
        .unwrap()
        .outbound_change;
    let mut c = base.clone();
    c.set_actor(actor("00000000000000000000000000000080"));
    let change_c = c
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 3)],
        )
        .unwrap()
        .outbound_change;
    let changes = [&change_a, &change_b, &change_c];
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut expected = None;
    for order in orders {
        let mut replica = base.clone();
        for index in order {
            replica.apply_change(changes[index]).unwrap();
        }
        let hash = replica.state_hash().unwrap();
        assert_eq!(
            replica
                .dataset(dataset_id)
                .unwrap()
                .candidate_count("row", "score"),
            2
        );
        if let Some(expected) = expected {
            assert_eq!(hash, expected);
        } else {
            expected = Some(hash);
        }
    }
}

#[test]
fn hidden_dataset_candidate_changes_state_without_projection_patches() {
    let mut base = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut base);
    let mut high = base.clone();
    high.set_actor(actor("ffffffffffffffffffffffffffffffff"));
    let high_change = high
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 9)],
        )
        .unwrap()
        .outbound_change;
    let mut low = base.clone();
    low.set_actor(actor("00000000000000000000000000000002"));
    let low_change = low
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 2)],
        )
        .unwrap()
        .outbound_change;
    let mut replica = base;
    replica.apply_change(&high_change).unwrap();
    let before = replica.state_hash().unwrap();
    let result = replica.apply_change(&low_change).unwrap();
    assert!(result.patches.is_empty());
    assert_ne!(replica.state_hash().unwrap(), before);
    assert_eq!(
        replica
            .dataset(dataset_id)
            .unwrap()
            .visible_cell("row", "score"),
        Some(DatasetCellValue::Int(9))
    );
}

#[test]
fn snapshot_v2_plus_concurrent_dataset_tail_matches_full_replay() {
    let mut base = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut base);
    let mut online = base.clone();
    online.set_actor(actor("000000000000000000000000000000aa"));
    let online_change = online
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 10)],
        )
        .unwrap()
        .outbound_change;
    let mut offline = base.clone();
    offline.set_actor(actor("000000000000000000000000000000bb"));
    let offline_change = offline
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 20)],
        )
        .unwrap()
        .outbound_change;

    let snapshot_bytes = online.current_snapshot().snapshot_blob_bytes().unwrap();
    let snapshot = Snapshot::decode_canonical(&snapshot_bytes).unwrap();
    let mut restored =
        DocumentRuntime::from_snapshot(snapshot, actor("000000000000000000000000000000cc"))
            .unwrap();
    restored.apply_change(&offline_change).unwrap();
    let mut replay = base;
    replay.apply_change(&online_change).unwrap();
    replay.apply_change(&offline_change).unwrap();
    assert_eq!(restored.state_hash().unwrap(), replay.state_hash().unwrap());
    assert_eq!(
        restored.generic_component(dataset_id),
        replay.generic_component(dataset_id),
        "the registers of the restored and the replayed dataset are equal"
    );
    assert_eq!(
        restored.dataset(dataset_id).unwrap().visible_rows(),
        replay.dataset(dataset_id).unwrap().visible_rows()
    );
    let restored_snapshot = restored.current_snapshot();
    let replay_snapshot = replay.current_snapshot();
    assert_eq!(
        restored_snapshot.canonical_state_bytes().unwrap(),
        replay_snapshot.canonical_state_bytes().unwrap()
    );
    assert_eq!(
        restored_snapshot.snapshot_blob_bytes().unwrap(),
        replay_snapshot.snapshot_blob_bytes().unwrap()
    );
    assert_eq!(
        restored_snapshot.snapshot_blob_hash().unwrap(),
        replay_snapshot.snapshot_blob_hash().unwrap()
    );

    let mut descendant_writer = online.clone();
    descendant_writer.set_actor(actor("000000000000000000000000000000dd"));
    let descendant = descendant_writer
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 30)],
        )
        .unwrap()
        .outbound_change;
    let mut restored_descendant = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&snapshot_bytes).unwrap(),
        actor("000000000000000000000000000000ee"),
    )
    .unwrap();
    restored_descendant.apply_change(&descendant).unwrap();
    let mut replay_descendant = online;
    replay_descendant.apply_change(&descendant).unwrap();
    assert_eq!(
        restored_descendant.generic_component(dataset_id),
        replay_descendant.generic_component(dataset_id)
    );
    assert_eq!(
        restored_descendant
            .dataset(dataset_id)
            .unwrap()
            .candidate_count("row", "score"),
        1,
        "a write that descends from the snapshot head dominates its candidate"
    );
    let restored_snapshot = restored_descendant.current_snapshot();
    let replay_snapshot = replay_descendant.current_snapshot();
    assert_eq!(
        restored_snapshot.canonical_state_bytes().unwrap(),
        replay_snapshot.canonical_state_bytes().unwrap()
    );
    assert_eq!(
        restored_snapshot.snapshot_blob_bytes().unwrap(),
        replay_snapshot.snapshot_blob_bytes().unwrap()
    );
    assert_eq!(
        restored_snapshot.snapshot_blob_hash().unwrap(),
        replay_snapshot.snapshot_blob_hash().unwrap()
    );
}

#[test]
fn dataset_edit_updates_table_and_chart_projection_locally() {
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let (ids, _) = create_dataset_with_views(
        &mut runtime,
        &[
            ("row-1", "name", DatasetCellValue::Text("Ada".into())),
            ("row-1", "score", DatasetCellValue::Int(10)),
        ],
    );
    let DatasetIds {
        dataset: dataset_id,
        table: table_id,
        chart: chart_id,
    } = ids;

    let edit = runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row-1", "score", 12)],
        )
        .unwrap();

    assert_eq!(
        edit.patches,
        [
            vec![cell_changed(dataset_id, "row-1", "score")],
            derived_in_order(&[table_id, chart_id]),
        ]
        .concat()
    );
    let table = runtime.table_projection(table_id).unwrap();
    assert_eq!(table.dataset_id, dataset_id);
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0].row_id, "row-1");
    assert_eq!(
        table.rows[0].cells,
        vec![
            ("name".into(), Some(DatasetCellValue::Text("Ada".into()))),
            ("score".into(), Some(DatasetCellValue::Int(12))),
        ]
    );
    let chart = runtime.chart_projection(chart_id).unwrap();
    assert_eq!(
        chart.points,
        vec![ChartPoint {
            row_id: "row-1".into(),
            label: "Ada".into(),
            value: 12,
        }]
    );
}

#[test]
fn dataset_edit_updates_table_and_chart_projection_on_remote_replica() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let mut source = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000a"),
    );
    let (ids, setup) = create_dataset_with_views(
        &mut source,
        &[
            ("row-1", "name", DatasetCellValue::Text("Grace".into())),
            ("row-1", "score", DatasetCellValue::Int(18)),
        ],
    );
    let DatasetIds {
        dataset: dataset_id,
        table: table_id,
        chart: chart_id,
    } = ids;
    let edit = source
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row-1", "score", 21)],
        )
        .unwrap();

    let mut target = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000b"),
    );
    let created = target.apply_change(&setup.outbound_change).unwrap();
    assert_eq!(
        created.patches,
        [
            changed_in_order(vec![
                Patch::ComponentChanged {
                    component_id: dataset_id,
                    field_paths: created_dataset_paths(&[("row-1", "name"), ("row-1", "score")]),
                },
                Patch::ComponentChanged {
                    component_id: chart_id,
                    field_paths: vec![
                        ("label_field".to_owned(), None),
                        ("value_field".to_owned(), None),
                    ],
                },
            ]),
            derived_in_order(&[table_id, chart_id]),
        ]
        .concat(),
        "a remote replica reports the created dataset, its cells, and the created views"
    );
    let applied = target.apply_change(&edit.outbound_change).unwrap();

    assert_eq!(applied.accepted_changes, 1);
    assert_eq!(
        applied.patches,
        [
            vec![cell_changed(dataset_id, "row-1", "score")],
            derived_in_order(&[table_id, chart_id]),
        ]
        .concat()
    );
    assert_eq!(
        target.table_projection(table_id).unwrap(),
        source.table_projection(table_id).unwrap()
    );
    assert_eq!(
        target.chart_projection(chart_id).unwrap(),
        source.chart_projection(chart_id).unwrap()
    );
    assert_eq!(target.state_hash().unwrap(), source.state_hash().unwrap());
}

#[test]
fn dataset_views_survive_snapshot_round_trip() {
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let (ids, _) = create_dataset_with_views(
        &mut runtime,
        &[
            ("row-1", "name", DatasetCellValue::Text("Katherine".into())),
            ("row-1", "score", DatasetCellValue::Int(99)),
        ],
    );

    let snapshot =
        Snapshot::decode_canonical(&runtime.current_snapshot().snapshot_blob_bytes().unwrap())
            .unwrap();
    let restored =
        DocumentRuntime::from_snapshot(snapshot, actor("00000000000000000000000000000002"))
            .unwrap();

    assert_eq!(
        restored.table_projection(ids.table).unwrap(),
        runtime.table_projection(ids.table).unwrap()
    );
    assert_eq!(
        restored.chart_projection(ids.chart).unwrap(),
        runtime.chart_projection(ids.chart).unwrap()
    );
    assert_eq!(
        restored.state_hash().unwrap(),
        runtime.state_hash().unwrap()
    );
    assert_incremental_encoding_matches_rebuild(&restored);
}

#[test]
fn dataset_cell_type_mismatch_fails_without_mutation() {
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let (ids, _) = create_dataset_with_views(
        &mut runtime,
        &[("row-1", "score", DatasetCellValue::Int(5))],
    );
    let before = runtime.state_hash().unwrap();

    assert!(runtime
        .transact(
            TransactionMetadata::default(),
            &[sugar::set_dataset_cell_command(
                ids.dataset,
                "row-1",
                "score",
                &DatasetCellValue::Text("wrong".into())
            )
            .unwrap()],
        )
        .is_err());

    assert_eq!(runtime.state_hash().unwrap(), before);
    assert_eq!(
        runtime.table_projection(ids.table).unwrap().rows[0].cells,
        vec![
            ("name".into(), None),
            ("score".into(), Some(DatasetCellValue::Int(5))),
        ]
    );
}

// -------------------------------------------------------------------------------------------------
// RM4.5 R2c failure list N15 to N28: lowering, identities, validation, patches, rebuild, order.

fn change_operations(bytes: &[u8]) -> Vec<Operation> {
    ValidatedChange::decode(bytes)
        .unwrap()
        .body()
        .operations()
        .to_vec()
}

#[test]
fn component_sugar_builds_generic_operations() {
    // N15 (R5): the sugar commands of a dataset, its views, and its cells are operations 129 and 130
    // of the official definitions, and no change holds an operation 112 to 115.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let (ids, setup) = create_dataset_with_views(
        &mut runtime,
        &[
            ("row-1", "name", DatasetCellValue::Text("Ada".into())),
            ("row-1", "score", DatasetCellValue::Int(10)),
        ],
    );
    let operations = change_operations(&setup.outbound_change);
    assert_eq!(operations.len(), 5, "dataset, table, chart, and two cells");
    let registry = collab_snapshot::kernel::ComponentRegistry::official();
    let pinned = |type_id: &str| {
        registry
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
            })
            .unwrap()
            .hash()
    };
    let Operation::ComponentCreate(dataset) = &operations[0] else {
        panic!("CreateDataset lowers to operation 129")
    };
    assert_eq!(dataset.definition.type_id, "core.dataset");
    assert_eq!(dataset.definition.definition_hash, pinned("core.dataset"));
    assert!(dataset.references.is_empty());
    assert_eq!(
        dataset.initial_fields.keys().collect::<Vec<_>>(),
        vec!["columns"]
    );
    let Operation::ComponentCreate(table) = &operations[1] else {
        panic!("CreateTableView lowers to operation 129")
    };
    assert_eq!(table.definition.type_id, "core.table-view");
    assert_eq!(table.definition.definition_hash, pinned("core.table-view"));
    assert_eq!(table.references["source"].target_component, ids.dataset);
    assert!(table.initial_fields.is_empty());
    let Operation::ComponentCreate(chart) = &operations[2] else {
        panic!("CreateChartView lowers to operation 129")
    };
    assert_eq!(chart.definition.type_id, "core.chart-view");
    assert_eq!(chart.references["source"].target_component, ids.dataset);
    assert_eq!(
        chart.initial_fields,
        std::collections::BTreeMap::from([
            (
                "label_field".to_owned(),
                CanonicalValue::Text("name".into())
            ),
            (
                "value_field".to_owned(),
                CanonicalValue::Text("score".into())
            ),
        ])
    );
    for (operation, field, value) in [
        (&operations[3], "name", CanonicalValue::Text("Ada".into())),
        (&operations[4], "score", CanonicalValue::Int(10)),
    ] {
        let Operation::ComponentSetField(write) = operation else {
            panic!("SetDatasetCell lowers to operation 130")
        };
        assert_eq!(write.component_id, ids.dataset);
        assert_eq!(write.field, "cells");
        assert_eq!(
            write.key.as_deref(),
            Some(
                collab_snapshot::kernel::dataset_cell_key("row-1", field)
                    .unwrap()
                    .as_str()
            )
        );
        assert_eq!(write.value, MarkValue::Set(value));
    }
    // Operations 112 to 115 are removed (RM4.5 R3): every operation of the lowering is one of
    // the supported codes, and the Operation type has no variant for the removed ones.
    assert!(operations
        .iter()
        .all(|operation| collab_types::CHANGE_BODY_OPERATION_TAGS.contains(&operation.opcode())));
}

#[test]
fn dataset_commands_report_created_identities() {
    // N16: the commit result reports the created dataset, which is derived from the creating
    // operation and is not an identity that the host chose.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let result = runtime
        .transact(
            TransactionMetadata::default(),
            &[runtime.dataset_command(&dataset_fields())],
        )
        .unwrap();
    assert_eq!(result.created.len(), 1, "a dataset owns no text");
    let dataset_id = created_component_of_commit(&result);
    let creating = runtime.generic_component(dataset_id).unwrap().created_by();
    assert_eq!(
        dataset_id,
        collab_history::component_id_for_create(creating).unwrap()
    );
    assert_eq!(
        result.patches,
        vec![Patch::ComponentChanged {
            component_id: dataset_id,
            field_paths: vec![("columns".to_owned(), None)],
        }]
    );
}

#[test]
fn view_commands_report_created_identities() {
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut runtime);
    let table = runtime
        .transact(
            TransactionMetadata::default(),
            &[runtime.table_view_command(dataset_id)],
        )
        .unwrap();
    let table_id = created_component_of_commit(&table);
    assert_eq!(table.patches, vec![derived_changed(table_id)]);
    let chart = runtime
        .transact(
            TransactionMetadata::default(),
            &[runtime.chart_view_command(dataset_id, "name", "score")],
        )
        .unwrap();
    let chart_id = created_component_of_commit(&chart);
    assert_eq!(
        chart.patches,
        vec![
            Patch::ComponentChanged {
                component_id: chart_id,
                field_paths: vec![
                    ("label_field".to_owned(), None),
                    ("value_field".to_owned(), None),
                ],
            },
            derived_changed(chart_id),
        ]
    );
    assert_ne!(table_id, chart_id);
    assert_eq!(runtime.table_view(table_id).unwrap().dataset_id, dataset_id);
    assert_eq!(runtime.chart_view(chart_id).unwrap().dataset_id, dataset_id);
    assert!(runtime.table_view(chart_id).is_none());
    assert!(runtime.chart_view(table_id).is_none());
}

#[test]
fn dataset_command_validation_classes() {
    // N18 (R5): the generic surface keeps the replicated rules (ADR-0023 D1 to D5, V1, V2) and no
    // profile-specific local rule. A refusal keeps the class of the kernel (InvalidEnvelope for a
    // value that breaks a rule of the definition, InvalidComponentReference for a missing source),
    // and leaves the state unchanged. Two local rules of the removed typed commands have no
    // replicated counterpart and are therefore admitted: a dataset with no column, and a chart whose
    // label and value columns are the same, missing, or of the wrong type (rule V2 admits any pair
    // of names and the projection reports the mismatch).
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut runtime);
    let field = |name: &str, field_type| DatasetField {
        field_id: name.into(),
        field_type,
    };
    let before = runtime.state_hash().unwrap();
    let refused = |runtime: &mut DocumentRuntime, command: Command| {
        runtime
            .transact(TransactionMetadata::default(), &[command])
            .unwrap_err()
    };
    let invalid_envelope = CollabError::ComponentKernel(ComponentKernelError::InvalidEnvelope);
    for (fields, why) in [
        (
            vec![
                field("a", DatasetFieldType::Int),
                field("a", DatasetFieldType::Text),
            ],
            "a duplicate field identifier",
        ),
        (
            vec![field("", DatasetFieldType::Int)],
            "an empty identifier",
        ),
        (
            vec![field(&"x".repeat(65), DatasetFieldType::Int)],
            "a 65-byte identifier",
        ),
    ] {
        let command = runtime.dataset_command(&fields);
        assert_eq!(refused(&mut runtime, command), invalid_envelope, "{why}");
    }
    let unknown = ComponentId::from_bytes([0x7e; 16]);
    let missing_source =
        CollabError::ComponentKernel(ComponentKernelError::InvalidComponentReference);
    for (command, expected, why) in [
        (
            set_int_cell(unknown, "row", "score", 1),
            missing_source.clone(),
            "an unknown dataset",
        ),
        (
            set_int_cell(dataset_id, "row", "missing", 1),
            invalid_envelope.clone(),
            "an unknown column",
        ),
        (
            sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "score",
                &DatasetCellValue::Text("x".into()),
            )
            .unwrap(),
            invalid_envelope.clone(),
            "a value of the wrong type",
        ),
        (
            runtime.table_view_command(unknown),
            missing_source.clone(),
            "a table over an unknown dataset",
        ),
        (
            runtime.chart_view_command(unknown, "name", "score"),
            missing_source,
            "a chart over an unknown dataset",
        ),
    ] {
        assert_eq!(refused(&mut runtime, command), expected, "{why}");
    }
    // A cell key names two identifiers of 1 to 64 bytes, so the key builder refuses an empty row.
    assert_eq!(
        sugar::set_dataset_cell_command(dataset_id, "", "score", &DatasetCellValue::Int(1))
            .unwrap_err(),
        invalid_envelope
    );
    assert_eq!(runtime.state_hash().unwrap(), before);

    // The replicated rules admit these (each one changes the state).
    let mut admitted = before;
    for (command, why) in [
        (runtime.dataset_command(&[]), "a dataset with no column"),
        (
            runtime.chart_view_command(dataset_id, "score", "score"),
            "a chart whose label equals its value field",
        ),
        (
            runtime.chart_view_command(dataset_id, "score", "name"),
            "a chart whose label is not text",
        ),
        (
            runtime.chart_view_command(dataset_id, "missing", "score"),
            "a chart over a missing column",
        ),
    ] {
        runtime
            .transact(TransactionMetadata::default(), &[command])
            .unwrap_or_else(|error| panic!("{why} is admitted: {error:?}"));
        let after = runtime.state_hash().unwrap();
        assert_ne!(after, admitted, "{why}");
        admitted = after;
    }
}

#[test]
fn dataset_commands_refuse_a_tombstoned_dataset() {
    // N18 (ADR-0018 section 2, the local lifecycle rule): a tombstoned dataset takes no cell write
    // and no view.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut runtime);
    runtime
        .transact(
            TransactionMetadata::default(),
            &[
                Command::AttachComponent {
                    component_id: dataset_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                Command::TombstoneComponent {
                    component_id: dataset_id,
                },
            ],
        )
        .unwrap();
    for command in [
        set_int_cell(dataset_id, "row", "score", 1),
        runtime.table_view_command(dataset_id),
        runtime.chart_view_command(dataset_id, "name", "score"),
    ] {
        assert_eq!(
            runtime
                .transact(TransactionMetadata::default(), &[command])
                .unwrap_err(),
            CollabError::ComponentKernel(ComponentKernelError::ComponentTombstoned)
        );
    }
}

#[test]
fn set_dataset_cell_on_a_non_dataset_is_refused() {
    // N19: a paragraph is not a dataset.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let created = runtime.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    let paragraph = created_component_of_commit(&created);
    // The kernel refuses a write to a field that the paragraph definition does not hold.
    assert_eq!(
        runtime
            .transact(
                TransactionMetadata::default(),
                &[set_int_cell(paragraph, "row", "score", 1)]
            )
            .unwrap_err(),
        CollabError::ComponentKernel(ComponentKernelError::InvalidEnvelope)
    );
    assert!(runtime.dataset(paragraph).is_none());
}

#[test]
fn dataset_command_failure_rolls_back_inside_a_transaction() {
    // N20: a failed command leaves the overlay as it was, and the commands before it commit.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let dataset_id = created_component_of(
        &runtime
            .execute(handle, runtime.dataset_command(&dataset_fields()))
            .unwrap(),
    );
    runtime
        .execute(handle, set_int_cell(dataset_id, "row", "score", 1))
        .unwrap();
    assert!(runtime
        .execute(
            handle,
            sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "score",
                &DatasetCellValue::Text("wrong".into())
            )
            .unwrap(),
        )
        .is_err());
    // A view over a source that does not exist fails at its step and leaves no trace (rule C5).
    assert!(runtime
        .execute(
            handle,
            runtime.chart_view_command(ComponentId::from_bytes([0x7e; 16]), "score", "name"),
        )
        .is_err());
    runtime
        .execute(handle, set_int_cell(dataset_id, "row", "score", 2))
        .unwrap();
    let committed = runtime.commit(handle).unwrap();
    let operations = change_operations(&committed.outbound_change);
    assert_eq!(operations.len(), 3, "the creation and the two good writes");
    assert_eq!(
        runtime
            .dataset(dataset_id)
            .unwrap()
            .visible_cell("row", "score"),
        Some(DatasetCellValue::Int(2))
    );
}

#[test]
fn dataset_transaction_names_the_created_dataset() {
    // N21: two datasets created in one transaction are named by their own derived identities.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let first = created_component_of(
        &runtime
            .execute(handle, runtime.dataset_command(&dataset_fields()))
            .unwrap(),
    );
    let second = created_component_of(
        &runtime
            .execute(handle, runtime.dataset_command(&dataset_fields()))
            .unwrap(),
    );
    assert_ne!(first, second);
    runtime
        .execute(handle, set_int_cell(first, "row", "score", 1))
        .unwrap();
    runtime
        .execute(handle, set_int_cell(second, "row", "score", 2))
        .unwrap();
    runtime.commit(handle).unwrap();
    assert_eq!(
        runtime.dataset(first).unwrap().visible_cell("row", "score"),
        Some(DatasetCellValue::Int(1))
    );
    assert_eq!(
        runtime
            .dataset(second)
            .unwrap()
            .visible_cell("row", "score"),
        Some(DatasetCellValue::Int(2))
    );
}

#[test]
fn same_value_cell_write_emits_no_patch() {
    // N23 (rule P-C): a write of the value that is already visible changes the register (the new
    // write replaces the old candidate) and changes no visible value, so it emits no patch.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let (ids, _) = create_dataset_with_views(
        &mut runtime,
        &[
            ("row", "name", DatasetCellValue::Text("Ada".into())),
            ("row", "score", DatasetCellValue::Int(5)),
        ],
    );
    let before = runtime.state_hash().unwrap();
    let same = runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(ids.dataset, "row", "score", 5)],
        )
        .unwrap();
    assert!(same.patches.is_empty());
    assert_ne!(
        same.state_hash, before,
        "the write is a new candidate of the register, so the canonical state changes"
    );
    let changed = runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(ids.dataset, "row", "score", 6)],
        )
        .unwrap();
    assert_eq!(changed.patches.len(), 3);
}

#[test]
fn chart_view_patch_follows_its_own_fields() {
    // N24 (rule V3): a chart changes only when its own point for the row changes. A write to a
    // column that is neither of its fields still changes the dataset and the table.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let columns = vec![
        DatasetField {
            field_id: "name".into(),
            field_type: DatasetFieldType::Text,
        },
        DatasetField {
            field_id: "score".into(),
            field_type: DatasetFieldType::Int,
        },
        DatasetField {
            field_id: "other".into(),
            field_type: DatasetFieldType::Int,
        },
    ];
    let created = runtime
        .transact(
            TransactionMetadata::default(),
            &[runtime.dataset_command(&columns)],
        )
        .unwrap();
    let dataset_id = created_component_of_commit(&created);
    let table_id = created_component_of_commit(
        &runtime
            .transact(
                TransactionMetadata::default(),
                &[runtime.table_view_command(dataset_id)],
            )
            .unwrap(),
    );
    let chart_id = created_component_of_commit(
        &runtime
            .transact(
                TransactionMetadata::default(),
                &[runtime.chart_view_command(dataset_id, "name", "score")],
            )
            .unwrap(),
    );
    let other = runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "other", 1)],
        )
        .unwrap();
    assert_eq!(
        other.patches,
        vec![
            cell_changed(dataset_id, "row", "other"),
            derived_changed(table_id)
        ],
        "the chart does not use the column"
    );
    // A row that has only a value cell has no point yet, so the chart does not change until the
    // label arrives.
    let value_only = runtime
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(dataset_id, "row", "score", 3)],
        )
        .unwrap();
    assert!(!value_only.patches.contains(&derived_changed(chart_id)));
    let label = runtime
        .transact(
            TransactionMetadata::default(),
            &[sugar::set_dataset_cell_command(
                dataset_id,
                "row",
                "name",
                &DatasetCellValue::Text("Ada".into()),
            )
            .unwrap()],
        )
        .unwrap();
    assert!(label.patches.contains(&derived_changed(chart_id)));
    assert_eq!(runtime.chart_projection(chart_id).unwrap().points.len(), 1);
}

#[test]
fn dataset_rebuild_diff_matches_scoped_diff() {
    // N25: the full diff that a rebuild uses reports the same dataset and view patches as the
    // scoped diff of an incoming change.
    let mut source = new_runtime("0000000000000000000000000000000a");
    let (ids, setup) = create_dataset_with_views(
        &mut source,
        &[
            ("row-1", "name", DatasetCellValue::Text("Ada".into())),
            ("row-1", "score", DatasetCellValue::Int(1)),
        ],
    );
    let edit = source
        .transact(
            TransactionMetadata::default(),
            &[set_int_cell(ids.dataset, "row-1", "score", 2)],
        )
        .unwrap();
    let mut before = new_runtime("0000000000000000000000000000000b");
    before.apply_change(&setup.outbound_change).unwrap();
    let scoped = {
        let mut replica = before.clone();
        replica.apply_change(&edit.outbound_change).unwrap().patches
    };
    let mut after = before.clone();
    after.apply_change(&edit.outbound_change).unwrap();
    let full = crate::patches::diff_materialized_to_patches(
        before.materialized_refs(),
        after.materialized_refs(),
        None,
        (before.graph(), after.graph()),
    )
    .unwrap();
    assert_eq!(full, scoped);
    let empty = new_runtime("00000000000000000000000000000003");
    let created_full = crate::patches::diff_materialized_to_patches(
        empty.materialized_refs(),
        before.materialized_refs(),
        None,
        (empty.graph(), before.graph()),
    )
    .unwrap();
    assert_eq!(
        created_full,
        [
            changed_in_order(vec![
                Patch::ComponentChanged {
                    component_id: ids.dataset,
                    field_paths: created_dataset_paths(&[("row-1", "name"), ("row-1", "score")]),
                },
                Patch::ComponentChanged {
                    component_id: ids.chart,
                    field_paths: vec![
                        ("label_field".to_owned(), None),
                        ("value_field".to_owned(), None),
                    ],
                },
            ]),
            derived_in_order(&[ids.table, ids.chart]),
        ]
        .concat()
    );
}

#[test]
fn remote_dataset_changes_converge_in_both_orders() {
    // N26 (rule O1): a cell write that arrives before its dataset waits for it, and both orders of
    // arrival reach the same state.
    let mut source = new_runtime("0000000000000000000000000000000a");
    let (ids, setup) = create_dataset_with_views(&mut source, &[]);
    let edit = source
        .transact(
            TransactionMetadata::default(),
            &[
                set_int_cell(ids.dataset, "row", "score", 4),
                sugar::set_dataset_cell_command(
                    ids.dataset,
                    "row",
                    "name",
                    &DatasetCellValue::Text("Ada".into()),
                )
                .unwrap(),
            ],
        )
        .unwrap();
    let mut in_order = new_runtime("0000000000000000000000000000000b");
    in_order.apply_change(&setup.outbound_change).unwrap();
    in_order.apply_change(&edit.outbound_change).unwrap();
    let mut reversed = new_runtime("0000000000000000000000000000000c");
    let waiting = reversed.apply_change(&edit.outbound_change).unwrap();
    assert_eq!(waiting.accepted_changes, 0);
    assert_eq!(waiting.pending_changes, 1);
    let promoted = reversed.apply_change(&setup.outbound_change).unwrap();
    assert_eq!(promoted.accepted_changes, 2);
    assert_eq!(
        in_order.state_hash().unwrap(),
        reversed.state_hash().unwrap()
    );
    assert_eq!(
        reversed.chart_projection(ids.chart).unwrap(),
        source.chart_projection(ids.chart).unwrap()
    );
}

#[test]
fn dataset_undo_is_not_frozen() {
    // N28: the undo of a dataset or view change stays unsupported.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let (_, setup) = create_dataset_with_views(&mut runtime, &[]);
    assert!(matches!(
        runtime.undo_change(setup.change_id, TransactionMetadata::default()),
        Err(CollabError::UnsupportedUndo(_))
    ));
}

#[test]
fn dataset_int_cell_is_the_signed_64_bit_range() {
    // ADR-0023 rule D3 says `int`; the official `cells` value schema bounds the int to the signed
    // 64-bit range (the range of the typed cell and of the wire grammar `i64`), so a value outside
    // it is refused at operation 130 with every other value of the wrong type, and the extremes
    // are admitted and read back.
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let dataset_id = create_dataset(&mut runtime);
    let write = |value: i128| Command::SetField {
        component_id: dataset_id,
        field: "cells".into(),
        key: Some(collab_snapshot::kernel::dataset_cell_key("row", "score").unwrap()),
        value: MarkValue::Set(CanonicalValue::Int(value)),
    };
    for refused in [i128::from(i64::MAX) + 1, i128::from(i64::MIN) - 1] {
        let before = runtime.state_hash().unwrap();
        assert!(runtime
            .transact(TransactionMetadata::default(), &[write(refused)])
            .is_err());
        assert_eq!(runtime.state_hash().unwrap(), before);
    }
    for (extreme, expected) in [(i64::MAX, "max"), (i64::MIN, "min")] {
        runtime
            .transact(
                TransactionMetadata::default(),
                &[write(i128::from(extreme))],
            )
            .unwrap_or_else(|error| panic!("the {expected} of i64 is admitted: {error:?}"));
        assert_eq!(
            runtime
                .dataset(dataset_id)
                .unwrap()
                .visible_cell("row", "score"),
            Some(DatasetCellValue::Int(extreme))
        );
    }
}

/// Failure detected (RM4.6 P3, BK5; the kernel-store clone assertion that RM4.4 held and RM4.5 lost,
/// in the entry form): a write to one component clones that component's entry and nothing else. The
/// untouched components, the registry entries, the owned-text and root-text stores, and the placement
/// reducer stay the same allocations; no runtime, no reducer, and no registry entry is cloned; the
/// outer map of the component store is not copied while the runtime is the only holder, and a held
/// snapshot costs one pointer-level copy and never an entry.
#[test]
fn dataset_write_clones_only_the_touched_entry() {
    use crate::counters;
    let mut runtime = new_runtime("00000000000000000000000000000001");
    let first = create_dataset(&mut runtime);
    let second = create_dataset(&mut runtime);
    runtime.transact_block(TextBlockKind::Paragraph, 0).unwrap();
    seed_root(&mut runtime, "root");
    let components: Vec<ComponentId> = runtime
        .component_kernel
        .generic_components()
        .map(|component| component.component_id())
        .collect();
    assert_eq!(components.len(), 3);

    let before = runtime.component_kernel.sharing_probe();
    counters::reset();
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[set_int_cell(first, "row", "score", 7)],
        )
        .unwrap();
    let counts = counters::read();
    let after = runtime.component_kernel.sharing_probe();
    assert_ne!(
        before.generic_entries[&first], after.generic_entries[&first],
        "the written component is a new entry"
    );
    for untouched in components.iter().filter(|id| **id != first) {
        assert_eq!(
            before.generic_entries[untouched], after.generic_entries[untouched],
            "an untouched component stays the same allocation"
        );
    }
    assert_eq!(before.registry_entries, after.registry_entries);
    assert_eq!(before.owned_texts, after.owned_texts);
    assert_eq!(before.root_texts, after.root_texts);
    assert_eq!(
        before.placement, after.placement,
        "the reducer is not copied"
    );
    assert_eq!(
        counts.component_clones, 1,
        "only the touched entry is cloned"
    );
    assert_eq!(counts.reducer_clones, 0);
    assert_eq!(counts.registry_entry_clones, 0);
    assert_eq!(counts.runtime_clones, 0);
    assert_eq!(counts.spine_copies, 0, "the runtime is the only holder");

    // A held snapshot shares the stores: the next write copies one outer map of pointers and one
    // entry, and the snapshot still observes the old value.
    let held = runtime.current_snapshot();
    let before = runtime.component_kernel.sharing_probe();
    counters::reset();
    runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[set_int_cell(second, "row", "score", 9)],
        )
        .unwrap();
    let counts = counters::read();
    let after = runtime.component_kernel.sharing_probe();
    assert_eq!(
        counts.component_clones, 1,
        "a held snapshot costs no entry clone"
    );
    assert!(counts.spine_copies <= 1, "at most one pointer-level copy");
    assert_eq!(counts.reducer_clones, 0);
    assert_ne!(
        before.generic_entries[&second],
        after.generic_entries[&second]
    );
    assert_eq!(
        before.generic_entries[&first],
        after.generic_entries[&first]
    );
    assert_eq!(
        held.component_kernel()
            .dataset(first)
            .unwrap()
            .visible_cell("row", "score"),
        Some(DatasetCellValue::Int(7))
    );
    assert!(held
        .component_kernel()
        .dataset(second)
        .unwrap()
        .visible_cell("row", "score")
        .is_none());
}
