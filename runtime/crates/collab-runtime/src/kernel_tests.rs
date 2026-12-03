use super::*;
use crate::sugar::{self, TextBlockKind};
use crate::tests::Sugar;
use collab_codec::{canonical_map, decode_canonical, encode, CborValue};
use collab_snapshot::kernel::{
    ComponentDefinition, ComponentDefinitionKey, ComponentRegistry, ResourceIdentity, ResourceOwner,
};
use collab_types::{
    ActorId, CanonicalValue, ComponentKernelError, DatasetField, PinnedDefinitionKey,
};
use std::collections::BTreeSet;

fn fields() -> Vec<DatasetField> {
    vec![
        DatasetField {
            field_id: "name".into(),
            field_type: DatasetFieldType::Text,
        },
        DatasetField {
            field_id: "score".into(),
            field_type: DatasetFieldType::Int,
        },
    ]
}
/// The component identities of a commit's created identities, in creation order (ADR-0022 2.1).
fn created_components(created: &[CreatedIdentity]) -> Vec<ComponentId> {
    created
        .iter()
        .filter_map(|identity| match identity {
            CreatedIdentity::Component(component) => Some(*component),
            CreatedIdentity::Text(_)
            | CreatedIdentity::Comment(_)
            | CreatedIdentity::RootText(_) => None,
        })
        .collect()
}

/// The owned texts of a commit's created identities, in creation order.
fn created_texts(created: &[CreatedIdentity]) -> Vec<TextId> {
    created
        .iter()
        .filter_map(|identity| match identity {
            CreatedIdentity::Text(text) => Some(*text),
            CreatedIdentity::Component(_)
            | CreatedIdentity::Comment(_)
            | CreatedIdentity::RootText(_) => None,
        })
        .collect()
}

fn runtime(actor: u8) -> DocumentRuntime {
    DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        ActorId::from_bytes([actor; 16]),
    )
}
fn map(value: CborValue) -> BTreeMap<String, CborValue> {
    let CborValue::Map(items) = value else {
        panic!("expected map")
    };
    items
        .into_iter()
        .map(|(key, value)| {
            let CborValue::Text(key) = key else { panic!() };
            (key, value)
        })
        .collect()
}
fn cbor_map(value: BTreeMap<String, CborValue>) -> CborValue {
    canonical_map(
        value
            .into_iter()
            .map(|(key, value)| (CborValue::Text(key), value)),
    )
    .unwrap()
}
/// The official manifest of `builtin@version` with a custom type identifier. A 131 carries
/// it, so a test introduces every custom definition through operation 131.
fn official_manifest_with_type(builtin: &str, version: u32, type_id: &str) -> CanonicalValue {
    let mut manifest = ComponentRegistry::official()
        .definition(&ComponentDefinitionKey {
            type_id: builtin.into(),
            schema_version: version,
        })
        .unwrap()
        .manifest()
        .unwrap();
    let CanonicalValue::Map(entries) = &mut manifest else {
        panic!("official manifests are maps")
    };
    for (key, value) in entries.iter_mut() {
        if key == &CanonicalValue::Text("type_id".into()) {
            *value = CanonicalValue::Text(type_id.into());
        }
    }
    manifest
}

fn custom_dataset_definition(type_id: &str) -> CanonicalValue {
    official_manifest_with_type("core.dataset", 1, type_id)
}

/// A definition that names `target` by one slot key, the reference whose visibility rule R-h judges
/// (RM4.5 R2c: the derived-view profile admits only `core.dataset@1` as its source target, rule R-f
/// step 8, so the cases that refer to an introduced key use a slot of a dataset-profile definition).
fn custom_table_view_definition(type_id: &str, target: (&str, u32)) -> CanonicalValue {
    let mut manifest = official_manifest_with_type("core.dataset", 1, type_id);
    let CanonicalValue::Map(entries) = &mut manifest else {
        panic!()
    };
    let (_, slots) = entries
        .iter_mut()
        .find(|(key, _)| key == &CanonicalValue::Text("slots".into()))
        .unwrap();
    *slots = CanonicalValue::Map(vec![(
        CanonicalValue::Text("items".into()),
        CanonicalValue::Map(vec![
            (
                CanonicalValue::Text("allowed_definitions".into()),
                CanonicalValue::Array(vec![CanonicalValue::Map(vec![
                    (
                        CanonicalValue::Text("schema_version".into()),
                        CanonicalValue::Int(target.1.into()),
                    ),
                    (
                        CanonicalValue::Text("type_id".into()),
                        CanonicalValue::Text(target.0.into()),
                    ),
                ])]),
            ),
            (CanonicalValue::Text("min".into()), CanonicalValue::Int(0)),
            (CanonicalValue::Text("max".into()), CanonicalValue::Null),
        ]),
    )]);
    manifest
}

fn definition_hash(value: &CanonicalValue) -> [u8; 32] {
    ComponentDefinition::from_manifest(value.clone())
        .unwrap()
        .hash()
}

/// Rewrites the source snapshot so its dataset component names `custom` and carries the
/// extension of the test. The registry entry of `custom` comes from the source history
/// (operation 131); only the envelope is retyped, because operation 129 (RM4.5) does not
/// exist yet to create a component under a custom key.
fn custom_dataset_snapshot(source: &DocumentRuntime, custom: &str) -> Vec<u8> {
    let mut wrapper =
        map(decode_canonical(&source.current_snapshot().snapshot_blob_bytes().unwrap()).unwrap());
    let CborValue::Bytes(state) = wrapper.remove("canonical_state").unwrap() else {
        panic!()
    };
    let mut state = map(decode_canonical(&state).unwrap());
    let CborValue::Array(registry) = state.get("component_registry").unwrap().clone() else {
        panic!()
    };
    let CborValue::Array(entries) = &registry[1] else {
        panic!()
    };
    let custom_hash = entries
        .iter()
        .find_map(|entry| {
            let CborValue::Array(entry) = entry else {
                panic!()
            };
            (map(entry[1].clone())["type_id"] == CborValue::Text(custom.into()))
                .then(|| entry[0].clone())
        })
        .expect("the custom definition was introduced by operation 131");
    let CborValue::Array(components) = state.get_mut("components").unwrap() else {
        panic!()
    };
    for component in components {
        let CborValue::Array(envelope) = component else {
            panic!()
        };
        if envelope[2] == CborValue::Text("core.dataset".into()) {
            envelope[2] = CborValue::Text(custom.into());
            envelope[6] = custom_hash.clone();
            envelope[10] = canonical_map(vec![(
                CborValue::Text("example.opaque".into()),
                CborValue::Bytes(vec![7, 0, 255]),
            )])
            .unwrap();
        }
    }
    wrapper.insert(
        "canonical_state".into(),
        CborValue::Bytes(encode(&cbor_map(state)).unwrap()),
    );
    encode(&cbor_map(wrapper)).unwrap()
}

/// The example container of the three kernel tests (RM4.5 R2b, J1): the official `core.paragraph@1`
/// manifest retyped as `example.container`, with the `children` and `aside` slots that the removed
/// heading slots carried (ADR-0022 decision 5). Operation 131 introduces it; operation 129 instantiates it.
const CONTAINER: &str = "example.container";

fn container_slot(allowed: &[(&str, u32)], max: Option<i128>) -> CanonicalValue {
    let allowed_definitions = allowed
        .iter()
        .map(|(type_id, schema_version)| {
            CanonicalValue::Map(vec![
                (
                    CanonicalValue::Text("schema_version".into()),
                    CanonicalValue::Int((*schema_version).into()),
                ),
                (
                    CanonicalValue::Text("type_id".into()),
                    CanonicalValue::Text((*type_id).into()),
                ),
            ])
        })
        .collect();
    CanonicalValue::Map(vec![
        (
            CanonicalValue::Text("allowed_definitions".into()),
            CanonicalValue::Array(allowed_definitions),
        ),
        (
            CanonicalValue::Text("max".into()),
            max.map_or(CanonicalValue::Null, CanonicalValue::Int),
        ),
        (CanonicalValue::Text("min".into()), CanonicalValue::Int(0)),
    ])
}

fn container_manifest() -> CanonicalValue {
    let mut manifest = official_manifest_with_type("core.paragraph", 1, CONTAINER);
    let CanonicalValue::Map(entries) = &mut manifest else {
        panic!("official manifests are maps")
    };
    for (key, value) in entries.iter_mut() {
        if key == &CanonicalValue::Text("slots".into()) {
            *value = CanonicalValue::Map(vec![
                (
                    CanonicalValue::Text("aside".into()),
                    container_slot(
                        &[
                            ("core.chart-view", 1),
                            ("core.paragraph", 1),
                            ("core.table-view", 1),
                        ],
                        Some(1),
                    ),
                ),
                (
                    CanonicalValue::Text("children".into()),
                    container_slot(
                        &[
                            ("core.chart-view", 1),
                            ("core.dataset", 1),
                            ("core.heading", 1),
                            ("core.paragraph", 1),
                            ("core.table-view", 1),
                            (CONTAINER, 1),
                        ],
                        None,
                    ),
                ),
            ]);
        }
    }
    manifest
}

fn container_key() -> PinnedDefinitionKey {
    PinnedDefinitionKey {
        type_id: CONTAINER.into(),
        schema_version: 1,
        definition_hash: definition_hash(&container_manifest()),
    }
}

/// Operation 129 for the container: no initial fields, so its owned `text` is created with it.
fn create_container_command() -> Command {
    Command::CreateComponent {
        definition: container_key(),
        initial_fields: BTreeMap::new(),
        references: BTreeMap::new(),
    }
}

#[test]
fn kernel_replica_adoption_compaction_restore_and_tail_converge() {
    let mut current = runtime(1);
    let cursor = current.projection_cursor();
    STATE_HASH_CALLS.with(|calls| calls.set(0));
    // One transaction, executed step by step: the dataset is created by the transaction, so the
    // cell and the views name it by the identity that its step result reports (RM4.5 R2c).
    let handle = current
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let mut placer = sugar::BlockPlacer::new(&current).unwrap();
    placer
        .place_text_block(&mut current, handle, TextBlockKind::Paragraph, 0)
        .unwrap();
    placer
        .place_text_block(&mut current, handle, TextBlockKind::Heading { level: 3 }, 1)
        .unwrap();
    // The free text is a root text created by the transaction (RT1), named by the identity that
    // its step reports.
    let free_text = tests::step_root_text(&mut current, handle);
    current
        .execute(
            handle,
            Command::InsertText {
                text_id: free_text,
                scalar_index: 0,
                text: "free".into(),
            },
        )
        .unwrap();
    let create = current.dataset_command(&fields());
    let dataset = created_components(&current.execute(handle, create).unwrap().created)[0];
    let write =
        sugar::set_dataset_cell_command(dataset, "r", "score", &DatasetCellValue::Int(12)).unwrap();
    current.execute(handle, write).unwrap();
    let create = current.table_view_command(dataset);
    current.execute(handle, create).unwrap();
    let create = current.chart_view_command(dataset, "name", "score");
    current.execute(handle, create).unwrap();
    let commit = current.commit_deferred_hash(handle).unwrap();
    assert_eq!(STATE_HASH_CALLS.with(|calls| calls.get()), 0);
    assert_eq!(current.projection_cursor().instance(), cursor.instance());
    let mut replica = runtime(2);
    replica
        .apply_change_deferred_hash(&commit.outbound_change)
        .unwrap();
    assert_eq!(current.state_hash().unwrap(), replica.state_hash().unwrap());
    assert_eq!(current.component_state().unwrap().components().len(), 5);
    assert_eq!(
        current
            .component_state()
            .unwrap()
            .owner(ResourceIdentity::Text(free_text)),
        Some(&ResourceOwner::ScopeRoot(ScopeId::default()))
    );
    let adoption = current
        .transact_block_deferred(TextBlockKind::Paragraph, 2)
        .unwrap();
    let mut replay = replica;
    replay
        .apply_change_deferred_hash(&adoption.outbound_change)
        .unwrap();
    assert_eq!(current.state_hash().unwrap(), replay.state_hash().unwrap());
    // ADR-0022 I3: a creation adopts no root text, so the free text stays root-owned.
    assert_eq!(
        current
            .component_state()
            .unwrap()
            .root_owned_resources()
            .len(),
        1
    );
    let before = current.current_snapshot().snapshot_blob_bytes().unwrap();
    current.compact_proven_history().unwrap();
    assert_eq!(
        current.current_snapshot().snapshot_blob_bytes().unwrap(),
        before
    );
    let mut restored = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&before).unwrap(),
        ActorId::from_bytes([3; 16]),
    )
    .unwrap();
    assert_eq!(restored.current_snapshot().format_version(), 4);
    let tail = current
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: free_text,
                scalar_index: 4,
                text: " tail".into(),
            }],
        )
        .unwrap();
    restored
        .apply_change_deferred_hash(&tail.outbound_change)
        .unwrap();
    assert_eq!(
        restored.state_hash().unwrap(),
        current.state_hash().unwrap()
    );
    let cursor = restored.projection_cursor();
    restored
        .apply_change_deferred_hash(&tail.outbound_change)
        .unwrap();
    assert_eq!(restored.projection_cursor(), cursor);
}

#[test]
fn kernel_custom_identity_and_extensions_survive_tail_and_compaction() {
    let mut source = runtime(10);
    source
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![custom_dataset_definition("example.dataset")],
            }],
        )
        .unwrap();
    let dataset = created_components(
        &source
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[source.dataset_command(&fields())],
            )
            .unwrap()
            .created,
    )[0];
    let bytes = custom_dataset_snapshot(&source, "example.dataset");
    let mut local = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&bytes).unwrap(),
        ActorId::from_bytes([11; 16]),
    )
    .unwrap();
    let mut remote = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&bytes).unwrap(),
        ActorId::from_bytes([12; 16]),
    )
    .unwrap();
    let edit = local
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                sugar::set_dataset_cell_command(dataset, "r", "score", &DatasetCellValue::Int(8))
                    .unwrap(),
            ],
        )
        .unwrap();
    {
        let mut batch = remote.begin_silent_record_batch();
        batch
            .apply(std::sync::Arc::new(
                ChangeRecord::decode(&edit.outbound_change).unwrap(),
            ))
            .unwrap();
        batch.commit();
    }
    local.compact_proven_history().unwrap();
    assert_eq!(local.state_hash().unwrap(), remote.state_hash().unwrap());
    let next = Snapshot::decode_canonical(&local.current_snapshot().snapshot_blob_bytes().unwrap())
        .unwrap();
    let state = next.component_state().unwrap();
    let envelope = &state.components()[&dataset];
    assert_eq!(envelope.definition().type_id, "example.dataset");
    assert_eq!(
        envelope.extensions()["example.opaque"],
        collab_types::CanonicalValue::Bytes(vec![7, 0, 255])
    );
    assert_eq!(
        next.component_kernel()
            .dataset(dataset)
            .unwrap()
            .visible_cell("r", "score"),
        Some(DatasetCellValue::Int(8))
    );
}

#[test]
fn kernel_version_constrained_reference_rejects_before_installation() {
    let mut source = runtime(20);
    source
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![custom_dataset_definition("example.dataset")],
            }],
        )
        .unwrap();
    let dataset = created_components(
        &source
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[source.dataset_command(&fields())],
            )
            .unwrap()
            .created,
    )[0];
    let mut local = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&custom_dataset_snapshot(&source, "example.dataset")).unwrap(),
        ActorId::from_bytes([21; 16]),
    )
    .unwrap();
    let before = local.current_snapshot().snapshot_blob_bytes().unwrap();
    let cursor = local.projection_cursor();
    let sequence = local.next_sequence;
    let error = local
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[local.table_view_command(dataset)],
        )
        .unwrap_err();
    assert_eq!(
        error,
        CollabError::ComponentKernel(ComponentKernelError::InvalidComponentReference)
    );
    assert_eq!(
        local.current_snapshot().snapshot_blob_bytes().unwrap(),
        before
    );
    assert_eq!(local.projection_cursor(), cursor);
    assert_eq!(local.next_sequence, sequence);
    assert!(
        local
            .component_state()
            .unwrap()
            .components()
            .values()
            .all(|envelope| envelope.definition().type_id != "core.table-view"),
        "the refused view is not installed"
    );
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    fn permute(items: &mut Vec<usize>, start: usize, out: &mut Vec<Vec<usize>>) {
        if start == items.len() {
            out.push(items.clone());
            return;
        }
        for idx in start..items.len() {
            items.swap(start, idx);
            permute(items, start + 1, out);
            items.swap(start, idx);
        }
    }
    let mut base: Vec<usize> = (0..n).collect();
    let mut out = Vec::new();
    permute(&mut base, 0, &mut out);
    out
}

#[test]
fn kernel_v2_attach_move_detach_tombstone_restore_and_reference_resolution() {
    let mut rt = runtime(30);
    assert_eq!(rt.attest_state().unwrap().canonical_state_epoch, 4);
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::AppendRegistryDefinitions {
            definitions: vec![container_manifest()],
        }],
    )
    .unwrap();

    let p1 = created_components(
        &rt.transact_block_deferred(TextBlockKind::Paragraph, 0)
            .unwrap()
            .created,
    )[0];
    let p2 = created_components(
        &rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[create_container_command()],
        )
        .unwrap()
        .created,
    )[0];
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::AttachComponent {
            component_id: p2,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(p1),
            after: BlockRef::End,
        }],
    )
    .unwrap();
    // The dataset and its views are created by one transaction, executed step by step: the views
    // name the dataset by the identity that its step result reports (RM4.5 R2c).
    let handle = rt
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let create = rt.dataset_command(&fields());
    let ds = created_components(&rt.execute(handle, create).unwrap().created)[0];
    let create = rt.table_view_command(ds);
    let tv = created_components(&rt.execute(handle, create).unwrap().created)[0];
    let create = rt.chart_view_command(ds, "name", "score");
    let cv = created_components(&rt.execute(handle, create).unwrap().created)[0];
    rt.commit_deferred_hash(handle).unwrap();

    let state = rt.component_state().unwrap();
    assert_eq!(
        state.lifecycle(p1),
        Some(&ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            index: 0,
        })
    );
    assert_eq!(
        state.lifecycle(ds),
        Some(&ComponentLifecycleState::Detached)
    );
    assert_eq!(
        state.lifecycle(tv),
        Some(&ComponentLifecycleState::Detached)
    );

    // Reject disallowed slot child (Dataset into Heading "aside" slot) atomically.
    let aside_slot = PlacementTarget::ComponentSlot {
        parent: p2,
        slot: "aside".into(),
    };
    let children_slot = PlacementTarget::ComponentSlot {
        parent: p2,
        slot: "children".into(),
    };
    // J2: the refusal below must come from the allowed list, not from a missing slot.
    let container_definition = rt
        .component_registry()
        .definition(&ComponentDefinitionKey {
            type_id: CONTAINER.into(),
            schema_version: 1,
        })
        .unwrap();
    let aside_spec = container_definition
        .slot("aside")
        .expect("the container has an aside slot");
    assert!(aside_spec
        .allowed_definitions
        .iter()
        .all(|key| key.type_id != "core.dataset"));
    let err = rt
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::AttachComponent {
                component_id: ds,
                target: aside_slot.clone(),
                before: BlockRef::Start,
                after: BlockRef::End,
            }],
        )
        .unwrap_err();
    assert_eq!(
        err,
        CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)
    );

    // Attach TableView and ChartView into Heading "children" slot, then reorder p2 before p1 in ScopeRoot.
    let commit = rt
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::AttachComponent {
                    component_id: tv,
                    target: children_slot.clone(),
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                Command::AttachComponent {
                    component_id: cv,
                    target: children_slot.clone(),
                    before: BlockRef::Component(tv),
                    after: BlockRef::End,
                },
                Command::MoveComponent {
                    component_id: p2,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(p1),
                },
            ],
        )
        .unwrap();
    assert_eq!(
        commit.patches,
        vec![
            Patch::ComponentInserted {
                component_id: tv,
                parent: children_slot.clone(),
                index: 0,
            },
            Patch::ComponentInserted {
                component_id: cv,
                parent: children_slot.clone(),
                index: 1,
            },
            // Rule P-I: p1 shifts to index 1 and gets no patch of its own.
            Patch::ComponentMoved {
                component_id: p2,
                old_target: PlacementTarget::ScopeRoot,
                old_index: 1,
                new_target: PlacementTarget::ScopeRoot,
                new_index: 0,
            },
        ]
    );
    // J3: a container is not a text block, so the text block order keeps only p1. The placement
    // order of the scope root is the order that the text block order asserted before.
    assert_eq!(rt.text_block_order().unwrap(), vec![p1]);
    assert_eq!(
        rt.component_state()
            .unwrap()
            .slot_children(&PlacementTarget::ScopeRoot),
        &[p2, p1]
    );
    let state = rt.component_state().unwrap();
    assert_eq!(state.slot_children(&children_slot), &[tv, cv]);

    // Detach ChartView, tombstone Dataset, check reference resolution and tombstoned mutation protection, then restore Dataset into ScopeRoot.
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[
            Command::DetachComponent { component_id: cv },
            Command::TombstoneComponent { component_id: ds },
        ],
    )
    .unwrap();
    let state = rt.component_state().unwrap();
    assert_eq!(
        state.lifecycle(cv),
        Some(&ComponentLifecycleState::Detached)
    );
    assert_eq!(
        state.lifecycle(ds),
        Some(&ComponentLifecycleState::Tombstoned)
    );
    assert_eq!(
        state.resolve_reference(rt.component_registry(), tv, "source"),
        Some(collab_types::ReferenceResolutionState::Tombstoned)
    );
    assert_eq!(
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[sugar::set_dataset_cell_command(
                ds,
                "r1",
                "label",
                &DatasetCellValue::Text("blocked".into()),
            )
            .unwrap()],
        )
        .unwrap_err(),
        CollabError::ComponentKernel(ComponentKernelError::ComponentTombstoned)
    );
    assert_eq!(
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::TombstoneComponent { component_id: ds }],
        )
        .unwrap_err(),
        CollabError::ComponentKernel(ComponentKernelError::ComponentTombstoned)
    );

    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::RestoreComponent {
            component_id: ds,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(p1),
            after: BlockRef::End,
        }],
    )
    .unwrap();
    let state = rt.component_state().unwrap();
    assert_eq!(
        state.lifecycle(ds),
        Some(&ComponentLifecycleState::Attached {
            target: PlacementTarget::ScopeRoot,
            index: 2,
        })
    );
    assert_eq!(
        state.resolve_reference(rt.component_registry(), tv, "source"),
        Some(collab_types::ReferenceResolutionState::Resolved)
    );
}

#[test]
fn kernel_v2_rmovelist_and_rtree_permutations_and_cycle_prevention_converge() {
    let mut seed = runtime(50);
    // Every change of the initialization is applied to each replica in order (J5).
    let mut init_changes = Vec::new();
    let definition = seed
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![container_manifest()],
            }],
        )
        .unwrap();
    init_changes.push(definition.outbound_change);
    let paragraphs = {
        let mut placer = sugar::BlockPlacer::new(&seed).unwrap();
        let handle = seed
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        for index in 0..3 {
            placer
                .place_text_block(&mut seed, handle, TextBlockKind::Paragraph, index)
                .unwrap();
        }
        seed.commit_deferred_hash(handle).unwrap()
    };
    let paragraph_ids = created_components(&paragraphs.created);
    init_changes.push(paragraphs.outbound_change.clone());
    let containers = seed
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[create_container_command(), create_container_command()],
        )
        .unwrap();
    let container_ids = created_components(&containers.created);
    init_changes.push(containers.outbound_change.clone());
    let (b1, b2, b3) = (paragraph_ids[0], paragraph_ids[1], paragraph_ids[2]);
    let (p1, p2) = (container_ids[0], container_ids[1]);
    for (component_id, before) in [(p1, BlockRef::Component(b3)), (p2, BlockRef::Component(p1))] {
        let attach = seed
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id,
                    target: PlacementTarget::ScopeRoot,
                    before,
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        init_changes.push(attach.outbound_change);
    }

    // Three concurrent actors issue conflicting RMoveList moves and RTree mutual parent-child moves (cycle).
    let mut r1 = runtime(61);
    let mut r2 = runtime(62);
    let mut r3 = runtime(63);
    for replica in [&mut r1, &mut r2, &mut r3] {
        for change in &init_changes {
            replica.apply_change_deferred_hash(change).unwrap();
        }
        assert_eq!(replica.state_hash().unwrap(), seed.state_hash().unwrap());
    }

    // Actor 61 moves b3 to the front of ScopeRoot and moves p1 into p2.children.
    let c1 = r1
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::MoveComponent {
                    component_id: b3,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(b1),
                },
                Command::MoveComponent {
                    component_id: p1,
                    target: PlacementTarget::ComponentSlot {
                        parent: p2,
                        slot: "children".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            ],
        )
        .unwrap()
        .outbound_change;

    // Actor 62 moves b3 between b1 and b2, and moves p2 into p1.children (concurrent cycle with c1!).
    let c2 = r2
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::MoveComponent {
                    component_id: b3,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(b1),
                    after: BlockRef::Component(b2),
                },
                Command::MoveComponent {
                    component_id: p2,
                    target: PlacementTarget::ComponentSlot {
                        parent: p1,
                        slot: "children".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            ],
        )
        .unwrap()
        .outbound_change;

    // Actor 63 detaches b2 and moves b1 into p2.children.
    let c3 = r3
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::DetachComponent { component_id: b2 },
                Command::MoveComponent {
                    component_id: b1,
                    target: PlacementTarget::ComponentSlot {
                        parent: p2,
                        slot: "children".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            ],
        )
        .unwrap()
        .outbound_change;

    let concurrent = [c1, c2, c3];
    let mut reference_hash = None;
    let mut reference_children = None;
    let mut reference_lifecycles = None;
    let mut reference_diagnostics = None;

    for perm in permutations(concurrent.len()) {
        let mut replica = runtime(70);
        for change in &init_changes {
            replica.apply_change_deferred_hash(change).unwrap();
        }
        for idx in perm {
            replica
                .apply_change_deferred_hash(&concurrent[idx])
                .unwrap();
        }
        let hash = replica.state_hash().unwrap();
        let state = replica.component_state().unwrap();
        assert!(
            state
                .placement_diagnostics()
                .iter()
                .any(|d| d.reason == collab_types::PlacementConflictReason::CycleDetected),
            "concurrent cycle must be recorded in placement_diagnostics"
        );
        if let Some(expected_hash) = reference_hash {
            assert_eq!(hash, expected_hash);
            assert_eq!(Some(state.all_slot_children().clone()), reference_children);
            assert_eq!(Some(state.lifecycles().clone()), reference_lifecycles);
            assert_eq!(
                Some(state.placement_diagnostics().to_vec()),
                reference_diagnostics
            );
        } else {
            reference_hash = Some(hash);
            reference_children = Some(state.all_slot_children().clone());
            reference_lifecycles = Some(state.lifecycles().clone());
            reference_diagnostics = Some(state.placement_diagnostics().to_vec());
        }

        // Verify snapshot encode/decode and compaction preserve exact state hash and diagnostics.
        let blob = replica.current_snapshot().snapshot_blob_bytes().unwrap();
        let decoded = Snapshot::decode_canonical(&blob).unwrap();
        assert_eq!(decoded.state_hash().unwrap(), hash);
        assert_eq!(
            decoded.component_state().unwrap().placement_diagnostics(),
            state.placement_diagnostics()
        );
        replica.compact_proven_history().unwrap();
        assert_eq!(replica.state_hash().unwrap(), hash);
    }
}

#[test]
fn kernel_v2_cascade_detach_tombstoned_text_and_creation_after_reference_do_not_cycle() {
    let mut rt = runtime(80);
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::AppendRegistryDefinitions {
            definitions: vec![container_manifest()],
        }],
    )
    .unwrap();
    let created = rt
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                create_container_command(),
                create_container_command(),
                create_container_command(),
            ],
        )
        .unwrap();
    let blocks = created_components(&created.created);
    let texts = created_texts(&created.created);
    let (p_parent, p_child, p_grandchild) = (blocks[0], blocks[1], blocks[2]);
    let t_parent = texts[0];
    // The containers are attached at the scope root in creation order, as the paragraphs were.
    for (component_id, before) in [
        (p_parent, BlockRef::Start),
        (p_child, BlockRef::Component(p_parent)),
        (p_grandchild, BlockRef::Component(p_child)),
    ] {
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::AttachComponent {
                component_id,
                target: PlacementTarget::ScopeRoot,
                before,
                after: BlockRef::End,
            }],
        )
        .unwrap();
    }
    // J6: the first created text belongs to the first created container.
    assert_eq!(
        rt.generic_component(p_parent).unwrap().owned_resources()["text"],
        t_parent
    );
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[
            Command::MoveComponent {
                component_id: p_child,
                target: PlacementTarget::ComponentSlot {
                    parent: p_parent,
                    slot: "children".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
            Command::MoveComponent {
                component_id: p_grandchild,
                target: PlacementTarget::ComponentSlot {
                    parent: p_child,
                    slot: "children".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            },
        ],
    )
    .unwrap();

    // Tombstoning p_parent cascade-detaches p_child and p_grandchild and rejects text edits on t_parent.
    rt.transact_deferred_hash(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: p_parent,
        }],
    )
    .unwrap();
    let state = rt.component_state().unwrap();
    assert_eq!(
        state.lifecycle(p_parent),
        Some(&ComponentLifecycleState::Tombstoned)
    );
    assert_eq!(
        state.lifecycle(p_child),
        Some(&ComponentLifecycleState::Detached)
    );
    assert_eq!(
        state.lifecycle(p_grandchild),
        Some(&ComponentLifecycleState::Detached)
    );
    assert_eq!(
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: t_parent,
                scalar_index: 0,
                text: "blocked".into(),
            }],
        )
        .unwrap_err(),
        CollabError::ComponentKernel(ComponentKernelError::ComponentTombstoned)
    );

    // Crafted ChangeBody where op 0 (AttachComponent of p_child) names p_late, which op 1 creates
    // (ADR-0022 rule O1): a same-change predecessor at a higher index rejects the whole change, so
    // no cycle forms and the state is unchanged. The typed diagnostic of the creation-order rule is
    // superseded by this refusal.
    let late_operation =
        collab_types::OperationId::new(ActorId::from_bytes([89; 16]), 1, 1).unwrap();
    let p_late = collab_history::component_id_for_create(late_operation).unwrap();
    let definition_hash = collab_snapshot::kernel::ComponentRegistry::official()
        .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
            type_id: "core.paragraph".into(),
            schema_version: 1,
        })
        .unwrap()
        .hash();
    let crafted = ChangeBody::new(ChangeBodyInit {
        document_id: rt.document_id(),
        scope_id: rt.scope_id(),
        actor_id: ActorId::from_bytes([89; 16]),
        actor_sequence: 1,
        dependencies: rt
            .graph()
            .canonical_dependencies_for_actor(ActorId::from_bytes([89; 16])),
        transaction_id: collab_types::TransactionId::from_bytes([89; 16]),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![
            Operation::ComponentPlacement(collab_types::ComponentPlacementOp {
                component_id: p_child,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(p_late),
                },
            }),
            Operation::ComponentCreate(collab_types::ComponentCreate {
                definition: collab_types::PinnedDefinitionKey {
                    type_id: "core.paragraph".into(),
                    schema_version: 1,
                    definition_hash,
                },
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }),
        ],
    })
    .unwrap();
    let crafted_bytes = crafted.canonical_bytes().unwrap();
    let before = rt.state_hash().unwrap();
    assert!(
        rt.apply_change_deferred_hash(&crafted_bytes).is_err(),
        "a same-change attach that names a higher-index creation is refused (rule O1)"
    );
    assert_eq!(rt.state_hash().unwrap(), before);
}

#[test]
fn inserting_a_block_between_reordered_blocks_is_admitted_and_converges() {
    // BK1: after `b` moves before `a`, an insert at display index 1 lands
    // between `b` and `a`. Its creation anchors are `left: b, right: a`,
    // which is inverted relative to creation order but correct in the
    // placement order every replica derives.
    fn commit_block(
        rt: &mut DocumentRuntime,
        changes: &mut Vec<Vec<u8>>,
        block_index: usize,
    ) -> ComponentId {
        let result = rt
            .transact_block(TextBlockKind::Paragraph, block_index)
            .unwrap();
        changes.push(result.outbound_change.clone());
        created_components(&result.created)[0]
    }
    let mut author = runtime(50);
    let mut changes = Vec::new();
    let a = commit_block(&mut author, &mut changes, 0);
    let b = commit_block(&mut author, &mut changes, 1);
    changes.push(
        author
            .transact(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: b,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(a),
                }],
            )
            .unwrap()
            .outbound_change,
    );
    assert_eq!(author.text_block_order().unwrap(), vec![b, a]);
    let c = commit_block(&mut author, &mut changes, 1);
    assert_eq!(author.text_block_order().unwrap(), vec![b, c, a]);

    let mut replica = runtime(54);
    for change in &changes {
        replica.apply_change(change).unwrap();
    }
    assert_eq!(replica.text_block_order().unwrap(), vec![b, c, a]);
    assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
    let bytes = author.current_snapshot().snapshot_blob_bytes().unwrap();
    let restored = DocumentRuntime::from_snapshot(
        Snapshot::decode_canonical(&bytes).unwrap(),
        ActorId::from_bytes([55; 16]),
    )
    .unwrap();
    assert_eq!(restored.text_block_order().unwrap(), vec![b, c, a]);
}

fn registry_document() -> (DocumentId, ScopeId) {
    (DocumentId::default(), ScopeId::default())
}

fn append_command(definitions: Vec<CanonicalValue>) -> Command {
    Command::AppendRegistryDefinitions { definitions }
}

/// A remote change carrying `operations`, authored by `author` at `sequence` after
/// `dependencies`. It bypasses the local authoring rules, as a remote peer may.
fn remote_change(
    author: ActorId,
    sequence: u64,
    dependencies: Vec<ChangeId>,
    operations: Vec<Operation>,
) -> ChangeBody {
    let (document_id, scope_id) = registry_document();
    ChangeBody::new(collab_history::ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: author,
        actor_sequence: sequence,
        dependencies,
        transaction_id: TransactionId::from_bytes([sequence as u8; 16]),
        metadata: ChangeMetadata::default(),
        operations,
    })
    .unwrap()
}

fn registry_append_operation(definitions: Vec<CanonicalValue>) -> Operation {
    Operation::RegistryAppend(collab_types::RegistryAppend { definitions })
}

#[test]
fn registry_append_is_admitted_locally_and_replays_to_the_same_state() {
    let (document_id, scope_id) = registry_document();
    let author_actor = ActorId::from_bytes([40; 16]);
    let mut author = DocumentRuntime::new(document_id, scope_id, author_actor);
    let definition = custom_dataset_definition("example.replayed");
    let hash = definition_hash(&definition);
    let commit = author
        .transact(
            TransactionMetadata::default(),
            &[append_command(vec![definition])],
        )
        .unwrap();
    let mut replica = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([41; 16]));
    replica.apply_change(&commit.outbound_change).unwrap();
    assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
    assert_eq!(replica.component_registry(), author.component_registry());
    assert_eq!(
        author.component_registry().introduced_by(&hash).unwrap(),
        &BTreeSet::from([OperationId::new(author_actor, 1, 0).unwrap()])
    );
}

#[test]
fn provenance_names_the_operation_that_carried_the_definition() {
    // Rule R-p: the introduced-by member is the identity of the 131 at its own operation
    // index, here index 1 of a change whose first operation is a merge barrier.
    let (document_id, scope_id) = registry_document();
    let author = ActorId::from_bytes([80; 16]);
    let definition = custom_dataset_definition("example.indexed");
    let hash = definition_hash(&definition);
    let body = remote_change(
        author,
        1,
        Vec::new(),
        vec![
            Operation::MergeBarrier,
            registry_append_operation(vec![definition]),
        ],
    );
    let mut runtime = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([81; 16]));
    runtime
        .apply_change(&body.canonical_bytes().unwrap())
        .unwrap();
    assert_eq!(
        runtime.component_registry().introduced_by(&hash).unwrap(),
        &BTreeSet::from([OperationId::new(author, 1, 1).unwrap()])
    );
}

#[test]
fn refused_definition_rejects_the_whole_remote_change() {
    // Rule O3: a refused definition rejects the containing change. The valid operation
    // before it leaves no trace, and the replica keeps admitting later changes.
    let (document_id, scope_id) = registry_document();
    let author = ActorId::from_bytes([50; 16]);
    let mut receiver = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([51; 16]));
    let before = receiver.state_hash().unwrap();
    let registry_before = receiver.component_registry().clone();
    let valid = custom_dataset_definition("example.first");
    let invalid = custom_dataset_definition("example.Invalid");
    let refused = remote_change(
        author,
        1,
        Vec::new(),
        vec![
            registry_append_operation(vec![valid.clone()]),
            registry_append_operation(vec![invalid]),
        ],
    );
    assert_eq!(
        receiver
            .apply_change(&refused.canonical_bytes().unwrap())
            .unwrap_err(),
        CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
    );
    assert_eq!(receiver.state_hash().unwrap(), before);
    assert_eq!(receiver.component_registry(), &registry_before);
    assert!(receiver
        .component_registry()
        .definition(&ComponentDefinitionKey {
            type_id: "example.first".into(),
            schema_version: 1,
        })
        .is_err());

    let admitted = remote_change(
        author,
        1,
        Vec::new(),
        vec![registry_append_operation(vec![valid])],
    );
    receiver
        .apply_change(&admitted.canonical_bytes().unwrap())
        .unwrap();
    assert!(receiver
        .component_registry()
        .definition(&ComponentDefinitionKey {
            type_id: "example.first".into(),
            schema_version: 1,
        })
        .is_ok());
}

#[test]
fn concurrent_key_introduction_is_refused_on_every_replica_in_either_order() {
    // Rule R-h applied to a key that a definition names: a reference is visible only through
    // an introducer that causally precedes it. The concurrent order is refused on both
    // replicas, so they converge.
    let (document_id, scope_id) = registry_document();
    let introducer = remote_change(
        ActorId::from_bytes([60; 16]),
        1,
        Vec::new(),
        vec![registry_append_operation(vec![custom_dataset_definition(
            "example.key",
        )])],
    );
    let referrer = remote_change(
        ActorId::from_bytes([61; 16]),
        1,
        Vec::new(),
        vec![registry_append_operation(vec![
            custom_table_view_definition("example.view", ("example.key", 1)),
        ])],
    );
    let introducer_id = introducer.change_id().unwrap();
    let introducer_bytes = introducer.canonical_bytes().unwrap();
    let referrer_bytes = referrer.canonical_bytes().unwrap();

    let mut first = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([62; 16]));
    first.apply_change(&introducer_bytes).unwrap();
    assert!(first.apply_change(&referrer_bytes).is_err());

    let mut second = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([63; 16]));
    assert!(second.apply_change(&referrer_bytes).is_err());
    second.apply_change(&introducer_bytes).unwrap();

    assert_eq!(first.state_hash().unwrap(), second.state_hash().unwrap());
    assert_eq!(first.component_registry(), second.component_registry());
    assert!(first
        .component_registry()
        .definition(&ComponentDefinitionKey {
            type_id: "example.view".into(),
            schema_version: 1,
        })
        .is_err());
    let _ = introducer_id;
}

#[test]
fn new_with_component_registry_refuses_provenance_without_covering_history() {
    // RM4.4 run 8 (R8b): a registry that carries provenance has no history in a new runtime to cover
    // it, so the first snapshot of that runtime would fail rule R-i. The constructor refuses it.
    let (document_id, scope_id) = registry_document();
    let carrier = remote_change(
        ActorId::from_bytes([80; 16]),
        1,
        Vec::new(),
        vec![registry_append_operation(vec![custom_dataset_definition(
            "example.provenance",
        )])],
    );
    let mut source = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([81; 16]));
    source
        .apply_change(&carrier.canonical_bytes().unwrap())
        .unwrap();
    let carried = source.component_registry().clone();
    assert_eq!(
        DocumentRuntime::new_with_component_registry(
            document_id,
            scope_id,
            ActorId::from_bytes([82; 16]),
            carried,
        )
        .err(),
        Some(collab_types::CollabError::InvalidSnapshot {
            invariant: collab_types::SnapshotInvariant::OperationIdentity,
        }),
        "provenance without its covering history is refused"
    );
    DocumentRuntime::new_with_component_registry(
        document_id,
        scope_id,
        ActorId::from_bytes([83; 16]),
        ComponentRegistry::official(),
    )
    .expect("the official registry carries no provenance and is accepted");
}

#[test]
fn re_carried_definition_refusal_is_independent_of_arrival_order() {
    // RM4.4 run 8 (R1): the view hash arrives first through C1, which is causally after the key
    // introducer I. A concurrent change C2 re-carries the same view hash. C2 is a no-op for the
    // definition, but its operation names a key that is not in its causal past, so it is refused
    // on every replica, whether or not the view hash is already present.
    let (document_id, scope_id) = registry_document();
    let introducer = remote_change(
        ActorId::from_bytes([70; 16]),
        1,
        Vec::new(),
        vec![registry_append_operation(vec![custom_dataset_definition(
            "example.key",
        )])],
    );
    let introducer_id = introducer.change_id().unwrap();
    let causal_carrier = remote_change(
        ActorId::from_bytes([71; 16]),
        1,
        vec![introducer_id],
        vec![registry_append_operation(vec![
            custom_table_view_definition("example.view", ("example.key", 1)),
        ])],
    );
    let concurrent_carrier = remote_change(
        ActorId::from_bytes([72; 16]),
        1,
        Vec::new(),
        vec![registry_append_operation(vec![
            custom_table_view_definition("example.view", ("example.key", 1)),
        ])],
    );
    let introducer_bytes = introducer.canonical_bytes().unwrap();
    let causal_bytes = causal_carrier.canonical_bytes().unwrap();
    let concurrent_bytes = concurrent_carrier.canonical_bytes().unwrap();

    let mut first = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([73; 16]));
    first.apply_change(&introducer_bytes).unwrap();
    first.apply_change(&causal_bytes).unwrap();
    assert!(
        first.apply_change(&concurrent_bytes).is_err(),
        "the re-carrying change is refused once the hash is present"
    );

    let mut second = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([74; 16]));
    assert!(
        second.apply_change(&concurrent_bytes).is_err(),
        "the re-carrying change is refused before the hash is present"
    );
    second.apply_change(&introducer_bytes).unwrap();
    second.apply_change(&causal_bytes).unwrap();

    assert_eq!(first.state_hash().unwrap(), second.state_hash().unwrap());
    assert_eq!(first.component_registry(), second.component_registry());
}

#[test]
fn causally_later_key_reference_is_admitted_on_every_replica_in_either_order() {
    // The referrer depends on the introducer, so it is admitted whichever order arrives.
    let (document_id, scope_id) = registry_document();
    let introducer = remote_change(
        ActorId::from_bytes([64; 16]),
        1,
        Vec::new(),
        vec![registry_append_operation(vec![custom_dataset_definition(
            "example.key",
        )])],
    );
    let introducer_id = introducer.change_id().unwrap();
    let referrer = remote_change(
        ActorId::from_bytes([65; 16]),
        1,
        vec![introducer_id],
        vec![registry_append_operation(vec![
            custom_table_view_definition("example.view", ("example.key", 1)),
        ])],
    );
    let introducer_bytes = introducer.canonical_bytes().unwrap();
    let referrer_bytes = referrer.canonical_bytes().unwrap();

    let mut in_order = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([66; 16]));
    in_order.apply_change(&introducer_bytes).unwrap();
    in_order.apply_change(&referrer_bytes).unwrap();

    let mut reversed = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([67; 16]));
    let pending = reversed.apply_change(&referrer_bytes).unwrap();
    assert_eq!(pending.pending_changes, 1);
    reversed.apply_change(&introducer_bytes).unwrap();

    assert_eq!(
        in_order.state_hash().unwrap(),
        reversed.state_hash().unwrap()
    );
    assert_eq!(in_order.component_registry(), reversed.component_registry());
    assert!(in_order
        .component_registry()
        .definition(&ComponentDefinitionKey {
            type_id: "example.view".into(),
            schema_version: 1,
        })
        .is_ok());
}

#[test]
fn local_reserve_refuses_transactions_that_would_exceed_1014_definitions() {
    // Rule B-2: a local command that would push the registry past 1,014 is refused, and the
    // sum over the commands of one transaction is checked as they are executed (RM4.6 P4: the
    // whole-state check of `budget.rs` replaced the registry-only measure, and the class is
    // `LimitKind::ComponentDefinitions`).
    let (document_id, scope_id) = registry_document();
    let mut author = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([70; 16]));
    // The fill brings the registry to 1,013, one below the reserve, whatever the size of O.
    let official = collab_snapshot::kernel::ComponentRegistry::official()
        .definitions()
        .count();
    let fill = 1013 - official;
    for batch in 0..fill.div_ceil(100) {
        let count = (fill - batch * 100).min(100);
        let definitions = (0..count)
            .map(|index| custom_dataset_definition(&format!("example.fill-{batch:02}-{index:03}")))
            .collect();
        author
            .transact(
                TransactionMetadata::default(),
                &[append_command(definitions)],
            )
            .unwrap();
    }
    assert_eq!(author.component_registry().definitions().count(), 1013);
    let before = author.state_hash().unwrap();

    let refused = author.transact(
        TransactionMetadata::default(),
        &[append_command(vec![
            custom_dataset_definition("example.two-a"),
            custom_dataset_definition("example.two-b"),
        ])],
    );
    assert_eq!(
        refused.unwrap_err(),
        CollabError::limit_exceeded(collab_types::LimitKind::ComponentDefinitions, 1015, 1014)
    );
    assert_eq!(author.state_hash().unwrap(), before);

    let handle = author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    author
        .execute(
            handle,
            append_command(vec![custom_dataset_definition("example.cross-a")]),
        )
        .expect("the first command reaches 1014");
    assert_eq!(
        author
            .execute(
                handle,
                append_command(vec![custom_dataset_definition("example.cross-b")]),
            )
            .unwrap_err(),
        CollabError::limit_exceeded(collab_types::LimitKind::ComponentDefinitions, 1015, 1014),
        "the second command of one transaction sees the first"
    );
    author.abort(handle).unwrap();
    assert_eq!(author.state_hash().unwrap(), before);
}

#[test]
fn remote_append_past_the_budget_is_admitted_and_its_snapshot_is_refused() {
    // Rule B-1: change admission never refuses a valid causally ready 131 because a count is
    // reached. Rule B-4: the snapshot of the resulting state is refused with LimitExceeded.
    let (document_id, scope_id) = registry_document();
    let author = ActorId::from_bytes([72; 16]);
    let mut receiver = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([73; 16]));
    let mut previous: Vec<ChangeId> = Vec::new();
    let mut total = 0usize;
    // The remote changes bring the registry to 1,025, one past the budget, whatever the size of O.
    let official = collab_snapshot::kernel::ComponentRegistry::official()
        .definitions()
        .count();
    let target = 1025 - official;
    for sequence in 1..=(target.div_ceil(100) as u64) {
        let count = (target - (sequence as usize - 1) * 100).min(100);
        let definitions = (0..count)
            .map(|index| {
                custom_dataset_definition(&format!("example.remote-{sequence:02}-{index:03}"))
            })
            .collect();
        total += count;
        let body = remote_change(
            author,
            sequence,
            previous.clone(),
            vec![registry_append_operation(definitions)],
        );
        previous = vec![body.change_id().unwrap()];
        receiver
            .apply_change(&body.canonical_bytes().unwrap())
            .expect("change admission admits the remote append");
    }
    assert_eq!(total, target);
    assert_eq!(receiver.component_registry().definitions().count(), 1025);
    let snapshot = receiver.current_snapshot().snapshot_blob_bytes().unwrap();
    assert!(matches!(
        collab_snapshot::Snapshot::decode_canonical(&snapshot),
        Err(CollabError::ComponentKernel(
            ComponentKernelError::LimitExceeded {
                resource: "component definitions",
                actual: 1025,
                maximum: 1024,
            }
        ))
    ));
}

#[test]
fn undo_of_a_registry_append_is_refused_and_leaves_the_registry() {
    // The registry only grows (rule R-d), so no undo can remove or rewrite an entry.
    let (document_id, scope_id) = registry_document();
    let mut author = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([74; 16]));
    let commit = author
        .transact(
            TransactionMetadata::default(),
            &[append_command(vec![custom_dataset_definition(
                "example.undo",
            )])],
        )
        .unwrap();
    let registry_before = author.component_registry().clone();
    let state_before = author.state_hash().unwrap();
    assert!(matches!(
        author.undo_change(commit.change_id, TransactionMetadata::default()),
        Err(CollabError::UnsupportedUndo(_))
    ));
    assert_eq!(author.component_registry(), &registry_before);
    assert_eq!(author.state_hash().unwrap(), state_before);
}

mod p4_budget;

/// RM4.5 R3: the component-layer patches of ADR-0022 decision 9 (rules P-I, P-C, P-D) and the
/// registry patch, for the author, for a replica that applies the change, and for a rebuild.
mod patch_rules {
    use super::*;
    use crate::overlay::MaterializedRefs;

    mod p2;

    /// The accepted changes of a runtime in replay order, as bytes.
    fn history(rt: &DocumentRuntime) -> Vec<Vec<u8>> {
        rt.graph()
            .replay_order()
            .iter()
            .map(|id| rt.graph().record(id).unwrap().canonical_bytes().to_vec())
            .collect()
    }

    fn slot(parent: ComponentId, name: &str) -> PlacementTarget {
        PlacementTarget::ComponentSlot {
            parent,
            slot: name.into(),
        }
    }

    fn attach(
        component_id: ComponentId,
        target: PlacementTarget,
        before: BlockRef,
        after: BlockRef,
    ) -> Command {
        Command::AttachComponent {
            component_id,
            target,
            before,
            after,
        }
    }

    /// A runtime that holds the container definition.
    fn with_container(actor: u8) -> DocumentRuntime {
        let mut rt = runtime(actor);
        rt.transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![container_manifest()],
            }],
        )
        .unwrap();
        rt
    }

    fn create_paragraph(rt: &mut DocumentRuntime, index: usize) -> (ComponentId, CommitResult) {
        let result = rt.transact_block(TextBlockKind::Paragraph, index).unwrap();
        (created_components(&result.created)[0], result)
    }

    fn create_container(rt: &mut DocumentRuntime) -> ComponentId {
        created_components(
            &rt.transact(
                TransactionMetadata::default(),
                &[create_container_command()],
            )
            .unwrap()
            .created,
        )[0]
    }

    fn inserted(component_id: ComponentId, parent: PlacementTarget, index: u32) -> Patch {
        Patch::ComponentInserted {
            component_id,
            parent,
            index,
        }
    }

    fn removed(
        component_id: ComponentId,
        old: Option<(PlacementTarget, u32)>,
        new_state: RemovedState,
    ) -> Patch {
        Patch::ComponentRemoved {
            component_id,
            old_target: old.as_ref().map(|(target, _)| target.clone()),
            old_index: old.map(|(_, index)| index),
            new_state,
        }
    }

    /// Applies `change` to `replica`, and checks that the scoped apply reports what a full diff of
    /// the two states reports (the rebuild path).
    fn apply_checked(replica: &mut DocumentRuntime, change: &[u8]) -> Vec<Patch> {
        let before_kernel = replica.component_kernel.clone();
        let before_texts = replica.texts.clone();
        let before_comments = replica.comments.clone();
        let before_graph = replica.graph.clone();
        let applied = replica.apply_change(change).unwrap();
        let before = MaterializedRefs {
            component_kernel: &before_kernel,
            texts: &before_texts,
            comments: &before_comments,
        };
        let placement = crate::apply::rebuild_placement(
            replica.scope_id,
            (&before_graph, before),
            (&replica.graph, replica.materialized_refs()),
        )
        .unwrap();
        let full = crate::patches::diff_materialized_to_patches(
            before,
            replica.materialized_refs(),
            placement.as_ref().map(|(left, right)| (left, right)),
            (&before_graph, &replica.graph),
        )
        .unwrap();
        assert_eq!(
            applied.patches, full,
            "the scoped diff equals the full diff"
        );
        applied.patches
    }

    #[test]
    fn registry_append_emits_registry_changed_with_the_new_hashes() {
        let mut rt = runtime(40);
        let appended = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![container_manifest()],
                }],
            )
            .unwrap();
        let hash = definition_hash(&container_manifest());
        assert_eq!(
            appended.patches,
            vec![Patch::RegistryChanged {
                definition_hashes: vec![hash]
            }]
        );
        // A replica reports the same patch, and so does a rebuild of its state.
        let mut replica = runtime(41);
        assert_eq!(
            apply_checked(&mut replica, &appended.outbound_change),
            appended.patches
        );
        // A second change that carries a hash the registry already holds adds no definition.
        let repeated = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![container_manifest()],
                }],
            )
            .unwrap();
        assert!(
            repeated.patches.is_empty(),
            "no new hash, no registry patch"
        );
        assert!(apply_checked(&mut replica, &repeated.outbound_change).is_empty());
        // Two new definitions in one change are reported together, in hash order.
        let other = custom_dataset_definition("example.other-dataset");
        let other_hash = definition_hash(&other);
        let both = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![other, custom_dataset_definition("example.third-dataset")],
                }],
            )
            .unwrap();
        let mut expected = vec![
            other_hash,
            definition_hash(&custom_dataset_definition("example.third-dataset")),
        ];
        expected.sort();
        assert_eq!(
            both.patches,
            vec![Patch::RegistryChanged {
                definition_hashes: expected
            }]
        );
        assert_eq!(
            apply_checked(&mut replica, &both.outbound_change),
            both.patches
        );
    }

    #[test]
    fn attach_emits_component_inserted_with_the_index() {
        let mut rt = with_container(42);
        let (first, created) = create_paragraph(&mut rt, 0);
        assert_eq!(
            created.patches,
            vec![inserted(first, PlacementTarget::ScopeRoot, 0)]
        );
        let (second, created) = create_paragraph(&mut rt, 1);
        assert_eq!(
            created.patches,
            vec![inserted(second, PlacementTarget::ScopeRoot, 1)]
        );
        // Created in front: the new block is inserted at index 0, and the two that shift get no
        // patch of their own (rule P-I).
        let (front, created) = create_paragraph(&mut rt, 0);
        assert_eq!(
            created.patches,
            vec![inserted(front, PlacementTarget::ScopeRoot, 0)]
        );
        // Into a slot of a container that is attached.
        let container = create_container(&mut rt);
        rt.transact(
            TransactionMetadata::default(),
            &[attach(
                container,
                PlacementTarget::ScopeRoot,
                BlockRef::Start,
                BlockRef::End,
            )],
        )
        .unwrap();
        let (child, _) = create_paragraph(&mut rt, 3);
        rt.transact(
            TransactionMetadata::default(),
            &[Command::DetachComponent {
                component_id: child,
            }],
        )
        .unwrap();
        let into_slot = rt
            .transact(
                TransactionMetadata::default(),
                &[attach(
                    child,
                    slot(container, "children"),
                    BlockRef::Start,
                    BlockRef::End,
                )],
            )
            .unwrap();
        assert_eq!(
            into_slot.patches,
            vec![inserted(child, slot(container, "children"), 0)]
        );
    }

    #[test]
    fn sibling_shift_emits_no_patch_of_its_own() {
        let mut rt = with_container(43);
        let (a, _) = create_paragraph(&mut rt, 0);
        let (b, _) = create_paragraph(&mut rt, 1);
        let (c, _) = create_paragraph(&mut rt, 2);
        // Detaching the first block shifts the other two by one place; only `a` is reported.
        let detached = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::DetachComponent { component_id: a }],
            )
            .unwrap();
        assert_eq!(
            detached.patches,
            vec![removed(
                a,
                Some((PlacementTarget::ScopeRoot, 0)),
                RemovedState::Detached
            )]
        );
        assert_eq!(
            rt.component_state()
                .unwrap()
                .slot_children(&PlacementTarget::ScopeRoot),
            &[b, c]
        );
    }

    #[test]
    fn move_emits_component_moved_with_old_and_new_positions() {
        let mut rt = with_container(44);
        let (a, _) = create_paragraph(&mut rt, 0);
        let (b, _) = create_paragraph(&mut rt, 1);
        let (c, _) = create_paragraph(&mut rt, 2);
        let container = create_container(&mut rt);
        rt.transact(
            TransactionMetadata::default(),
            &[attach(
                container,
                PlacementTarget::ScopeRoot,
                BlockRef::Component(c),
                BlockRef::End,
            )],
        )
        .unwrap();
        // Inside one slot: c moves to the front; a and b shift and get no patch.
        let within = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: c,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(a),
                }],
            )
            .unwrap();
        assert_eq!(
            within.patches,
            vec![Patch::ComponentMoved {
                component_id: c,
                old_target: PlacementTarget::ScopeRoot,
                old_index: 2,
                new_target: PlacementTarget::ScopeRoot,
                new_index: 0,
            }]
        );
        // Across slots: a moves into the container's children slot.
        let across = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: a,
                    target: slot(container, "children"),
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        assert_eq!(
            across.patches,
            vec![Patch::ComponentMoved {
                component_id: a,
                old_target: PlacementTarget::ScopeRoot,
                old_index: 1,
                new_target: slot(container, "children"),
                new_index: 0,
            }]
        );
        assert_eq!(
            rt.component_state()
                .unwrap()
                .slot_children(&PlacementTarget::ScopeRoot),
            &[c, b, container]
        );
    }

    #[test]
    fn detach_and_tombstone_emit_component_removed_with_the_new_state() {
        let mut rt = with_container(45);
        let (a, _) = create_paragraph(&mut rt, 0);
        let (b, _) = create_paragraph(&mut rt, 1);
        let (c, _) = create_paragraph(&mut rt, 2);
        let detached = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::DetachComponent { component_id: b }],
            )
            .unwrap();
        assert_eq!(
            detached.patches,
            vec![removed(
                b,
                Some((PlacementTarget::ScopeRoot, 1)),
                RemovedState::Detached
            )]
        );
        // A tombstone of an attached component carries its old position.
        let attached = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::TombstoneComponent { component_id: c }],
            )
            .unwrap();
        assert_eq!(
            attached.patches,
            vec![removed(
                c,
                Some((PlacementTarget::ScopeRoot, 1)),
                RemovedState::Tombstoned
            )]
        );
        // A tombstone of a detached component has no old position.
        let from_detached = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::TombstoneComponent { component_id: b }],
            )
            .unwrap();
        assert_eq!(
            from_detached.patches,
            vec![removed(b, None, RemovedState::Tombstoned)]
        );
        assert_eq!(
            rt.component_state()
                .unwrap()
                .slot_children(&PlacementTarget::ScopeRoot),
            &[a]
        );
    }

    /// A container with two children in its `children` slot and one in `aside`, attached at the
    /// root, with a replica that applied everything so far.
    fn populated_container(actor: u8) -> (DocumentRuntime, ComponentId, [ComponentId; 3]) {
        let mut rt = with_container(actor);
        let container = create_container(&mut rt);
        rt.transact(
            TransactionMetadata::default(),
            &[attach(
                container,
                PlacementTarget::ScopeRoot,
                BlockRef::Start,
                BlockRef::End,
            )],
        )
        .unwrap();
        let mut children = Vec::new();
        for (name, count) in [("children", 2usize), ("aside", 1)] {
            for _ in 0..count {
                let child = created_components(
                    &rt.transact_block(TextBlockKind::Paragraph, 0)
                        .unwrap()
                        .created,
                )[0];
                rt.transact(
                    TransactionMetadata::default(),
                    &[Command::DetachComponent {
                        component_id: child,
                    }],
                )
                .unwrap();
                rt.transact(
                    TransactionMetadata::default(),
                    &[attach(
                        child,
                        slot(container, name),
                        BlockRef::Start,
                        BlockRef::End,
                    )],
                )
                .unwrap();
                children.push(child);
            }
        }
        (rt, container, [children[0], children[1], children[2]])
    }

    #[test]
    fn tombstone_cascade_emits_one_removed_patch_per_descendant() {
        let (mut rt, container, [first, second, aside]) = populated_container(46);
        let tombstoned = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::TombstoneComponent {
                    component_id: container,
                }],
            )
            .unwrap();
        // The cascade detaches the three descendants (slot-family order and slots are all
        // reported): one patch each, then the container itself, by component identity.
        let mut expected = vec![
            removed(
                container,
                Some((PlacementTarget::ScopeRoot, 0)),
                RemovedState::Tombstoned,
            ),
            removed(
                first,
                Some((slot(container, "children"), 0)),
                RemovedState::Detached,
            ),
            removed(
                second,
                Some((slot(container, "children"), 1)),
                RemovedState::Detached,
            ),
            removed(
                aside,
                Some((slot(container, "aside"), 0)),
                RemovedState::Detached,
            ),
        ];
        expected.sort_by_key(|patch| match patch {
            Patch::ComponentRemoved { component_id, .. } => *component_id,
            _ => unreachable!(),
        });
        assert_eq!(tombstoned.patches, expected);
        let mut replica = runtime(47);
        // The replica replays the whole history; the last change must report the same list.
        let log = history(&rt);
        let (last, earlier) = log.split_last().unwrap();
        for change in earlier {
            replica.apply_change(change).unwrap();
        }
        assert_eq!(apply_checked(&mut replica, last), tombstoned.patches);
    }

    #[test]
    fn restore_emits_component_inserted_for_what_the_reducer_reattaches() {
        let (mut rt, container, [first, second, aside]) = populated_container(48);
        rt.transact(
            TransactionMetadata::default(),
            &[Command::TombstoneComponent {
                component_id: container,
            }],
        )
        .unwrap();
        let restored = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::RestoreComponent {
                    component_id: container,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        // Every component that the reducer re-attaches is reported through its own patch (rule
        // P-I), and nothing is inferred beyond what the reducer reports.
        let state = rt.component_state().unwrap();
        let mut expected = vec![inserted(container, PlacementTarget::ScopeRoot, 0)];
        for child in [first, second, aside] {
            if let Some(ComponentLifecycleState::Attached { target, index }) =
                state.lifecycle(child)
            {
                expected.push(inserted(child, target.clone(), *index));
            }
        }
        expected.sort_by_key(|patch| match patch {
            Patch::ComponentInserted { component_id, .. } => *component_id,
            _ => unreachable!(),
        });
        assert_eq!(restored.patches, expected);
        // RM4.6 P2 (ADR-0022 decision 8.3, finding BK6): the restore re-attaches the tombstone
        // cascade, so the descendants are Attached again and the restore reports one patch for
        // the container and one for each of them (rule P-I). Before RM4.6 this test asserted that
        // the descendants stayed Detached and that the restore reported the container alone; it
        // said that it changes with the cascade.
        for child in [first, second, aside] {
            assert!(matches!(
                state.lifecycle(child),
                Some(ComponentLifecycleState::Attached { .. })
            ));
        }
        assert_eq!(restored.patches.len(), 4);
        assert_eq!(
            state.lifecycle(first),
            Some(&ComponentLifecycleState::Attached {
                target: slot(container, "children"),
                index: 0,
            })
        );
        assert_eq!(
            state.lifecycle(second),
            Some(&ComponentLifecycleState::Attached {
                target: slot(container, "children"),
                index: 1,
            })
        );
        assert_eq!(
            state.lifecycle(aside),
            Some(&ComponentLifecycleState::Attached {
                target: slot(container, "aside"),
                index: 0,
            })
        );
    }

    #[test]
    fn concurrent_remote_placements_report_the_same_patches_as_the_rebuild_diff() {
        // Two authors place blocks at the same position of a shared document, and a third replica
        // receives the changes in both orders. Whatever the delivery order, the scoped apply of
        // each change equals the full diff of the states around it (apply_checked).
        let mut author = with_container(50);
        let setup = history(&author);
        let (first, _) = create_paragraph(&mut author, 0);
        let base = history(&author);
        let mut left = runtime(51);
        let mut right = runtime(52);
        for change in &base {
            left.apply_change(change).unwrap();
            right.apply_change(change).unwrap();
        }
        assert!(setup.len() < base.len());
        let (a, left_change) = create_paragraph(&mut left, 1);
        let (b, right_change) = create_paragraph(&mut right, 1);
        assert_ne!(a, b);
        assert_ne!(first, a);
        for order in [[&left_change, &right_change], [&right_change, &left_change]] {
            let mut replica = runtime(53);
            for change in &base {
                replica.apply_change(change).unwrap();
            }
            let first_patches = apply_checked(&mut replica, &order[0].outbound_change);
            let second_patches = apply_checked(&mut replica, &order[1].outbound_change);
            // The second change lands next to the first: one insertion, and nothing for siblings.
            assert_eq!(first_patches.len(), 1);
            assert_eq!(second_patches.len(), 1);
            assert!(matches!(first_patches[0], Patch::ComponentInserted { .. }));
            assert!(matches!(second_patches[0], Patch::ComponentInserted { .. }));
        }
    }

    #[test]
    fn component_creation_reports_initial_visible_fields() {
        // Rule P-C: a created component reports the fields that it starts with, for the author and
        // for a replica, which is also how a binding reads a created identity until RM4.5 R4.
        let mut author = with_container(54);
        let heading = created_components(
            &author
                .transact_block(TextBlockKind::Heading { level: 2 }, 0)
                .unwrap()
                .created,
        )[0];
        let created = author
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: container_key(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let container = created_components(&created.created)[0];
        // A component with no profile_state field has no visible field to report.
        assert!(created.patches.is_empty(), "{:?}", created.patches);
        let mut replica = runtime(55);
        for change in history(&author) {
            replica.apply_change(&change).unwrap();
        }
        assert!(replica.generic_component(container).is_some());
        assert!(replica.generic_component(heading).is_some());
    }

    #[test]
    fn component_patches_match_across_local_remote_and_rebuild() {
        // One change that creates a heading, writes its level, and places it reports the same
        // patch list to its author, to a replica, and to a full diff.
        let mut author = with_container(56);
        let setup = history(&author);
        let handle = author
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let heading = created_components(
            &sugar::BlockPlacer::new(&author)
                .unwrap()
                .place_text_block(&mut author, handle, TextBlockKind::Heading { level: 1 }, 0)
                .unwrap()
                .created,
        )[0];
        author
            .execute(
                handle,
                Command::SetField {
                    component_id: heading,
                    field: "level".into(),
                    key: None,
                    value: MarkValue::Set(CanonicalValue::Int(5)),
                },
            )
            .unwrap();
        let committed = author.commit(handle).unwrap();
        let mut replica = runtime(57);
        for change in &setup {
            replica.apply_change(change).unwrap();
        }
        let remote = apply_checked(&mut replica, &committed.outbound_change);
        // The change creates the heading (level 1), overwrites it (level 5), and places it.
        assert_eq!(
            remote,
            vec![
                Patch::ComponentChanged {
                    component_id: heading,
                    field_paths: vec![("level".into(), None)],
                },
                inserted(heading, PlacementTarget::ScopeRoot, 0),
            ]
        );
        assert_eq!(
            replica.text_block(heading).unwrap().level,
            author.text_block(heading).unwrap().level
        );
        // The author's list is per command: creation with level 1 and the placement, then the
        // level write. Merging the commands of one change equals what the other paths report.
        let merged_paths: Vec<_> = committed
            .patches
            .iter()
            .filter_map(|patch| match patch {
                Patch::ComponentChanged { field_paths, .. } => Some(field_paths.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(merged_paths.iter().all(|path| path.0 == "level"));
        assert!(committed
            .patches
            .contains(&inserted(heading, PlacementTarget::ScopeRoot, 0)));
    }
}
